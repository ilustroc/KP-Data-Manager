use std::collections::HashMap;
use std::str::FromStr;

use chrono::NaiveDateTime;
use rust_decimal::Decimal;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchEssaludRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{
    cell_to_text, dmf5_optional_decimal, dmf5_optional_text, is_valid_digits, is_valid_dni,
    is_valid_period_yyyymm, value_for_error,
};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const ESSALUD_FIELDS: &[&str] = &[
    "documento",
    "periodo",
    "ruc",
    "nombre_empresa",
    "sueldo",
    "situacion",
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
        EtlError::StructuralFile(
            "El batch no contiene contexto LABORAL_ESSALUD completo.".to_string(),
        )
    })?;
    if batch.dataset_code.as_deref() != Some("LABORAL_ESSALUD") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto LABORAL_ESSALUD completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "LABORAL_ESSALUD",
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

    let period_cell = get_cell("periodo");
    let periodo = match cell_to_text(period_cell) {
        Ok(Some(p)) if is_valid_period_yyyymm(&p) => Some(p),
        _ => {
            push_err(
                &mut errors,
                "periodo",
                period_cell,
                "PERIOD_INVALID".to_string(),
            );
            None
        }
    };

    let ruc_cell = get_cell("ruc");
    let ruc = match cell_to_text(ruc_cell) {
        Ok(Some(r)) if is_valid_digits(&r, 11) => Some(r),
        _ => {
            push_err(&mut errors, "ruc", ruc_cell, "RUC_INVALID".to_string());
            None
        }
    };

    let emp_cell = get_cell("nombre_empresa");
    let nombre_empresa = match dmf5_optional_text(emp_cell, 255, "NOMBRE_EMPRESA", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "nombre_empresa", emp_cell, e.to_string());
            None
        }
    };

    let sueldo_cell = get_cell("sueldo");
    let max_salary = Decimal::from_str("9999999999999999.99").expect("valid max salary");
    let sueldo =
        match dmf5_optional_decimal(sueldo_cell, "SALARY_INVALID", 2, Decimal::ZERO, max_salary) {
            Ok(v) => v,
            Err(e) => {
                push_err(&mut errors, "sueldo", sueldo_cell, e.to_string());
                None
            }
        };

    let sit_cell = get_cell("situacion");
    let situacion = match dmf5_optional_text(sit_cell, 20, "SITUACION", true) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "situacion", sit_cell, e.to_string());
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
    let periodo = periodo.expect("checked");
    let ruc = ruc.expect("checked");

    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str(&documento)),
        ("periodo", NormalizedFieldValue::Str(&periodo)),
        ("ruc", NormalizedFieldValue::Str(&ruc)),
        (
            "nombre_empresa",
            NormalizedFieldValue::opt_str(nombre_empresa.as_deref()),
        ),
        ("sueldo", NormalizedFieldValue::opt_decimal(sueldo)),
        (
            "situacion",
            NormalizedFieldValue::opt_str(situacion.as_deref()),
        ),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::LaboralEssalud(SearchEssaludRecord {
            source_row: row_number,
            documento,
            periodo,
            ruc,
            nombre_empresa,
            sueldo,
            situacion,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
