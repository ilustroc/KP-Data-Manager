use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;

use chrono::Utc;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::domain::models::{BatchRecord, CellValue, SearchSilverRecord};
use crate::domain::normalizers::{cell_to_text, is_valid_dni};
use crate::errors::EtlError;
use crate::metrics::process_peak_memory_mb;
use crate::profiles::search::{normalize_search_row, ConflictPolicy, DedupPolicy, SearchDataset};
use crate::readers::stream_file;

const MAX_ERROR_VALUE_BYTES: usize = 500;

#[derive(Debug, Clone, Serialize)]
pub struct PreviewIssueItem {
    pub row: u64,
    pub document: Option<String>,
    pub phone: Option<String>,
    pub field: String,
    pub error: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnalysisPayload {
    pub total_rows: u64,
    pub valid_rows: u64,
    pub invalid_rows: u64,
    pub unique_documents: usize,
    pub unique_phones: usize,
    pub duplicate_document_phones: u64,
    pub invalid_documents: u64,
    pub invalid_phones: u64,
    pub invalid_operators: u64,
    pub ambiguous_operators: u64,
    pub invalid_dates: u64,
    pub empty_rows: u64,
    pub missing_headers: usize,
    pub extra_headers: usize,
    pub estimated_scope: usize,
    pub total_errors: u64,
    pub errors: Vec<PreviewIssueItem>,
    pub warnings_total: u64,
    pub warnings: Vec<PreviewIssueItem>,
    pub metrics: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalyzePreviewOutput {
    pub schema_version: u8,
    pub dataset_code: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub sample_row_count: usize,
    pub empty_rows_skipped: u64,
    pub truncated: bool,
    pub duration_seconds: f64,
    pub peak_memory_mb: Option<f64>,
    pub errors_csv_written: bool,
    pub analysis: PreviewAnalysisPayload,
}

/// Compact exact representation of a document identifier:
/// - 8-digit ASCII DNI stored inline as `[u8; 8]` (zero heap allocation).
/// - Non-standard FAMILIA document stored as `Other(String)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CompactDocKey {
    Dni([u8; 8]),
    Other(String),
}

impl CompactDocKey {
    fn from_str(s: &str) -> Self {
        let b = s.as_bytes();
        if b.len() == 8 && b.iter().all(u8::is_ascii_digit) {
            let mut arr = [0u8; 8];
            arr.copy_from_slice(b);
            Self::Dni(arr)
        } else {
            Self::Other(s.to_string())
        }
    }
}

/// Compact exact deduplication key (no truncation):
/// - `DocPhone([u8; 8], u32)`: exact 8-digit DNI + exact 9-digit phone (`12 bytes`, zero heap alloc).
/// - `Dni([u8; 8])`: exact 8-digit DNI (`8 bytes`, zero heap alloc).
/// - `RecordSha256([u8; 32])`: full 256-bit SHA-256 `record_hash` decoded from hex (`32 bytes`, zero heap alloc).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CompactDedupKey {
    Dni([u8; 8]),
    DocPhone([u8; 8], u32),
    RecordSha256([u8; 32]),
}

fn decode_sha256_hex(hex_str: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    if let Ok(bytes) = hex::decode(hex_str) {
        if bytes.len() == 32 {
            out.copy_from_slice(&bytes);
            return out;
        }
    }
    let digest = Sha256::digest(hex_str.as_bytes());
    out.copy_from_slice(&digest);
    out
}

fn sha256_bytes(input: &str) -> [u8; 32] {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn compact_dedup_key(rec: &SearchSilverRecord) -> CompactDedupKey {
    match rec {
        SearchSilverRecord::Persona(r) => {
            let mut arr = [0u8; 8];
            arr.copy_from_slice(&r.documento.as_bytes()[..8]);
            CompactDedupKey::Dni(arr)
        }
        SearchSilverRecord::Telefono(r) => {
            let mut arr = [0u8; 8];
            arr.copy_from_slice(&r.documento.as_bytes()[..8]);
            let phone_num = r.telefono.parse::<u32>().unwrap_or(0);
            CompactDedupKey::DocPhone(arr, phone_num)
        }
        _ => CompactDedupKey::RecordSha256(decode_sha256_hex(rec.record_hash())),
    }
}

/// Protect CSV cells against Excel formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`).
pub fn sanitize_csv_formula(value: &str) -> String {
    let truncated: String = value.chars().take(MAX_ERROR_VALUE_BYTES).collect();
    if let Some(first) = truncated.chars().next() {
        if matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r') {
            return format!("'{truncated}");
        }
    }
    truncated
}

