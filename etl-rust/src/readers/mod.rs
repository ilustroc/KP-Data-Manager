pub mod csv_reader;
pub mod xlsx_reader;

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use crate::domain::models::{CellValue, RawCellValue};
use crate::domain::normalizers::cell_to_text;
use crate::errors::EtlError;

#[derive(Debug, Clone, Serialize)]
pub struct PreviewOutput {
    pub schema_version: u8,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub sample_row_count: usize,
    pub empty_rows_skipped: u64,
    pub truncated: bool,
    pub duration_seconds: f64,
    pub peak_memory_mb: Option<f64>,
}

pub fn validate_headers(raw_headers: Vec<String>) -> Result<Vec<String>, EtlError> {
    let mut headers: Vec<String> = raw_headers
        .into_iter()
        .map(|h| h.replace('\u{00A0}', " ").trim().to_string())
        .collect();

    while headers.last().is_some_and(|h| h.is_empty()) {
        headers.pop();
    }

    if headers.is_empty() || headers.iter().any(|h| h.is_empty()) {
        return Err(EtlError::StructuralFile(
            "Todos los encabezados SEARCH deben tener nombre.".to_string(),
        ));
    }

    let mut seen = HashSet::with_capacity(headers.len());
    for h in &headers {
        if !seen.insert(h.as_str()) {
            return Err(EtlError::StructuralFile(
                "El archivo SEARCH contiene encabezados duplicados.".to_string(),
            ));
        }
    }

    Ok(headers)
}

pub fn is_row_empty(cells: &[CellValue]) -> bool {
    cells.iter().all(|c| match &c.value {
        RawCellValue::Null => true,
        RawCellValue::Str(s) => s.trim().is_empty(),
        _ => false,
    })
}

pub fn render_preview_cell(cell: &CellValue) -> Option<String> {
    cell_to_text(cell).ok().flatten()
}

pub fn preview_file(path: &Path, extension: &str, limit: usize) -> Result<PreviewOutput, EtlError> {
    match extension.to_ascii_lowercase().as_str() {
        "csv" => csv_reader::preview_csv(path, limit),
        "xlsx" => xlsx_reader::preview_xlsx(path, limit),
        other => Err(EtlError::StructuralFile(format!(
            "Extensión SEARCH no soportada: {other}."
        ))),
    }
}

pub fn stream_file<F>(path: &Path, extension: &str, on_row: F) -> Result<Vec<String>, EtlError>
where
    F: FnMut(u64, &[String], Vec<CellValue>) -> Result<(), EtlError>,
{
    match extension.to_ascii_lowercase().as_str() {
        "csv" => csv_reader::stream_csv(path, on_row),
        "xlsx" => xlsx_reader::stream_xlsx(path, on_row),
        other => Err(EtlError::StructuralFile(format!(
            "Extensión SEARCH no soportada: {other}."
        ))),
    }
}
