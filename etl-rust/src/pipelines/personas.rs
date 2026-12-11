use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

use chrono::{NaiveDateTime, Utc};
use serde::Serialize;

use crate::config::Settings;
use crate::database::MySqlDatabase;
use crate::domain::hashing::{canonical_raw_payload, record_hash, row_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, ColumnMappingRow, ProcessingResult, ProcessingStats, RowError,
    SearchPersonRecord, SearchRawRecord,
};
use crate::domain::normalizers::{
    cell_to_text, is_valid_dni, normalize_header, normalize_optional_excel_date,
    normalize_optional_text, value_for_error,
};
use crate::errors::EtlError;
use crate::metrics::{emit_json_event, process_peak_memory_mb, SearchMetrics};
use crate::readers::stream_file;
use crate::validation::{validate_mapping, validated_source_path, verify_source_sha256};

pub const PERSON_FIELDS: &[&str] = &[
    "documento",
    "paterno",
    "materno",
    "nombres",
    "fecha_nacimiento",
    "direccion_origen",
    "sexo",
    "estado_civil",
    "padre",
    "madre",
];

#[derive(Debug, Clone)]
pub struct PersonasV1Normalizer {
    pub error_value_max_length: usize,
}

impl PersonasV1Normalizer {
    pub fn new(error_value_max_length: usize) -> Self {
        Self {
            error_value_max_length,
        }
    }

    pub fn normalize(
        &self,
        row_number: u64,
        headers: &[String],
        cells: &[CellValue],
        target_positions: &HashMap<String, usize>,
        batch: &BatchRecord,
        ingested_at: NaiveDateTime,
    ) -> Result<(SearchRawRecord, Option<SearchPersonRecord>, Vec<RowError>), EtlError> {
        let dataset_code = batch.dataset_code.as_deref().unwrap_or("");
        let source_code = batch.source_code.as_deref().ok_or_else(|| {
            EtlError::StructuralFile("El batch no contiene contexto PERSONAS completo.".to_string())
        })?;
        if dataset_code != "PERSONAS" {
            return Err(EtlError::StructuralFile(
                "El batch no contiene contexto PERSONAS completo.".to_string(),
            ));
        }

        let raw_payload = canonical_raw_payload(headers, cells);
        let r_hash = row_hash(&raw_payload);
        let raw = SearchRawRecord {
            batch_id: batch.batch_id,
            dataset_code: dataset_code.to_string(),
            source_code: source_code.to_string(),
            source_row: row_number,
            source_file: batch.archivo_original.clone(),
            raw_payload,
            row_hash: r_hash,
            ingested_at,
        };

        let null_cell = CellValue::null();
        let get_cell = |field: &str| -> &CellValue {
            target_positions
                .get(field)
                .and_then(|&pos| cells.get(pos))
                .unwrap_or(&null_cell)
        };

        let mut errors: Vec<RowError> = Vec::new();
        let push_err = |errors: &mut Vec<RowError>, field: &str, cell: &CellValue, msg: String| {
            errors.push(RowError {
                batch_id: batch.batch_id,
                row_number,
                field: field.to_string(),
                value: value_for_error(cell, self.error_value_max_length),
                message: msg,
                created_at: ingested_at,
            });
        };

        let doc_cell = get_cell("documento");
        let documento = match normalize_document(doc_cell) {
            Ok(v) => Some(v),
            Err(e) => {
                push_err(&mut errors, "documento", doc_cell, e.to_string());
                None
            }
        };

        let paterno_cell = get_cell("paterno");
        let paterno = match normalize_optional_text(paterno_cell, 150, "Paterno") {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "paterno", paterno_cell, e.to_string());
                None
            }
        };

        let materno_cell = get_cell("materno");
        let materno = match normalize_optional_text(materno_cell, 150, "Materno") {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "materno", materno_cell, e.to_string());
                None
            }
        };

        let nombres_cell = get_cell("nombres");
        let nombres = match normalize_optional_text(nombres_cell, 255, "Nombres") {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "nombres", nombres_cell, e.to_string());
                None
            }
        };

        let dob_cell = get_cell("fecha_nacimiento");
        let fecha_nacimiento = match normalize_optional_excel_date(dob_cell) {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "fecha_nacimiento", dob_cell, e.to_string());
                None
            }
        };

        let dir_cell = get_cell("direccion_origen");
        let direccion_origen = match normalize_optional_text(dir_cell, 65535, "Dirección") {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "direccion_origen", dir_cell, e.to_string());
                None
            }
        };

        let sexo_cell = get_cell("sexo");
        let sexo = match normalize_source_code(sexo_cell) {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "sexo", sexo_cell, e.to_string());
                None
            }
        };

        let ec_cell = get_cell("estado_civil");
        let estado_civil = match normalize_optional_text(ec_cell, 100, "Estado civil") {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "estado_civil", ec_cell, e.to_string());
                None
            }
        };

        let padre_cell = get_cell("padre");
        let padre = match normalize_optional_text(padre_cell, 500, "Padre") {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "padre", padre_cell, e.to_string());
                None
            }
        };

        let madre_cell = get_cell("madre");
        let madre = match normalize_optional_text(madre_cell, 500, "Madre") {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "madre", madre_cell, e.to_string());
                None
            }
        };

        if !errors.is_empty() {
            return Ok((raw, None, errors));
        }

        let documento = documento.expect("documento checked");
        let name_parts: Vec<&str> = [nombres.as_deref(), paterno.as_deref(), materno.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let nombre_completo = if name_parts.is_empty() {
            None
        } else {
            Some(name_parts.join(" "))
        };

        let hash_fields = [
            ("documento", NormalizedFieldValue::Str(documento.as_str())),
            ("paterno", opt_str_field(paterno.as_deref())),
            ("materno", opt_str_field(materno.as_deref())),
            ("nombres", opt_str_field(nombres.as_deref())),
            ("nombre_completo", opt_str_field(nombre_completo.as_deref())),
            (
                "fecha_nacimiento",
                match fecha_nacimiento {
                    Some(d) => NormalizedFieldValue::Date(d),
                    None => NormalizedFieldValue::Null,
                },
            ),
            (
                "direccion_origen",
                opt_str_field(direccion_origen.as_deref()),
            ),
            ("sexo", opt_str_field(sexo.as_deref())),
            ("estado_civil", opt_str_field(estado_civil.as_deref())),
            ("padre", opt_str_field(padre.as_deref())),
            ("madre", opt_str_field(madre.as_deref())),
        ];
        let rec_hash = record_hash(&hash_fields);

        let person = SearchPersonRecord {
            source_row: row_number,
            documento,
            paterno,
            materno,
            nombres,
            nombre_completo,
            fecha_nacimiento,
            direccion_origen,
            sexo,
            estado_civil,
            padre,
            madre,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        };

        Ok((raw, Some(person), Vec::new()))
    }
}

