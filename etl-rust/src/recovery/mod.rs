use chrono::Utc;

use crate::database::MySqlDatabase;
use crate::domain::models::{BatchRecord, ProcessingResult};
use crate::errors::EtlError;
use crate::metrics::{emit_json_event, SearchMetrics};
use crate::profiles::search::SearchDataset;

pub fn validate_recovery_batch(batch: &BatchRecord) -> Result<SearchDataset, EtlError> {
    if batch.estado != "PROCESANDO" && batch.estado != "ERROR" {
        return Err(EtlError::BatchState(format!(
            "El batch #{} está en {}; no es recuperable.",
            batch.batch_id, batch.estado
        )));
    }
    let dataset = match batch.dataset_code.as_deref() {
        Some(code) => SearchDataset::from_code(code)?,
        None => {
            return Err(EtlError::StructuralFile(
                "El batch no corresponde a una recuperación SEARCH publicable.".to_string(),
            ))
        }
    };
    if batch.tipo != "SEARCH"
        || batch.source_code.is_none()
        || !dataset
            .supports_refresh_mode(batch.refresh_mode.as_deref(), batch.source_code.as_deref())
    {
        return Err(EtlError::StructuralFile(
            "El batch no corresponde a una recuperación SEARCH publicable.".to_string(),
        ));
    }
    Ok(dataset)
}

pub async fn recover_personas_publish(
    db: &mut MySqlDatabase,
    batch_id: i64,
) -> Result<ProcessingResult, EtlError> {
    recover_search_publish(db, batch_id).await
}

pub async fn recover_search_publish(
    db: &mut MySqlDatabase,
    batch_id: i64,
) -> Result<ProcessingResult, EtlError> {
    let batch = db
        .get_batch(batch_id)
        .await?
        .ok_or_else(|| EtlError::BatchNotFound(format!("No existe el batch #{batch_id}.")))?;
    let _dataset = validate_recovery_batch(&batch)?;

    let mut metrics = SearchMetrics::new(
        batch.batch_id,
        batch.dataset_code.clone(),
        batch.refresh_mode.clone(),
    );

    let mut ctx_start = serde_json::Map::new();
    ctx_start.insert("batch_id".into(), serde_json::Value::from(batch_id));
    emit_json_event("INFO", "recovery_started", ctx_start);

    let mut stage = "recovery_preflight";
    let res: Result<ProcessingResult, EtlError> = async {
        let stats = db.preflight_search_recovery(&batch, &mut metrics).await?;
        let mut ctx_ok = serde_json::Map::new();
        ctx_ok.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "recovery_preflight_ok", ctx_ok);

        stage = "search_gold_publish";
        let mut ctx_pub = serde_json::Map::new();
        ctx_pub.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "search_gold_publish_started", ctx_pub);

        db.publish_search_gold(&batch, Utc::now().naive_utc(), &stats, true, &mut metrics)
            .await?;

        let mut ctx_pub_done = serde_json::Map::new();
        ctx_pub_done.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "search_gold_publish_completed", ctx_pub_done);

        let mut ctx_done = serde_json::Map::new();
        ctx_done.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "recovery_completed", ctx_done);

        Ok(ProcessingResult {
            batch_id,
            status: "COMPLETADO".to_string(),
            stats,
        })
    }
    .await;

    let outcome = match res {
        Ok(r) => Ok(r),
        Err(err) => {
            if let Err(mark_err) = db
                .mark_search_recovery_failed(batch_id, Utc::now().naive_utc())
                .await
            {
                let mut mctx = serde_json::Map::new();
                mctx.insert("batch_id".into(), serde_json::Value::from(batch_id));
                mctx.insert("stage".into(), serde_json::Value::from(stage));
                mctx.insert(
                    "error_type".into(),
                    serde_json::Value::from(mark_err.error_type_name()),
                );
                emit_json_event("ERROR", "search_recovery_failure_mark_failed", mctx);
            }
            let mut fctx = serde_json::Map::new();
            fctx.insert("batch_id".into(), serde_json::Value::from(batch_id));
            fctx.insert("stage".into(), serde_json::Value::from(stage));
            fctx.insert(
                "error_type".into(),
                serde_json::Value::from(err.error_type_name()),
            );
            emit_json_event("ERROR", "search_recovery_failed", fctx);
            Err(EtlError::SearchRecovery {
                stage: stage.to_string(),
                error_type: err.error_type_name().to_string(),
                message: err.to_string(),
                error_code: err.db_error_code(),
                retryable: err.is_retryable(),
            })
        }
    };

    metrics.emit_stdout(outcome.is_ok());
    outcome
}
