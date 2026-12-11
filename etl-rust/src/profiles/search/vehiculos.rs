use std::collections::HashMap;

use chrono::NaiveDateTime;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RowError, SearchSilverRecord, SearchVehicleRecord,
};
use crate::domain::normalizers::{
    cell_to_text, dmf5_nonnegative_u32, is_valid_dni, normalize_collapsed_text, normalize_year,
    value_for_error,
};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const VEHICLE_FIELDS: &[&str] = &[
    "documento",
    "nombre_completo_fuente",
    "clase",
    "anio_compra",
    "anio_fabricacion",
    "marca",
    "placa_original",
    "numero_transferencias",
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
        EtlError::StructuralFile("El batch no contiene contexto VEHICULOS completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("VEHICULOS") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto VEHICULOS completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "VEHICULOS",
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

    let name_cell = get_cell("nombre_completo_fuente");
    let nombre_completo_fuente =
        match normalize_collapsed_text(name_cell, 500, "Nombre completo", false) {
            Ok(v) => v,
            Err(e) => {
                push_err(
                    &mut errors,
                    "nombre_completo_fuente",
                    name_cell,
                    e.to_string(),
                );
                None
            }
        };

    let clase_cell = get_cell("clase");
    let clase = match normalize_collapsed_text(clase_cell, 100, "Clase", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "clase", clase_cell, e.to_string());
            None
        }
    };

    let compra_cell = get_cell("anio_compra");
    let anio_compra = match normalize_year(compra_cell) {
        Ok(v) => v,
        Err(_) => {
            push_err(
                &mut errors,
                "anio_compra",
                compra_cell,
                "YEAR_INVALID".to_string(),
            );
            None
        }
    };

    let fab_cell = get_cell("anio_fabricacion");
    let anio_fabricacion = match normalize_year(fab_cell) {
        Ok(v) => v,
        Err(_) => {
            push_err(
                &mut errors,
                "anio_fabricacion",
                fab_cell,
                "YEAR_INVALID".to_string(),
            );
            None
        }
    };

    let marca_cell = get_cell("marca");
    let marca = match normalize_collapsed_text(marca_cell, 150, "Marca", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "marca", marca_cell, e.to_string());
            None
        }
    };

    let placa_cell = get_cell("placa_original");
    let placa_original = match normalize_collapsed_text(placa_cell, 50, "Placa", false) {
        Ok(v) => v,
        Err(e) => {
            push_err(&mut errors, "placa_original", placa_cell, e.to_string());
            None
        }
    };

    let trans_cell = get_cell("numero_transferencias");
    let numero_transferencias = match dmf5_nonnegative_u32(trans_cell, "TRANSFER_INVALID") {
        Ok(v) => v,
        Err(_) => {
            push_err(
                &mut errors,
                "numero_transferencias",
                trans_cell,
                "TRANSFER_INVALID".to_string(),
            );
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
    let placa = placa_original.as_ref().map(|p| p.to_uppercase());

    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str(&documento)),
        (
            "nombre_completo_fuente",
            NormalizedFieldValue::opt_str(nombre_completo_fuente.as_deref()),
        ),
        ("clase", NormalizedFieldValue::opt_str(clase.as_deref())),
        ("anio_compra", NormalizedFieldValue::opt_u16(anio_compra)),
        (
            "anio_fabricacion",
            NormalizedFieldValue::opt_u16(anio_fabricacion),
        ),
        ("marca", NormalizedFieldValue::opt_str(marca.as_deref())),
        (
            "placa_original",
            NormalizedFieldValue::opt_str(placa_original.as_deref()),
        ),
        (
            "numero_transferencias",
            NormalizedFieldValue::opt_u32(numero_transferencias),
        ),
        ("placa", NormalizedFieldValue::opt_str(placa.as_deref())),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::Vehiculo(SearchVehicleRecord {
            source_row: row_number,
            documento,
            nombre_completo_fuente,
            clase,
            anio_compra,
            anio_fabricacion,
            marca,
            placa,
            placa_original,
            numero_transferencias,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