fn opt_str_field(opt: Option<&str>) -> NormalizedFieldValue<'_> {
    match opt {
        Some(s) => NormalizedFieldValue::Str(s),
        None => NormalizedFieldValue::Null,
    }
}

fn normalize_document(cell: &CellValue) -> Result<String, EtlError> {
    let doc = cell_to_text(cell)?
        .ok_or_else(|| EtlError::FieldNormalization("Documento obligatorio".to_string()))?;
    if !is_valid_dni(&doc) {
        return Err(EtlError::FieldNormalization(
            "Documento debe ser un DNI de 8 dígitos ASCII".to_string(),
        ));
    }
    Ok(doc)
}

fn normalize_source_code(cell: &CellValue) -> Result<Option<String>, EtlError> {
    let code = cell_to_text(cell)?;
    if let Some(ref s) = code {
        if s.chars().count() > 50 {
            return Err(EtlError::FieldNormalization(
                "Sexo excede 50 caracteres".to_string(),
            ));
        }
    }
    Ok(code)
}

#[derive(Debug, Serialize)]
pub struct ValidateOutput {
    pub schema_version: u8,
    pub dataset_code: String,
    pub headers: Vec<String>,
    pub total_rows: u64,
    pub valid_rows: u64,
    pub invalid_rows: u64,
    pub duplicate_rows: u64,
    pub unique_documents: usize,
    pub duration_seconds: f64,
    pub peak_memory_mb: Option<f64>,
}

pub fn suggest_personas_mapping(headers: &[String]) -> Result<Vec<ColumnMappingRow>, EtlError> {
    let aliases: &[(&str, &[&str])] = &[
        ("documento", &["DOCUMENTO", "DNI"]),
        ("paterno", &["PATERNO", "APELLIDO PATERNO"]),
        ("materno", &["MATERNO", "APELLIDO MATERNO"]),
        ("nombres", &["NOMBRES", "NOMBRE"]),
        (
            "fecha_nacimiento",
            &["NACIMIENTO", "FECHA NACIMIENTO", "FECHA DE NACIMIENTO"],
        ),
        ("direccion_origen", &["DIRECCION", "DIRECCIÓN"]),
        ("sexo", &["SEXO"]),
        ("estado_civil", &["ESTADO CIVIL", "ESTADO_CIVIL"]),
        ("padre", &["PADRE"]),
        ("madre", &["MADRE"]),
    ];

    let normalized_map: HashMap<String, (usize, &String)> = headers
        .iter()
        .enumerate()
        .map(|(idx, h)| (normalize_header(h), (idx, h)))
        .collect();

    let mut rows = Vec::with_capacity(PERSON_FIELDS.len());
    for (target, candidate_aliases) in aliases {
        for alias in *candidate_aliases {
            if let Some((idx, orig)) = normalized_map.get(&normalize_header(alias)) {
                rows.push(ColumnMappingRow {
                    source_position: idx + 1,
                    source_column: (*orig).clone(),
                    target_column: (*target).to_string(),
                });
                break;
            }
        }
    }

    Ok(rows)
}

