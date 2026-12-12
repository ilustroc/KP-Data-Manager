use std::collections::HashMap;
use std::str::FromStr;

use chrono::NaiveDateTime;
use rust_decimal::Decimal;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchSbsSummaryRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{
    cell_to_text, dmf5_nonnegative_u32, dmf5_optional_decimal, is_valid_digits, is_valid_dni,
    is_valid_period_yyyymm, value_for_error,
};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const SBS_SUMMARY_FIELDS: &[&str] = &[
    "cod_sbs",
    "fecha_reporte_sbs",
    "documento",
    "cantidad_empresas",
    "calificacion_normal",
    "calificacion_cpp",
    "calificacion_deficiente",
    "calificacion_dudoso",
    "calificacion_perdida",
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
        EtlError::StructuralFile("El batch no contiene contexto SBS_RESUMEN completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("SBS_RESUMEN") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto SBS_RESUMEN completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "SBS_RESUMEN",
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
    let push_err = |errors: &mut Vec<RowError>, field: &str, cell: &CellValue, msg: &str| {
        errors.push(RowError {
            batch_id: batch.batch_id,
            row_number,
            field: field.to_string(),
            value: value_for_error(cell, error_value_max_length),
            message: msg.to_string(),
            created_at: ingested_at,
        });
    };

    let cod_cell = get_cell("cod_sbs");
    let cod_sbs = match cell_to_text(cod_cell) {
        Ok(Some(c)) if is_valid_digits(&c, 10) => Some(c),
        _ => {
            push_err(&mut errors, "cod_sbs", cod_cell, "COD_SBS_INVALID");
            None
        }
    };

    let period_cell = get_cell("fecha_reporte_sbs");
    let fecha_reporte_sbs = match cell_to_text(period_cell) {
        Ok(Some(p)) if is_valid_period_yyyymm(&p) => Some(p),
        _ => {
            push_err(
                &mut errors,
                "fecha_reporte_sbs",
                period_cell,
                "PERIOD_INVALID",
            );
            None
        }
    };

    let doc_cell = get_cell("documento");
    let documento = match cell_to_text(doc_cell) {
        Ok(Some(d)) if is_valid_dni(&d) => Some(d),
        _ => {
            push_err(&mut errors, "documento", doc_cell, "DOCUMENT_INVALID");
            None
        }
    };

    let comp_cell = get_cell("cantidad_empresas");
    let cantidad_empresas = match dmf5_nonnegative_u32(comp_cell, "COMPANY_COUNT_INVALID") {
        Ok(Some(v)) => Some(v),
        _ => {
            push_err(
                &mut errors,
                "cantidad_empresas",
                comp_cell,
                "COMPANY_COUNT_INVALID",
            );
            None
        }
    };

    let pct_min = Decimal::ZERO;
    let pct_max = Decimal::from(100);
    let mut parse_pct = |field: &str| -> Option<Decimal> {
        let cell = get_cell(field);
        match dmf5_optional_decimal(cell, "PERCENTAGE_INVALID", 4, pct_min, pct_max) {
            Ok(v) => v,
            Err(_) => {
                push_err(&mut errors, field, cell, "PERCENTAGE_INVALID");
                None
            }
        }
    };

    let calificacion_normal = parse_pct("calificacion_normal");
    let calificacion_cpp = parse_pct("calificacion_cpp");
    let calificacion_deficiente = parse_pct("calificacion_deficiente");
    let calificacion_dudoso = parse_pct("calificacion_dudoso");
    let calificacion_perdida = parse_pct("calificacion_perdida");

    if errors.is_empty() {
        if let (Some(n), Some(c), Some(df), Some(du), Some(p)) = (
            calificacion_normal,
            calificacion_cpp,
            calificacion_deficiente,
            calificacion_dudoso,
            calificacion_perdida,
        ) {
            let total = n + c + df + du + p;
            let low = Decimal::from_str("99.50").expect("valid decimal");
            let high = Decimal::from_str("100.50").expect("valid decimal");
            if total < low || total > high {
                errors.push(RowError {
                    batch_id: batch.batch_id,
                    row_number,
                    field: "calificaciones".to_string(),
                    value: Some(total.to_string()),
                    message: "SBS_PERCENTAGE_TOTAL_INVALID".to_string(),
                    created_at: ingested_at,
                });
            }
        }
    }

    if !errors.is_empty() {
        return Ok(NormalizedRowOutcome {
            raw,
            record: None,
            errors,
            warnings: Vec::new(),
        });
    }

    let cod_sbs = cod_sbs.expect("checked");
    let fecha_reporte_sbs = fecha_reporte_sbs.expect("checked");
    let documento = documento.expect("checked");
    let cantidad_empresas = cantidad_empresas.expect("checked");

    let rec_hash = record_hash(&[
        ("cod_sbs", NormalizedFieldValue::Str(&cod_sbs)),
        (
            "fecha_reporte_sbs",
            NormalizedFieldValue::Str(&fecha_reporte_sbs),
        ),
        ("documento", NormalizedFieldValue::Str(&documento)),
        (
            "cantidad_empresas",
            NormalizedFieldValue::U32(cantidad_empresas),
        ),
        (
            "calificacion_normal",
            NormalizedFieldValue::opt_decimal(calificacion_normal),
        ),
        (
            "calificacion_cpp",
            NormalizedFieldValue::opt_decimal(calificacion_cpp),
        ),
        (
            "calificacion_deficiente",
            NormalizedFieldValue::opt_decimal(calificacion_deficiente),
        ),
        (
            "calificacion_dudoso",
            NormalizedFieldValue::opt_decimal(calificacion_dudoso),
        ),
        (
            "calificacion_perdida",
            NormalizedFieldValue::opt_decimal(calificacion_perdida),
        ),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::SbsResumen(SearchSbsSummaryRecord {
            source_row: row_number,
            documento,
            cod_sbs,
            fecha_reporte_sbs,
            cantidad_empresas,
            calificacion_normal,
            calificacion_cpp,
            calificacion_deficiente,
            calificacion_dudoso,
            calificacion_perdida,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
