use std::collections::HashMap;
use std::str::FromStr;

use chrono::NaiveDateTime;
use rust_decimal::Decimal;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchSbsDetailRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{
    cell_to_text, dmf5_nonnegative_u32, dmf5_optional_decimal, dmf5_optional_text, is_valid_digits,
    is_valid_dni, is_valid_period_yyyymm, value_for_error,
};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const SBS_DETAIL_FIELDS: &[&str] = &[
    "fecha_reporte_sbs",
    "documento",
    "cod_sbs",
    "entidad",
    "tipo_credito",
    "condicion",
    "monto",
    "dias_atraso",
];

pub const SBS_CONDITIONS: &[&str] = &["NOR", "CPP", "DEF", "DUD", "PER"];

pub fn is_sbs_condition(value: &str) -> bool {
    SBS_CONDITIONS.contains(&value)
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
        EtlError::StructuralFile("El batch no contiene contexto SBS_DETALLE completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("SBS_DETALLE") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto SBS_DETALLE completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "SBS_DETALLE",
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

    let amount_max = Decimal::from_str("9999999999999999.99").expect("valid max amount");

    // Shifted-column recovery (DM-F5 contract)
    let orig_tipo_cell = get_cell("tipo_credito");
    let orig_cond_cell = get_cell("condicion");
    let orig_monto_cell = get_cell("monto");
    let orig_dias_cell = get_cell("dias_atraso");

    let mut warnings: Vec<RowError> = Vec::new();
    let mut shifted_recovered = false;

    if let Ok(Some(tipo_text)) = cell_to_text(orig_tipo_cell) {
        let candidate = tipo_text.trim().to_uppercase();
        if is_sbs_condition(&candidate) {
            let cond_as_amount = dmf5_optional_decimal(
                orig_cond_cell,
                "AMOUNT_INVALID",
                2,
                Decimal::ZERO,
                amount_max,
            );
            let monto_as_days = dmf5_nonnegative_u32(orig_monto_cell, "DAYS_OVERDUE_INVALID");
            let dias_empty = matches!(cell_to_text(orig_dias_cell), Ok(None));

            if matches!(cond_as_amount, Ok(Some(_))) && monto_as_days.is_ok() && dias_empty {
                shifted_recovered = true;
                warnings.push(RowError {
                    batch_id: batch.batch_id,
                    row_number,
                    field: "tipo_credito".to_string(),
                    value: Some(String::new()),
                    message: "SBS_DETAIL_SHIFTED_COLUMNS_RECOVERED".to_string(),
                    created_at: ingested_at,
                });
            } else {
                return Ok(NormalizedRowOutcome {
                    raw,
                    record: None,
                    errors: vec![RowError {
                        batch_id: batch.batch_id,
                        row_number,
                        field: "tipo_credito".to_string(),
                        value: value_for_error(orig_tipo_cell, error_value_max_length),
                        message: "SBS_DETAIL_COLUMN_SHIFT_AMBIGUOUS".to_string(),
                        created_at: ingested_at,
                    }],
                    warnings: Vec::new(),
                });
            }
        }
    }

    let eff_tipo_cell = if shifted_recovered {
        &null_cell
    } else {
        orig_tipo_cell
    };
    let eff_cond_cell = if shifted_recovered {
        orig_tipo_cell
    } else {
        orig_cond_cell
    };
    let eff_monto_cell = if shifted_recovered {
        orig_cond_cell
    } else {
        orig_monto_cell
    };
    let eff_dias_cell = if shifted_recovered {
        orig_monto_cell
    } else {
        orig_dias_cell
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

    let period_cell = get_cell("fecha_reporte_sbs");
    let fecha_reporte_sbs = match cell_to_text(period_cell) {
        Ok(Some(p)) if is_valid_period_yyyymm(&p) => Some(p),
        _ => {
            push_err(
                &mut errors,
                "fecha_reporte_sbs",
                period_cell,
                "PERIOD_INVALID".to_string(),
            );
            None
        }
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

    let cod_cell = get_cell("cod_sbs");
    let cod_sbs = match cell_to_text(cod_cell) {
        Ok(Some(c)) if is_valid_digits(&c, 10) => Some(c),
        _ => {
            push_err(
                &mut errors,
                "cod_sbs",
                cod_cell,
                "COD_SBS_INVALID".to_string(),
            );
            None
        }
    };

    let entidad_cell = get_cell("entidad");
    let entidad = match dmf5_optional_text(entidad_cell, 255, "ENTIDAD", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "entidad", entidad_cell, e.to_string());
            None
        }
    };

    let tipo_credito = match dmf5_optional_text(eff_tipo_cell, 500, "TIPO_CREDITO", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "tipo_credito", eff_tipo_cell, e.to_string());
            None
        }
    };

    let condicion = match dmf5_optional_text(eff_cond_cell, 8, "CONDICION", true) {
        Ok(Some(c)) if is_sbs_condition(&c) => Some(c),
        Ok(Some(_)) => {
            push_err(
                &mut errors,
                "condicion",
                eff_cond_cell,
                "CONDITION_INVALID".to_string(),
            );
            None
        }
        Ok(None) => None,
        Err(e) => {
            push_err(&mut errors, "condicion", eff_cond_cell, e.to_string());
            None
        }
    };

    let monto = match dmf5_optional_decimal(
        eff_monto_cell,
        "AMOUNT_INVALID",
        2,
        Decimal::ZERO,
        amount_max,
    ) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "monto", eff_monto_cell, e.to_string());
            None
        }
    };

    let dias_atraso = match dmf5_nonnegative_u32(eff_dias_cell, "DAYS_OVERDUE_INVALID") {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "dias_atraso", eff_dias_cell, e.to_string());
            None
        }
    };

    if !errors.is_empty() {
        return Ok(NormalizedRowOutcome {
            raw,
            record: None,
            errors,
            warnings,
        });
    }

    let fecha_reporte_sbs = fecha_reporte_sbs.expect("checked");
    let documento = documento.expect("checked");
    let cod_sbs = cod_sbs.expect("checked");

    let rec_hash = record_hash(&[
        (
            "fecha_reporte_sbs",
            NormalizedFieldValue::Str(&fecha_reporte_sbs),
        ),
        ("documento", NormalizedFieldValue::Str(&documento)),
        ("cod_sbs", NormalizedFieldValue::Str(&cod_sbs)),
        ("entidad", NormalizedFieldValue::opt_str(entidad.as_deref())),
        (
            "tipo_credito",
            NormalizedFieldValue::opt_str(tipo_credito.as_deref()),
        ),
        (
            "condicion",
            NormalizedFieldValue::opt_str(condicion.as_deref()),
        ),
        ("monto", NormalizedFieldValue::opt_decimal(monto)),
        ("dias_atraso", NormalizedFieldValue::opt_u32(dias_atraso)),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::SbsDetalle(SearchSbsDetailRecord {
            source_row: row_number,
            fecha_reporte_sbs,
            documento,
            cod_sbs,
            entidad,
            tipo_credito,
            condicion,
            monto,
            dias_atraso,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings,
    })
}