pub fn validate_personas_file(path: &Path, extension: &str) -> Result<ValidateOutput, EtlError> {
    let started = Instant::now();
    let normalizer = PersonasV1Normalizer::new(500);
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
        dataset_code: Some("PERSONAS".to_string()),
        source_code: Some("BASE_PERSONAS".to_string()),
        refresh_mode: Some("FULL_REPLACE".to_string()),
        mapping_version: Some(1),
    };
    let ingested_at = Utc::now().naive_utc();

    let mut total_rows: u64 = 0;
    let mut valid_rows: u64 = 0;
    let mut invalid_rows: u64 = 0;
    let mut duplicate_rows: u64 = 0;
    let mut seen_docs: HashSet<String> = HashSet::new();
    let mut target_positions: Option<HashMap<String, usize>> = None;

    let headers = stream_file(path, extension, |row_num, hdrs, cells| {
        if target_positions.is_none() {
            let mapping = suggest_personas_mapping(hdrs)?;
            target_positions = Some(validate_mapping(hdrs, &mapping, PERSON_FIELDS)?);
        }
        let positions = target_positions.as_ref().expect("mapping checked");
        total_rows += 1;
        let (_raw, person, errors) =
            normalizer.normalize(row_num, hdrs, &cells, positions, &dummy_batch, ingested_at)?;
        if person.is_none() && !errors.is_empty() {
            invalid_rows += 1;
        } else if let Some(p) = person {
            if !seen_docs.insert(p.documento) {
                duplicate_rows += 1;
                invalid_rows += 1;
            } else {
                valid_rows += 1;
            }
        }
        Ok(())
    })?;

    Ok(ValidateOutput {
        schema_version: 1,
        dataset_code: "PERSONAS".to_string(),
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

pub fn validate_personas_batch(batch: &BatchRecord) -> Result<(), EtlError> {
    if batch.estado != "PENDIENTE" {
        return Err(EtlError::BatchState(format!(
            "El batch #{} está en {}; solo se procesa PENDIENTE.",
            batch.batch_id, batch.estado
        )));
    }
    if batch.tipo != "SEARCH"
        || batch.dataset_code.as_deref() != Some("PERSONAS")
        || batch.source_code.is_none()
        || batch.mapping_version.is_none()
        || batch.perfil_version.as_deref() != Some("1")
        || !matches!(
            batch.refresh_mode.as_deref(),
            Some("FULL_REPLACE") | Some("SCOPE_REPLACE")
        )
    {
        return Err(EtlError::StructuralFile(
            "El batch no corresponde a un perfil SEARCH PERSONAS v1 publicable.".to_string(),
        ));
    }
    Ok(())
}

struct ChunkBuffer {
    raw_records: Vec<SearchRawRecord>,
    records: Vec<SearchPersonRecord>,
    errors: Vec<RowError>,
    scope_documents: Vec<String>,
    file_rows: u64,
    error_rows: u64,
    duplicate_rows: u64,
}

impl ChunkBuffer {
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

pub async fn process_personas_batch(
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

    let outcome = process_personas_inner(db, settings, &batch, &mut stats, &mut metrics).await;
    metrics.emit_stdout(outcome.is_ok());
    outcome
}

async fn process_personas_inner(
    db: &mut MySqlDatabase,
    settings: &Settings,
    batch: &BatchRecord,
    stats: &mut ProcessingStats,
    metrics: &mut SearchMetrics,
) -> Result<ProcessingResult, EtlError> {
    validate_personas_batch(batch)?;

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
        let normalizer = PersonasV1Normalizer::new(settings.error_value_max_length);

        let chunk_size = settings.insert_batch_size;
        let mut chunk = ChunkBuffer::with_capacity(chunk_size);
        let mut target_positions: Option<HashMap<String, usize>> = None;

        // Read & normalize in bounded chunks using a synchronous streaming callback
        // To bridge sync reader -> async DB flush cleanly without loading the whole file,
        // we collect chunks via a channel or flush synchronously via Handle::current().block_on.
        let mut pending_chunks: Vec<ChunkBuffer> = Vec::new();
        let parse_t0 = Instant::now();
        let mut rows_in_window: u64 = 0;

        // Use tokio::task::block_in_place so we can flush each chunk asynchronously right inside
        // the streaming callback, guaranteeing O(chunk_size) memory even for 1M+ rows!
        let handle = tokio::runtime::Handle::current();

        let stream_res = tokio::task::block_in_place(|| {
            let mut window_started = parse_t0;
            stream_file(
                &source_path,
                &batch.archivo_extension,
                |row_num, hdrs, cells| {
                    if target_positions.is_none() {
                        target_positions = Some(validate_mapping(hdrs, &mapping, PERSON_FIELDS)?);
                    }
                    let positions = target_positions.as_ref().expect("mapping checked");
                    let (raw, person, errors) = normalizer
                        .normalize(row_num, hdrs, &cells, positions, batch, started_at)?;
                    rows_in_window += 1;
                    chunk.raw_records.push(raw);
                    chunk.file_rows += 1;

                    // Scope document matches Python SearchLoader._scope_document
                    if let Some(doc_cell) = positions.get("documento").and_then(|&p| cells.get(p)) {
                        if let Ok(Some(doc)) = cell_to_text(doc_cell) {
                            if is_valid_dni(&doc) && (person.is_some() || errors.is_empty()) {
                                chunk.scope_documents.push(doc);
                            }
                        }
                    }

                    if person.is_none() && !errors.is_empty() {
                        chunk.error_rows += 1;
                        chunk.errors.extend(errors);
                    } else if let Some(p) = person {
                        chunk.records.push(p);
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
                        let flushed =
                            std::mem::replace(&mut chunk, ChunkBuffer::with_capacity(chunk_size));
                        handle
                            .block_on(flush_personas_chunk(db, batch, flushed, stats, metrics))?;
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
                let flushed = std::mem::replace(&mut chunk, ChunkBuffer::with_capacity(0));
                handle.block_on(flush_personas_chunk(db, batch, flushed, stats, metrics))?;
            }
            let _ = &mut pending_chunks;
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
        db.publish_personas_gold(batch, Utc::now().naive_utc(), stats, false, metrics)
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

async fn flush_personas_chunk(
    db: &mut MySqlDatabase,
    batch: &BatchRecord,
    mut chunk: ChunkBuffer,
    stats: &mut ProcessingStats,
    metrics: &mut SearchMetrics,
) -> Result<(), EtlError> {
    let dedup_started = Instant::now();
    let total_candidates = chunk.records.len() as u64;
    let mut unique_records: Vec<SearchPersonRecord> = Vec::with_capacity(chunk.records.len());
    let mut seen_in_chunk: HashSet<String> = HashSet::with_capacity(chunk.records.len());

    for rec in chunk.records.drain(..) {
        if !seen_in_chunk.insert(rec.documento.clone()) {
            chunk.errors.push(RowError {
                batch_id: batch.batch_id,
                row_number: rec.source_row,
                field: "documento".to_string(),
                value: Some(rec.documento),
                message: "Documento duplicado dentro del mismo batch PERSONAS".to_string(),
                created_at: rec.created_at,
            });
            chunk.error_rows += 1;
            chunk.duplicate_rows += 1;
            continue;
        }
        unique_records.push(rec);
    }

    let candidate_docs: Vec<String> = unique_records.iter().map(|r| r.documento.clone()).collect();
    let existing = db
        .existing_personas_documents(batch.batch_id, &candidate_docs)
        .await?;

    let mut accepted: Vec<SearchPersonRecord> = Vec::with_capacity(unique_records.len());
    for rec in unique_records {
        if existing.contains(&rec.documento) {
            chunk.errors.push(RowError {
                batch_id: batch.batch_id,
                row_number: rec.source_row,
                field: "documento".to_string(),
                value: Some(rec.documento),
                message: "Documento duplicado dentro del mismo batch PERSONAS".to_string(),
                created_at: rec.created_at,
            });
            chunk.error_rows += 1;
            chunk.duplicate_rows += 1;
        } else {
            accepted.push(rec);
        }
    }

    metrics.record(
        "dedup_lookup",
        dedup_started.elapsed().as_secs_f64(),
        total_candidates,
        u64::from(!candidate_docs.is_empty()),
        0,
        u64::from(!candidate_docs.is_empty()),
        false,
    );

    // Deduplicate scope documents preserving order
    let mut scope_seen = HashSet::with_capacity(chunk.scope_documents.len());
    let unique_scope: Vec<String> = chunk
        .scope_documents
        .drain(..)
        .filter(|d| scope_seen.insert(d.clone()))
        .collect();

    let inserted_scope = db
        .insert_personas_chunk(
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
