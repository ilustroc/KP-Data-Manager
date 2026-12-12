use std::collections::HashMap;

use chrono::NaiveDateTime;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchFamilyRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{cell_to_text, value_for_error};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const FAMILY_FIELDS: &[&str] = &[
    "documento",
    "documento_familiar",
    "paterno_familiar",
    "materno_familiar",
    "nombres_familiar",
    "nacimiento_familiar",
    "tipo_familiar",
];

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
        EtlError::StructuralFile("El batch no contiene contexto FAMILIA completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("FAMILIA") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto FAMILIA completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "FAMILIA",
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
    let push_err = |errors: &mut Vec<RowError>, field: &str, cell: &CellValue, msg: String| {
        errors.push(RowError {
            batch_id: batch.batch_id,
            row_number,
            field: field.to_string(),
            value: value_for_error(cell, error_value_max_length),
            message: msg,
            created_at: ingested_at,
        });
    };

    let doc_cell = get_cell("documento");
    let documento = match cell_to_text(doc_cell) {
        Ok(Some(v)) => Some(v),
        Ok(None) => {
            push_err(
                &mut errors,
                "documento",
                doc_cell,
                "DOCUMENT_REQUIRED".to_string(),
            );
            None
        }
        Err(e) => {
            push_err(&mut errors, "documento", doc_cell, e.to_string());
            None
        }
    };

    let mut opt_field = |field: &str| -> Option<String> {
        let cell = get_cell(field);
        match cell_to_text(cell) {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, field, cell, e.to_string());
                None
            }
        }
    };

    let documento_familiar = opt_field("documento_familiar");
    let paterno_familiar = opt_field("paterno_familiar");
    let materno_familiar = opt_field("materno_familiar");
    let nombres_familiar = opt_field("nombres_familiar");
    let nacimiento_familiar = opt_field("nacimiento_familiar");
    let tipo_familiar = opt_field("tipo_familiar");

    if !errors.is_empty() {
        return Ok(NormalizedRowOutcome {
            raw,
            record: None,
            errors,
            warnings: Vec::new(),
        });
    }

    let documento = documento.expect("checked");
    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str(&documento)),
        (
            "documento_familiar",
            NormalizedFieldValue::opt_str(documento_familiar.as_deref()),
        ),
        (
            "paterno_familiar",
            NormalizedFieldValue::opt_str(paterno_familiar.as_deref()),
        ),
        (
            "materno_familiar",
            NormalizedFieldValue::opt_str(materno_familiar.as_deref()),
        ),
        (
            "nombres_familiar",
            NormalizedFieldValue::opt_str(nombres_familiar.as_deref()),
        ),
        (
            "nacimiento_familiar",
            NormalizedFieldValue::opt_str(nacimiento_familiar.as_deref()),
        ),
        (
            "tipo_familiar",
            NormalizedFieldValue::opt_str(tipo_familiar.as_deref()),
        ),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::Familia(SearchFamilyRecord {
            source_row: row_number,
            documento,
            documento_familiar,
            paterno_familiar,
            materno_familiar,
            nombres_familiar,
            nacimiento_familiar,
            tipo_familiar,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            source_row_number: u32::try_from(row_number).unwrap_or(u32::MAX),
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
