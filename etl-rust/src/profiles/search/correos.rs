use std::collections::HashMap;

use chrono::NaiveDateTime;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchEmailRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{cell_to_text, is_valid_dni, value_for_error};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const EMAIL_FIELDS: &[&str] = &["documento", "correo_original"];

pub fn is_valid_email(value: &str) -> bool {
    if value.chars().count() > 254 {
        return false;
    }
    if value.to_lowercase() == "sincorreo@sincorreo.com" {
        return false;
    }
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = value.split('@');
    let Some(local) = parts.next() else {
        return false;
    };
    let Some(domain) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || local.is_empty() || domain.is_empty() {
        return false;
    }
    if let Some(dot_pos) = domain.find('.') {
        dot_pos > 0 && dot_pos + 1 < domain.len()
    } else {
        false
    }
}

pub fn normalize(
    row_number: u64,
    headers: &[String],
    cells: &[CellValue],
    target_positions: &HashMap<String, usize>,
    batch: &BatchRecord,
    ingested_at: NaiveDateTime,
    error_value_max_length: usize,
) -> Result<NormalizedRowOutcome, EtlError> {
    let source_code = batch.source_code.as_deref().ok_or_else(|| {
        EtlError::StructuralFile("El batch no contiene contexto CORREOS completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("CORREOS") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto CORREOS completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "CORREOS",
        source_code,
        ingested_at,
    );

    let null_cell = CellValue::null();
    let get_cell = |field: &str| -> &CellValue {
        target_positions
            .get(field)
            .and_then(|&pos| cells.get(pos))
            .unwrap_or(&null_cell)
    };

    let mut errors: Vec<RowError> = Vec::new();
    let doc_cell = get_cell("documento");
    let documento = match cell_to_text(doc_cell) {
        Ok(Some(d)) if is_valid_dni(&d) => Some(d),
        _ => {
            errors.push(RowError {
                batch_id: batch.batch_id,
                row_number,
                field: "documento".to_string(),
                value: value_for_error(doc_cell, error_value_max_length),
                message: "DOCUMENT_INVALID".to_string(),
                created_at: ingested_at,
            });
            None
        }
    };

    let email_cell = get_cell("correo_original");
    let correo_original = match cell_to_text(email_cell) {
        Ok(Some(e)) if is_valid_email(&e) => Some(e),
        _ => {
            errors.push(RowError {
                batch_id: batch.batch_id,
                row_number,
                field: "correo_original".to_string(),
                value: value_for_error(email_cell, error_value_max_length),
                message: "EMAIL_INVALID".to_string(),
                created_at: ingested_at,
            });
            None
        }
    };

    if !errors.is_empty() {
        return Ok(NormalizedRowOutcome {
            raw,
            record: None,
            errors,
            warnings: Vec::new(),
        });
    }

    let documento = documento.expect("checked");
    let correo_original = correo_original.expect("checked");
    let correo = correo_original.to_lowercase();

    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str(&documento)),
        ("correo", NormalizedFieldValue::Str(&correo)),
        (
            "correo_original",
            NormalizedFieldValue::Str(&correo_original),
        ),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::Correo(SearchEmailRecord {
            source_row: row_number,
            documento,
            correo,
            correo_original,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
