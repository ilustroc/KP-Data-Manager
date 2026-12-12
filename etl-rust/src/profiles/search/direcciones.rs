use std::collections::HashMap;

use chrono::NaiveDateTime;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchAddressRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{
    cell_to_text, extract_procedencia_anio, is_valid_dni, normalize_collapsed_text, value_for_error,
};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const ADDRESS_FIELDS: &[&str] = &[
    "documento",
    "direccion",
    "departamento",
    "provincia",
    "distrito",
    "data_procedencia",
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
        EtlError::StructuralFile("El batch no contiene contexto DIRECCIONES completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("DIRECCIONES") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto DIRECCIONES completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "DIRECCIONES",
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

    let dir_cell = get_cell("direccion");
    let direccion = match normalize_collapsed_text(dir_cell, 1000, "Dirección", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "direccion", dir_cell, e.to_string());
            None
        }
    };

    let dep_cell = get_cell("departamento");
    let departamento = match normalize_collapsed_text(dep_cell, 150, "Departamento", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "departamento", dep_cell, e.to_string());
            None
        }
    };

    let prov_cell = get_cell("provincia");
    let provincia = match normalize_collapsed_text(prov_cell, 150, "Provincia", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "provincia", prov_cell, e.to_string());
            None
        }
    };

    let dist_cell = get_cell("distrito");
    let distrito = match normalize_collapsed_text(dist_cell, 150, "Distrito", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "distrito", dist_cell, e.to_string());
            None
        }
    };

    let proc_cell = get_cell("data_procedencia");
    let data_procedencia = match normalize_collapsed_text(proc_cell, 255, "Data procedencia", false)
    {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "data_procedencia", proc_cell, e.to_string());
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

    // Empty address rule: all 4 geographic fields None -> Bronze + Scope, no Silver, no error
    if direccion.is_none() && departamento.is_none() && provincia.is_none() && distrito.is_none() {
        return Ok(NormalizedRowOutcome {
            raw,
            record: None,
            errors: Vec::new(),
            warnings: vec![RowError {
                batch_id: batch.batch_id,
                row_number,
                field: "direccion".to_string(),
                value: None,
                message: "EMPTY_ADDRESS".to_string(),
                created_at: ingested_at,
            }],
        });
    }

    let documento = documento.expect("checked");
    let procedencia_anio = extract_procedencia_anio(data_procedencia.as_deref());

    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str(&documento)),
        (
            "direccion",
            NormalizedFieldValue::opt_str(direccion.as_deref()),
        ),
        (
            "departamento",
            NormalizedFieldValue::opt_str(departamento.as_deref()),
        ),
        (
            "provincia",
            NormalizedFieldValue::opt_str(provincia.as_deref()),
        ),
        (
            "distrito",
            NormalizedFieldValue::opt_str(distrito.as_deref()),
        ),
        (
            "data_procedencia",
            NormalizedFieldValue::opt_str(data_procedencia.as_deref()),
        ),
        (
            "procedencia_anio",
            NormalizedFieldValue::opt_u16(procedencia_anio),
        ),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::Direccion(SearchAddressRecord {
            source_row: row_number,
            documento,
            direccion,
            departamento,
            provincia,
            distrito,
            data_procedencia,
            procedencia_anio,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
