use std::collections::HashMap;

use chrono::NaiveDateTime;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchPropertyRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{
    cell_to_text, is_valid_dni, normalize_collapsed_text, value_for_error,
};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const PROPERTY_FIELDS: &[&str] = &[
    "documento",
    "partida_registral",
    "zona_registral",
    "oficina",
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
        EtlError::StructuralFile("El batch no contiene contexto PROPIEDADES completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("PROPIEDADES") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto PROPIEDADES completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "PROPIEDADES",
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
        Ok(Some(d)) if is_valid_dni(&d) => Some(d),
        _ => {
            push_err(
                &mut errors,
                "documento",
                doc_cell,
                "DOCUMENT_INVALID".to_string(),
            );
            None
        }
    };

    let partida_cell = get_cell("partida_registral");
    let partida_registral =
        match normalize_collapsed_text(partida_cell, 100, "Partida registral", true) {
            Ok(Some(v)) => Some(v.to_uppercase()),
            _ => {
                push_err(
                    &mut errors,
                    "partida_registral",
                    partida_cell,
                    "PROPERTY_INVALID".to_string(),
                );
                None
            }
        };

    let zona_cell = get_cell("zona_registral");
    let zona_registral = match normalize_collapsed_text(zona_cell, 255, "Zona registral", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "zona_registral", zona_cell, e.to_string());
            None
        }
    };

    let oficina_cell = get_cell("oficina");
    let oficina = match normalize_collapsed_text(oficina_cell, 150, "Oficina", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "oficina", oficina_cell, e.to_string());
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
    let partida_registral = partida_registral.expect("checked");

    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str(&documento)),
        (
            "partida_registral",
            NormalizedFieldValue::Str(&partida_registral),
        ),
        (
            "zona_registral",
            NormalizedFieldValue::opt_str(zona_registral.as_deref()),
        ),
        ("oficina", NormalizedFieldValue::opt_str(oficina.as_deref())),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::Propiedad(SearchPropertyRecord {
            source_row: row_number,
            documento,
            partida_registral,
            zona_registral,
            oficina,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
