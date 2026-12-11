use chrono::Utc;

use crate::database::MySqlDatabase;
use crate::domain::models::{BatchRecord, ProcessingResult};
use crate::errors::EtlError;
use crate::metrics::{emit_json_event, SearchMetrics};

pub fn validate_recovery_batch(batch: &BatchRecord) -> Result<(), EtlError> {
    if batch.estado != "PROCESANDO" && batch.estado != "ERROR" {
        return Err(EtlError::BatchState(format!(
            "El batch #{} está en {}; no es recuperable.",
            batch.batch_id, batch.estado
        )));
    }
    if batch.tipo != "SEARCH"
        || batch.dataset_code.as_deref() != Some("PERSONAS")
        || batch.source_code.is_none()
        || !matches!(
            batch.refresh_mode.as_deref(),
            Some("FULL_REPLACE") | Some("SCOPE_REPLACE")
        )
    {
        return Err(EtlError::StructuralFile(
            "El batch no corresponde a una recuperación SEARCH PERSONAS publicable.".to_string(),
        ));
    }
    Ok(())
}

pub async fn recover_personas_publish(
    db: &mut MySqlDatabase,
    batch_id: i64,
) -> Result<ProcessingResult, EtlError> {
    let batch = db
        .get_batch(batch_id)
        .await?
        .ok_or_else(|| EtlError::BatchNotFound(format!("No existe el batch #{batch_id}.")))?;
    validate_recovery_batch(&batch)?;

    let mut metrics = SearchMetrics::new(
        batch.batch_id,
        batch.dataset_code.clone(),
        batch.refresh_mode.clone(),
    );

    let mut ctx = serde_json::Map::new();
    ctx.insert("batch_id".into(), serde_json::Value::from(batch_id));
    emit_json_event("INFO", "recovery_started", ctx);

    let mut stage = "recovery_preflight";
    let outcome: Result<ProcessingResult, EtlError> = async {
        let stats = db.preflight_personas_recovery(&batch, &mut metrics).await?;

        let mut ctx_ok = serde_json::Map::new();
        ctx_ok.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "recovery_preflight_ok", ctx_ok);

        stage = "search_gold_publish";
        let mut ctx_pub = serde_json::Map::new();
        ctx_pub.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "search_gold_publish_started", ctx_pub);

        db.publish_personas_gold(&batch, Utc::now().naive_utc(), &stats, true, &mut metrics)
            .await?;

        let mut ctx_done = serde_json::Map::new();
        ctx_done.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "search_gold_publish_completed", ctx_done);

        let mut ctx_rec = serde_json::Map::new();
        ctx_rec.insert("batch_id".into(), serde_json::Value::from(batch_id));
        emit_json_event("INFO", "recovery_completed", ctx_rec);

        Ok(ProcessingResult {
            batch_id,
            status: "COMPLETADO".to_string(),
            stats,
        })
    }
    .await;

    match outcome {
        Ok(res) => {
            metrics.emit_stdout(true);
            Ok(res)
        }
        Err(err) => {
            if let Err(mark_err) = db
                .mark_search_recovery_failed(batch_id, Utc::now().naive_utc())
                .await
            {
                let mut ctx_m = serde_json::Map::new();
                ctx_m.insert("batch_id".into(), serde_json::Value::from(batch_id));
                ctx_m.insert("stage".into(), serde_json::Value::from(stage));
                ctx_m.insert(
                    "error_type".into(),
                    serde_json::Value::from(mark_err.error_type_name()),
                );
                emit_json_event("ERROR", "search_recovery_failure_mark_failed", ctx_m);
            }
            let mut ctx_f = serde_json::Map::new();
            ctx_f.insert("batch_id".into(), serde_json::Value::from(batch_id));
            ctx_f.insert("stage".into(), serde_json::Value::from(stage));
            ctx_f.insert(
                "error_type".into(),
                serde_json::Value::from(err.error_type_name()),
            );
            ctx_f.insert(
                "error_code".into(),
                match err.db_error_code() {
                    Some(c) => serde_json::Value::from(c),
                    None => serde_json::Value::Null,
                },
            );
            emit_json_event("ERROR", "search_recovery_failed", ctx_f);
            metrics.emit_stdout(false);
            Err(EtlError::SearchRecovery {
                stage: stage.to_string(),
                error_type: err.error_type_name().to_string(),
                message: err.to_string(),
                error_code: err.db_error_code(),
                retryable: err.is_retryable(),
            })
        }
    }
}