fn mask_value(value: Option<&str>, visible: usize) -> Option<String> {
    let s = value?;
    if s.is_empty() {
        return None;
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= visible {
        return Some("*".repeat(chars.len()));
    }
    let stars = "*".repeat(chars.len() - visible);
    let tail: String = chars[chars.len() - visible..].iter().collect();
    Some(format!("{stars}{tail}"))
}

fn error_message_for_code(code: &str) -> &'static str {
    match code {
        "DOCUMENT_INVALID" => "DNI debe contener exactamente 8 dígitos.",
        "DOCUMENT_REQUIRED" => "El documento titular es obligatorio.",
        "PHONE_INVALID" => {
            "El teléfono debe contener exactamente 9 dígitos, comenzar con 9 y superar las reglas de coherencia."
        }
        "OPERATOR_INVALID" => "No se reconoció un operador permitido.",
        "OPERATOR_AMBIGUOUS" => "Se detectó más de un operador permitido.",
        "DATE_INVALID" => "FECHA DATA no contiene una fecha válida.",
        "DUPLICATE_DOCUMENT_PHONE" => {
            "La combinación DOCUMENTO + TELEFONO está repetida dentro del archivo."
        }
        "EMAIL_INVALID" => "El correo no cumple el formato permitido.",
        "EMPTY_ADDRESS" => {
            "La fila no contiene datos de dirección; se registrará en el scope sin crear registro Silver."
        }
        "YEAR_INVALID" => "El año no es válido (rango permitido 1900–2100).",
        "TRANSFER_INVALID" => "El número de transferencias debe ser un entero no negativo.",
        "VEHICLE_PLATE_CONFLICT" => {
            "La combinación DOCUMENTO + PLACA aparece con atributos distintos dentro del archivo."
        }
        "PROPERTY_INVALID" => "La partida registral es obligatoria y no debe exceder 100 caracteres.",
        "PROPERTY_CONFLICT" => {
            "La combinación DOCUMENTO + PARTIDA_REGISTRAL aparece con datos distintos dentro del archivo."
        }
        "COD_SBS_INVALID" => "COD_SBS debe contener exactamente 10 dígitos.",
        "PERIOD_INVALID" => "El período debe tener formato YYYYMM válido.",
        "COMPANY_COUNT_INVALID" => "CANTIDAD_EMPRESAS debe ser un entero no negativo.",
        "PERCENTAGE_INVALID" => "La calificación debe ser un decimal entre 0 y 100 (máx. 4 decimales).",
        "SBS_PERCENTAGE_TOTAL_INVALID" => {
            "La suma de calificaciones SBS está fuera de la tolerancia permitida (99.50–100.50)."
        }
        "SBS_SUMMARY_CONFLICT" => {
            "La identidad DOCUMENTO + FECHA_REPORTE_SBS + COD_SBS aparece con valores distintos."
        }
        "CONDITION_INVALID" => {
            "La condición SBS no pertenece al catálogo permitido (NOR, CPP, DEF, DUD, PER)."
        }
        "AMOUNT_INVALID" => "El monto debe ser un decimal no negativo con máximo 2 decimales.",
        "DAYS_OVERDUE_INVALID" => "Los días de atraso deben ser un entero no negativo.",
        "SBS_DETAIL_SHIFTED_COLUMNS_RECOVERED" => {
            "Se recuperaron columnas desplazadas en SBS_DETALLE."
        }
        "SBS_DETAIL_COLUMN_SHIFT_AMBIGUOUS" => {
            "Desplazamiento ambiguo de columnas en SBS_DETALLE; la fila fue rechazada."
        }
        "RUC_INVALID" => "El RUC debe contener exactamente 11 dígitos.",
        "SALARY_INVALID" => "El sueldo debe ser un decimal no negativo con máximo 2 decimales.",
        "DUPLICATE_EXACT" => "Registro duplicado exacto dentro del archivo (se omitirá en Silver).",
        "HEADERS_MISSING" => "Faltan encabezados requeridos.",
        "HEADERS_EXTRA" => "El archivo contiene encabezados no permitidos.",
        _ => "El valor recibido no cumple el contrato.",
    }
}

