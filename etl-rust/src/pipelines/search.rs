use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

use chrono::Utc;

use crate::config::Settings;
use crate::database::MySqlDatabase;
use crate::domain::models::{
    BatchRecord, ProcessingResult, ProcessingStats, RowError, SearchRawRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{cell_to_text, is_valid_dni};
use crate::errors::EtlError;
use crate::metrics::{emit_json_event, process_peak_memory_mb, SearchMetrics};
use crate::pipelines::personas::ValidateOutput;
use crate::profiles::search::{normalize_search_row, ConflictPolicy, DedupPolicy, SearchDataset};
use crate::readers::stream_file;
use crate::validation::{validate_mapping, validated_source_path, verify_source_sha256};

pub fn validate_search_batch(batch: &BatchRecord) -> Result<SearchDataset, EtlError> {
    if batch.estado != "PENDIENTE" {
        return Err(EtlError::BatchState(format!(
            "El batch #{} está en {}; solo se procesa PENDIENTE.",
            batch.batch_id, batch.estado
        )));
    }
    let dataset = match batch.dataset_code.as_deref() {
        Some(code) => SearchDataset::from_code(code)?,
        None => {
            return Err(EtlError::StructuralFile(
                "El batch no corresponde a un perfil SEARCH v1 publicable.".to_string(),
            ))
        }
    };
    if batch.tipo != "SEARCH"
        || batch.source_code.is_none()
        || batch.mapping_version.is_none()
        || batch.perfil_version.as_deref() != Some("1")
        || !dataset
            .supports_refresh_mode(batch.refresh_mode.as_deref(), batch.source_code.as_deref())
    {
        return Err(EtlError::StructuralFile(
            "El batch no corresponde a un perfil SEARCH v1 publicable.".to_string(),
        ));
    }
    Ok(dataset)
}

pub fn validate_search_file(
    path: &Path,
    extension: &str,
    dataset: SearchDataset,
) -> Result<ValidateOutput, EtlError> {
    let started = Instant::now();
    let dummy_batch = BatchRecord {
        batch_id: 0,
        tipo: "SEARCH".to_string(),
        estado: "PENDIENTE".to_string(),
        archivo_original: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        archivo_ruta: String::new(),
        archivo_extension: extension.to_ascii_lowercase(),
        archivo_sha256: None,
        entidad: None,
        perfil_version: Some("1".to_string()),
        dataset_code: Some(dataset.code().to_string()),
        source_code: Some(dataset.default_source_code().to_string()),
        refresh_mode: Some("FULL_REPLACE".to_string()),
        mapping_version: Some(1),
    };
    let ingested_at = Utc::now().naive_utc();

    let mut total_rows: u64 = 0;
    let mut valid_rows: u64 = 0;
    let mut invalid_rows: u64 = 0;
    let mut duplicate_rows: u64 = 0;
    let mut seen_keys: HashSet<Vec<String>> = HashSet::new();
    let mut seen_docs: HashSet<String> = HashSet::new();
    let mut conflicts: HashMap<Vec<String>, String> = HashMap::new();
    let mut target_positions: Option<HashMap<String, usize>> = None;

    let headers = stream_file(path, extension, |row_num, hdrs, cells| {
        if target_positions.is_none() {
            let mapping = dataset.suggest_mapping(hdrs);
            target_positions = Some(validate_mapping(hdrs, &mapping, dataset.target_fields())?);
        }
        let positions = target_positions.as_ref().expect("mapping checked");
        total_rows += 1;

        let out = normalize_search_row(
            dataset,
            row_num,
            hdrs,
            &cells,
            positions,
            &dummy_batch,
            ingested_at,
            500,
        )?;

        if out.record.is_none() && !out.errors.is_empty() {
            invalid_rows += 1;
        } else if let Some(rec) = out.record {
            if let Some((ckey, csig)) = rec.conflict_key_and_signature() {
                if let Some(prev) = conflicts.get(&ckey) {
                    if prev != &csig {
                        invalid_rows += 1;
                        return Ok(());
                    }
                } else {
                    conflicts.insert(ckey, csig);
                }
            }
            seen_docs.insert(rec.documento().to_string());
            match dataset.dedup_policy() {
                DedupPolicy::None => valid_rows += 1,
                DedupPolicy::ErrorOnDocument | DedupPolicy::ErrorOnDocumentPhone => {
                    if !seen_keys.insert(rec.deduplication_key()) {
                        duplicate_rows += 1;
                        invalid_rows += 1;
                    } else {
                        valid_rows += 1;
                    }
                }
                DedupPolicy::SilentSkipRecordHash => {
                    if !seen_keys.insert(rec.deduplication_key()) {
                        duplicate_rows += 1;
                    } else {
                        valid_rows += 1;
                    }
                }
            }
        }
        Ok(())
    })?;

    Ok(ValidateOutput {
        schema_version: 1,
        dataset_code: dataset.code().to_string(),
        headers,
        total_rows,
        valid_rows,
        invalid_rows,
        duplicate_rows,
        unique_documents: seen_docs.len(),
        duration_seconds: (started.elapsed().as_secs_f64() * 1_000_000.0).round() / 1_000_000.0,
        peak_memory_mb: process_peak_memory_mb(),
    })
}

struct SearchChunkBuffer {
    raw_records: Vec<SearchRawRecord>,
    records: Vec<SearchSilverRecord>,
    errors: Vec<RowError>,
    scope_documents: Vec<String>,
    file_rows: u64,
    error_rows: u64,
    duplicate_rows: u64,
}

impl SearchChunkBuffer {
    fn with_capacity(cap: usize) -> Self {
        Self {
            raw_records: Vec::with_capacity(cap),
            records: Vec::with_capacity(cap),
            errors: Vec::new(),
            scope_documents: Vec::with_capacity(cap),
            file_rows: 0,
            error_rows: 0,
            duplicate_rows: 0,
        }
    }

    fn clear(&mut self) {
        self.raw_records.clear();
        self.records.clear();
        self.errors.clear();
        self.scope_documents.clear();
        self.file_rows = 0;
        self.error_rows = 0;
        self.duplicate_rows = 0;
    }
}

pub async fn process_search_batch(
    db: &mut MySqlDatabase,
    settings: &Settings,
    batch_id: i64,
) -> Result<ProcessingResult, EtlError> {
    let mut stats = ProcessingStats::default();
    let batch = db
        .get_batch(batch_id)
        .await?
        .ok_or_else(|| EtlError::BatchNotFound(format!("No existe el batch #{batch_id}.")))?;

    let mut metrics = SearchMetrics::new(
        batch.batch_id,
        batch.dataset_code.clone(),
        batch.refresh_mode.clone(),
    );

    let outcome = process_search_inner(db, settings, &batch, &mut stats, &mut metrics).await;
    metrics.emit_stdout(outcome.is_ok());
    outcome
}

async fn process_search_inner(
    db: &mut MySqlDatabase,
    settings: &Settings,
    batch: &BatchRecord,
    stats: &mut ProcessingStats,
    metrics: &mut SearchMetrics,
) -> Result<ProcessingResult, EtlError> {
    let dataset = validate_search_batch(batch)?;

    let source_path = match validated_source_path(batch, &settings.storage_root) {
        Ok(p) => p,
        Err(e) => {
            let _ = db
                .fail_batch(
                    batch.batch_id,
                    Utc::now().naive_utc(),
                    &e.to_string(),
                    stats,
                )
                .await;
            return Err(e);
        }
    };

    let started_at = Utc::now().naive_utc();
    if !db.claim_batch(batch.batch_id, started_at).await? {
        return Err(EtlError::BatchState(format!(
            "El batch #{} ya fue reclamado por otro worker.",
            batch.batch_id
        )));
    }

    let mut stage = "search_ingestion";
    let result: Result<ProcessingResult, EtlError> = async {
        verify_source_sha256(batch.archivo_sha256.as_deref(), &source_path)?;
        let mapping = db.get_search_mapping(batch).await?;

        let chunk_size = settings.insert_batch_size;
        let mut chunk = SearchChunkBuffer::with_capacity(chunk_size);
        let mut target_positions: Option<HashMap<String, usize>> = None;
        let mut conflicts: HashMap<Vec<String>, String> = HashMap::new();
        let parse_t0 = Instant::now();
        let mut rows_in_window: u64 = 0;

        let handle = tokio::runtime::Handle::current();

        let stream_res = tokio::task::block_in_place(|| {
            let mut window_started = parse_t0;
            stream_file(
                &source_path,
                &batch.archivo_extension,
                |row_num, hdrs, cells| {
                    if target_positions.is_none() {
                        target_positions =
                            Some(validate_mapping(hdrs, &mapping, dataset.target_fields())?);
                    }
                    let positions = target_positions.as_ref().expect("mapping checked");
                    let out = normalize_search_row(
                        dataset,
                        row_num,
                        hdrs,
                        &cells,
                        positions,
                        batch,
                        started_at,
                        settings.error_value_max_length,
                    )?;
                    rows_in_window += 1;
                    chunk.raw_records.push(out.raw);
                    chunk.file_rows += 1;

                    // Scope document matches Python SearchLoader._scope_document
                    if let Some(doc_cell) = positions.get("documento").and_then(|&p| cells.get(p)) {
                        if let Ok(Some(doc)) = cell_to_text(doc_cell) {
                            let scope_valid =
                                matches!(dataset, SearchDataset::Familia) || is_valid_dni(&doc);
                            if scope_valid && (out.record.is_some() || out.errors.is_empty()) {
                                chunk.scope_documents.push(doc);
                            }
                        }
                    }

                    if out.record.is_none() && !out.errors.is_empty() {
                        chunk.error_rows += 1;
                        chunk.errors.extend(out.errors);
                    } else if let Some(rec) = out.record {
                        if let Some(conflict_err) = check_conflict(
                            dataset,
                            batch.batch_id,
                            &rec,
                            &mut conflicts,
                            started_at,
                        ) {
                            chunk.error_rows += 1;
                            chunk.errors.push(conflict_err);
                        } else {
                            chunk.records.push(rec);
                        }
                    }

                    if chunk.file_rows as usize >= chunk_size {
                        metrics.record(
                            "parse_normalize",
                            window_started.elapsed().as_secs_f64(),
                            rows_in_window,
                            0,
                            0,
                            0,
                            false,
                        );
                        let flushed = std::mem::replace(
                            &mut chunk,
                            SearchChunkBuffer::with_capacity(chunk_size),
                        );
                        handle.block_on(flush_search_chunk(
                            db, dataset, batch, flushed, stats, metrics,
                        ))?;
                        window_started = Instant::now();
                        rows_in_window = 0;
                    }
                    Ok(())
                },
            )?;

            if chunk.file_rows > 0 {
                metrics.record(
                    "parse_normalize",
                    window_started.elapsed().as_secs_f64(),
                    rows_in_window,
                    0,
                    0,
                    0,
                    false,
                );
                let flushed = std::mem::replace(&mut chunk, SearchChunkBuffer::with_capacity(0));
                handle.block_on(flush_search_chunk(
                    db, dataset, batch, flushed, stats, metrics,
                ))?;
            }
            Ok::<(), EtlError>(())
        });

        stream_res?;
        db.update_progress(batch.batch_id, stats).await?;

        if stats.file_rows == 0 {
            return Err(EtlError::StructuralFile(
                "El archivo SEARCH no contiene filas de datos.".to_string(),
            ));
        }

        if stats.error_rows > 0 {
            db.finish_search_with_errors(batch.batch_id, Utc::now().naive_utc(), stats)
                .await?;
            return Ok(ProcessingResult {
                batch_id: batch.batch_id,
                status: "COMPLETADO_CON_ERRORES".to_string(),
                stats: *stats,
            });
        }

        stage = "search_gold_publish";
        db.publish_search_gold(batch, Utc::now().naive_utc(), stats, false, metrics)
            .await?;

        Ok(ProcessingResult {
            batch_id: batch.batch_id,
            status: "COMPLETADO".to_string(),
            stats: *stats,
        })
    }
    .await;

    match result {
        Ok(ok) => Ok(ok),
        Err(err) => {
            let msg = err.to_string();
            let _ = db
                .fail_batch(batch.batch_id, Utc::now().naive_utc(), &msg, stats)
                .await;
            let mut ctx = serde_json::Map::new();
            ctx.insert("batch_id".into(), serde_json::Value::from(batch.batch_id));
            ctx.insert("stage".into(), serde_json::Value::from(stage));
            ctx.insert(
                "error_type".into(),
                serde_json::Value::from(err.error_type_name()),
            );
            ctx.insert(
                "error_code".into(),
                match err.db_error_code() {
                    Some(c) => serde_json::Value::from(c),
                    None => serde_json::Value::Null,
                },
            );
            emit_json_event("ERROR", "search_batch_failed", ctx);
            Err(err)
        }
    }
}

fn check_conflict(
    dataset: SearchDataset,
    batch_id: i64,
    record: &SearchSilverRecord,
    conflicts: &mut HashMap<Vec<String>, String>,
    created_at: chrono::NaiveDateTime,
) -> Option<RowError> {
    let (field, message) = match dataset.conflict_policy() {
        ConflictPolicy::None => return None,
        ConflictPolicy::VehiclePlate => ("placa", "VEHICLE_PLATE_CONFLICT"),
        ConflictPolicy::Property => ("partida_registral", "PROPERTY_CONFLICT"),
        ConflictPolicy::SbsSummary => ("cod_sbs", "SBS_SUMMARY_CONFLICT"),
    };
    let (key, sig) = record.conflict_key_and_signature()?;
    if let Some(prev) = conflicts.get(&key) {
        if prev != &sig {
            return Some(RowError {
                batch_id,
                row_number: record.source_row(),
                field: field.to_string(),
                value: Some(key.join("|")),
                message: message.to_string(),
                created_at,
            });
        }
    } else {
        conflicts.insert(key, sig);
    }
    None
}

fn append_duplicate(
    dataset: SearchDataset,
    batch_id: i64,
    chunk: &mut SearchChunkBuffer,
    rec: &SearchSilverRecord,
) {
    match dataset.dedup_policy() {
        DedupPolicy::SilentSkipRecordHash => {
            chunk.duplicate_rows += 1;
        }
        DedupPolicy::ErrorOnDocument => {
            chunk.errors.push(RowError {
                batch_id,
                row_number: rec.source_row(),
                field: "documento".to_string(),
                value: Some(rec.documento().to_string()),
                message: "Documento duplicado dentro del mismo batch PERSONAS".to_string(),
                created_at: rec.created_at(),
            });
            chunk.error_rows += 1;
            chunk.duplicate_rows += 1;
        }
        DedupPolicy::ErrorOnDocumentPhone => {
            let key = rec.deduplication_key();
            chunk.errors.push(RowError {
                batch_id,
                row_number: rec.source_row(),
                field: "telefono".to_string(),
                value: Some(key.join("|")),
                message: "DUPLICATE_DOCUMENT_PHONE".to_string(),
                created_at: rec.created_at(),
            });
            chunk.error_rows += 1;
            chunk.duplicate_rows += 1;
        }
        DedupPolicy::None => {}
    }
}

async fn flush_search_chunk(
    db: &mut MySqlDatabase,
    dataset: SearchDataset,
    batch: &BatchRecord,
    mut chunk: SearchChunkBuffer,
    stats: &mut ProcessingStats,
    metrics: &mut SearchMetrics,
) -> Result<(), EtlError> {
    let accepted: Vec<SearchSilverRecord> = if dataset.dedup_policy() == DedupPolicy::None {
        std::mem::take(&mut chunk.records)
    } else {
        let dedup_started = Instant::now();
        let total_candidates = chunk.records.len() as u64;
        let mut unique_records: Vec<SearchSilverRecord> = Vec::with_capacity(chunk.records.len());
        let mut seen_in_chunk: HashSet<Vec<String>> = HashSet::with_capacity(chunk.records.len());

        let drained: Vec<SearchSilverRecord> = std::mem::take(&mut chunk.records);
        for rec in drained {
            let key = rec.deduplication_key();
            if !seen_in_chunk.insert(key) {
                append_duplicate(dataset, batch.batch_id, &mut chunk, &rec);
                continue;
            }
            unique_records.push(rec);
        }

        let existing = db
            .existing_search_record_keys(dataset, batch.batch_id, &unique_records)
            .await?;

        let mut accepted_list: Vec<SearchSilverRecord> = Vec::with_capacity(unique_records.len());
        for rec in unique_records {
            if existing.contains(&rec.deduplication_key()) {
                append_duplicate(dataset, batch.batch_id, &mut chunk, &rec);
            } else {
                accepted_list.push(rec);
            }
        }

        metrics.record(
            "dedup_lookup",
            dedup_started.elapsed().as_secs_f64(),
            total_candidates,
            u64::from(!seen_in_chunk.is_empty()),
            0,
            u64::from(!seen_in_chunk.is_empty()),
            false,
        );

        accepted_list
    };

    let mut scope_seen = HashSet::with_capacity(chunk.scope_documents.len());
    let unique_scope: Vec<String> = chunk
        .scope_documents
        .drain(..)
        .filter(|d| scope_seen.insert(d.clone()))
        .collect();

    let inserted_scope = db
        .insert_search_chunk(
            dataset,
            &chunk.raw_records,
            &accepted,
            &chunk.errors,
            &unique_scope,
            metrics,
        )
        .await?;

    stats.file_rows += chunk.file_rows;
    stats.inserted_rows += accepted.len() as u64;
    stats.error_rows += chunk.error_rows;
    stats.duplicate_rows += chunk.duplicate_rows;
    stats.scope_count += inserted_scope;

    let mut ctx = serde_json::Map::new();
    ctx.insert("batch_id".into(), serde_json::Value::from(batch.batch_id));
    ctx.insert(
        "filas_procesadas".into(),
        serde_json::Value::from(stats.file_rows),
    );
    ctx.insert(
        "filas_validas".into(),
        serde_json::Value::from(stats.inserted_rows),
    );
    ctx.insert(
        "filas_invalidas".into(),
        serde_json::Value::from(stats.error_rows),
    );
    emit_json_event("INFO", "search_chunk_committed", ctx);

    chunk.clear();
    Ok(())
}