fn cell_preview_text(cell: &CellValue) -> Option<String> {
    cell_to_text(cell).ok().flatten()
}

/// Full streaming analysis for SEARCH datasets requiring pre-confirmation validation.
///
/// Memory model: row parsing is streaming, while exact cross-file deduplication,
/// unique-document/scope counting, and conflict checks grow linearly with the number of
/// unique identities using compact inline fixed-size keys (`[u8; 8]` DNIs, `u32` phones,
/// full 256-bit `[u8; 32]` SHA-256 record hashes — zero truncation, zero per-row heap Strings).
pub fn analyze_search_preview(
    path: &Path,
    extension: &str,
    dataset: SearchDataset,
    mapping: &HashMap<String, String>,
    sample_limit: usize,
    error_limit: usize,
    errors_out_path: Option<&Path>,
) -> Result<AnalyzePreviewOutput, EtlError> {
    let started = Instant::now();
    let ingested_at = Utc::now().naive_utc();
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

    let mut csv_writer: Option<csv::Writer<BufWriter<File>>> = None;
    let mut errors_csv_written = false;

    let mut sample_rows: Vec<Vec<Option<String>>> = Vec::with_capacity(sample_limit);
    let mut total_rows: u64 = 0;
    let mut publishable_rows: u64 = 0;
    let mut invalid_rows: u64 = 0;
    let mut unique_documents: HashSet<CompactDocKey> = HashSet::new();
    let mut unique_phones: HashSet<u32> = HashSet::new();
    let mut scope_documents: HashSet<CompactDocKey> = HashSet::new();
    let mut seen_dedup_keys: HashSet<CompactDedupKey> = HashSet::new();
    let mut seen_periods: HashSet<u32> = HashSet::new();
    let mut conflicts: HashMap<[u8; 32], [u8; 32]> = HashMap::new();

    let mut duplicate_document_phones: u64 = 0;
    let mut invalid_documents: u64 = 0;
    let mut invalid_phones: u64 = 0;
    let mut invalid_operators: u64 = 0;
    let mut ambiguous_operators: u64 = 0;
    let mut invalid_dates: u64 = 0;
    let mut total_errors: u64 = 0;
    let mut warnings_total: u64 = 0;
    let mut errors_sample: Vec<PreviewIssueItem> = Vec::with_capacity(error_limit.min(200));
    let mut warnings_sample: Vec<PreviewIssueItem> = Vec::with_capacity(error_limit.min(200));
    let mut extra_metrics: BTreeMap<String, u64> = BTreeMap::new();

    let mut target_positions: Option<HashMap<String, usize>> = None;

    let mut write_error = |row: u64,
                           doc: Option<&str>,
                           phone: Option<&str>,
                           field: &str,
                           code: &str,
                           raw_val: &str|
     -> Result<(), EtlError> {
        total_errors += 1;
        let msg = error_message_for_code(code);
        if errors_sample.len() < error_limit {
            errors_sample.push(PreviewIssueItem {
                row,
                document: mask_value(doc, 2),
                phone: mask_value(phone, 3),
                field: field.to_string(),
                error: code.to_string(),
                message: msg.to_string(),
            });
        }
        if let Some(out_path) = errors_out_path {
            if csv_writer.is_none() {
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        EtlError::FileSecurity(format!(
                            "No se pudo crear directorio de errores de preview: {e}"
                        ))
                    })?;
                }
                let mut file = File::create(out_path).map_err(|e| {
                    EtlError::FileSecurity(format!(
                        "No se pudo crear archivo de errores de preview: {e}"
                    ))
                })?;
                file.write_all(b"\xEF\xBB\xBF").map_err(|e| {
                    EtlError::FileSecurity(format!("Error escribiendo BOM CSV: {e}"))
                })?;
                let mut w = csv::Writer::from_writer(BufWriter::new(file));
                w.write_record([
                    "FILA",
                    "DOCUMENTO",
                    "TELEFONO",
                    "CAMPO",
                    "CODIGO_ERROR",
                    "DESCRIPCION",
                    "VALOR_ORIGINAL",
                ])
                .map_err(|e| {
                    EtlError::FileSecurity(format!("Error escribiendo header CSV: {e}"))
                })?;
                csv_writer = Some(w);
                errors_csv_written = true;
            }
            if let Some(w) = csv_writer.as_mut() {
                let safe_doc = sanitize_csv_formula(doc.unwrap_or(""));
                let safe_phone = sanitize_csv_formula(phone.unwrap_or(""));
                let safe_val = sanitize_csv_formula(raw_val);
                w.write_record([
                    &row.to_string(),
                    &safe_doc,
                    &safe_phone,
                    field,
                    code,
                    msg,
                    &safe_val,
                ])
                .map_err(|e| EtlError::FileSecurity(format!("Error escribiendo fila CSV: {e}")))?;
            }
        }
        Ok(())
    };

    let mut push_warning =
        |row: u64, doc: Option<&str>, phone: Option<&str>, field: &str, code: &str| {
            warnings_total += 1;
            if warnings_sample.len() < error_limit {
                warnings_sample.push(PreviewIssueItem {
                    row,
                    document: mask_value(doc, 2),
                    phone: mask_value(phone, 3),
                    field: field.to_string(),
                    error: code.to_string(),
                    message: error_message_for_code(code).to_string(),
                });
            }
        };

    let headers = stream_file(path, extension, |row_num, hdrs, cells| {
        if target_positions.is_none() {
            let header_pos: HashMap<&str, usize> = hdrs
                .iter()
                .enumerate()
                .map(|(idx, h)| (h.as_str(), idx))
                .collect();
            let mut tp = HashMap::new();
            for (target, source_header) in mapping {
                if let Some(&pos) = header_pos.get(source_header.as_str()) {
                    tp.insert(target.clone(), pos);
                }
            }
            target_positions = Some(tp);
        }
        let positions = target_positions.as_ref().expect("positions initialized");
        total_rows += 1;

        if sample_rows.len() < sample_limit {
            let rendered: Vec<Option<String>> = (0..hdrs.len())
                .map(|idx| cells.get(idx).and_then(cell_preview_text))
                .collect();
            sample_rows.push(rendered);
        }

        let doc_raw = positions
            .get("documento")
            .and_then(|&p| cells.get(p))
            .and_then(cell_preview_text);
        let phone_raw = positions
            .get("telefono")
            .and_then(|&p| cells.get(p))
            .and_then(cell_preview_text);

        if let Some(ref d) = doc_raw {
            if is_valid_dni(d) || matches!(dataset, SearchDataset::Familia) {
                let doc_key = CompactDocKey::from_str(d);
                if matches!(
                    dataset,
                    SearchDataset::SbsResumen
                        | SearchDataset::SbsDetalle
                        | SearchDataset::LaboralEssalud
                ) {
                    scope_documents.insert(doc_key.clone());
                }
                unique_documents.insert(doc_key);
            }
        }

        let out = normalize_search_row(
            dataset,
            row_num,
            hdrs,
            &cells,
            positions,
            &dummy_batch,
            ingested_at,
            MAX_ERROR_VALUE_BYTES,
        )?;

        for warn in &out.warnings {
            push_warning(
                row_num,
                doc_raw.as_deref(),
                phone_raw.as_deref(),
                &warn.field,
                &warn.message,
            );
            if warn.message == "EMPTY_ADDRESS" {
                *extra_metrics
                    .entry("empty_address_rows".to_string())
                    .or_insert(0) += 1;
            } else if warn.message == "SBS_DETAIL_SHIFTED_COLUMNS_RECOVERED" {
                *extra_metrics
                    .entry("shifted_recovered".to_string())
                    .or_insert(0) += 1;
            }
        }

        if !out.errors.is_empty() {
            invalid_rows += 1;
            for err in &out.errors {
                match err.message.as_str() {
                    "DOCUMENT_INVALID" | "DOCUMENT_REQUIRED" => invalid_documents += 1,
                    "PHONE_INVALID" => invalid_phones += 1,
                    "OPERATOR_INVALID" => invalid_operators += 1,
                    "OPERATOR_AMBIGUOUS" => ambiguous_operators += 1,
                    "DATE_INVALID" => invalid_dates += 1,
                    _ => {}
                }
                write_error(
                    row_num,
                    doc_raw.as_deref(),
                    phone_raw.as_deref(),
                    &err.field,
                    &err.message,
                    err.value.as_deref().unwrap_or(""),
                )?;
            }
            return Ok(());
        }

        if let Some(ref d) = doc_raw {
            if is_valid_dni(d) || matches!(dataset, SearchDataset::Familia) {
                scope_documents.insert(CompactDocKey::from_str(d));
            }
        }

        let Some(rec) = out.record else {
            return Ok(());
        };

        match &rec {
            SearchSilverRecord::Telefono(t) => {
                if let Ok(p) = t.telefono.parse::<u32>() {
                    unique_phones.insert(p);
                }
            }
            SearchSilverRecord::SbsResumen(s) => {
                if let Ok(p) = s.fecha_reporte_sbs.parse::<u32>() {
                    seen_periods.insert(p);
                }
            }
            SearchSilverRecord::SbsDetalle(s) => {
                if let Ok(p) = s.fecha_reporte_sbs.parse::<u32>() {
                    seen_periods.insert(p);
                }
            }
            SearchSilverRecord::LaboralEssalud(s) => {
                if let Ok(p) = s.periodo.parse::<u32>() {
                    seen_periods.insert(p);
                }
            }
            _ => {}
        }

        // Conflict check using full 256-bit SHA-256 of canonical key and signature
        if let Some((ckey, csig)) = rec.conflict_key_and_signature() {
            let key_joined = ckey.join("|");
            let khash = sha256_bytes(&key_joined);
            let shash = sha256_bytes(&csig);
            if let Some(prev) = conflicts.get(&khash) {
                if prev != &shash {
                    invalid_rows += 1;
                    let (field, code) = match dataset.conflict_policy() {
                        ConflictPolicy::VehiclePlate => ("placa", "VEHICLE_PLATE_CONFLICT"),
                        ConflictPolicy::Property => ("partida_registral", "PROPERTY_CONFLICT"),
                        ConflictPolicy::SbsSummary => ("cod_sbs", "SBS_SUMMARY_CONFLICT"),
                        ConflictPolicy::None => ("", ""),
                    };
                    write_error(
                        row_num,
                        doc_raw.as_deref(),
                        phone_raw.as_deref(),
                        field,
                        code,
                        &key_joined,
                    )?;
                    return Ok(());
                }
            } else {
                conflicts.insert(khash, shash);
            }
        }

        // Dedup check using exact compact key
        let dkey = compact_dedup_key(&rec);
        match dataset.dedup_policy() {
            DedupPolicy::None => {
                publishable_rows += 1;
            }
            DedupPolicy::ErrorOnDocumentPhone => {
                if !seen_dedup_keys.insert(dkey) {
                    invalid_rows += 1;
                    duplicate_document_phones += 1;
                    let val = format!(
                        "DOCUMENTO={}; TELEFONO={}",
                        doc_raw.as_deref().unwrap_or(""),
                        phone_raw.as_deref().unwrap_or("")
                    );
                    write_error(
                        row_num,
                        doc_raw.as_deref(),
                        phone_raw.as_deref(),
                        "telefono",
                        "DUPLICATE_DOCUMENT_PHONE",
                        &val,
                    )?;
                } else {
                    publishable_rows += 1;
                }
            }
            DedupPolicy::ErrorOnDocument => {
                if !seen_dedup_keys.insert(dkey) {
                    invalid_rows += 1;
                    write_error(
                        row_num,
                        doc_raw.as_deref(),
                        phone_raw.as_deref(),
                        "documento",
                        "DUPLICATE_DOCUMENT",
                        doc_raw.as_deref().unwrap_or(""),
                    )?;
                } else {
                    publishable_rows += 1;
                }
            }
            DedupPolicy::SilentSkipRecordHash => {
                if !seen_dedup_keys.insert(dkey) {
                    *extra_metrics
                        .entry("duplicates_exact".to_string())
                        .or_insert(0) += 1;
                    push_warning(
                        row_num,
                        doc_raw.as_deref(),
                        phone_raw.as_deref(),
                        "registro",
                        "DUPLICATE_EXACT",
                    );
                } else {
                    publishable_rows += 1;
                }
            }
        }

        Ok(())
    })?;

    // Header checks matching PHP analyzers
    let expected: HashSet<&str> = dataset.expected_headers().iter().copied().collect();
    let actual: HashSet<&str> = headers.iter().map(String::as_str).collect();
    let missing_headers = expected.difference(&actual).count();
    let extra_headers = actual.difference(&expected).count();
    if missing_headers > 0 {
        write_error(1, None, None, "headers", "HEADERS_MISSING", "")?;
    }
    if extra_headers > 0 {
        write_error(1, None, None, "headers", "HEADERS_EXTRA", "")?;
    }

    if let Some(mut w) = csv_writer {
        w.flush()
            .map_err(|e| EtlError::FileSecurity(format!("Error cerrando CSV de errores: {e}")))?;
    }

    let unique_count = seen_dedup_keys.len() as u64;
    match dataset {
        SearchDataset::Correos => {
            extra_metrics.insert("unique_emails".to_string(), unique_count);
        }
        SearchDataset::Direcciones => {
            extra_metrics.insert("addresses".to_string(), unique_count);
        }
        SearchDataset::Vehiculos => {
            extra_metrics.insert("vehicles".to_string(), unique_count);
        }
        SearchDataset::Propiedades => {
            extra_metrics.insert("properties".to_string(), unique_count);
        }
        SearchDataset::SbsResumen | SearchDataset::SbsDetalle | SearchDataset::LaboralEssalud => {
            extra_metrics.insert("unique_records".to_string(), unique_count);
            extra_metrics.insert("periods".to_string(), seen_periods.len() as u64);
        }
        _ => {}
    }

    let valid_rows = publishable_rows;
    let sample_row_count = sample_rows.len();
    let truncated = total_rows as usize > sample_row_count;

    Ok(AnalyzePreviewOutput {
        schema_version: 1,
        dataset_code: dataset.code().to_string(),
        headers,
        rows: sample_rows,
        sample_row_count,
        empty_rows_skipped: 0,
        truncated,
        duration_seconds: (started.elapsed().as_secs_f64() * 1_000_000.0).round() / 1_000_000.0,
        peak_memory_mb: process_peak_memory_mb(),
        errors_csv_written,
        analysis: PreviewAnalysisPayload {
            total_rows,
            valid_rows,
            invalid_rows,
            unique_documents: unique_documents.len(),
            unique_phones: unique_phones.len(),
            duplicate_document_phones,
            invalid_documents,
            invalid_phones,
            invalid_operators,
            ambiguous_operators,
            invalid_dates,
            empty_rows: 0,
            missing_headers,
            extra_headers,
            estimated_scope: scope_documents.len(),
            total_errors,
            errors: errors_sample,
            warnings_total,
            warnings: warnings_sample,
            metrics: extra_metrics,
        },
    })
}
