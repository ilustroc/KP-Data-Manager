use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;

use crate::domain::hashing::{record_hash, NormalizedFieldValue};
use crate::domain::models::{
    BatchRecord, CellValue, RawCellValue, RowError, SearchPhoneRecord, SearchSilverRecord,
};
use crate::domain::normalizers::{
    cell_to_text, collapse_whitespace, is_valid_dni, normalize_optional_excel_date, value_for_error,
};
use crate::errors::EtlError;
use crate::profiles::search::{build_raw_record, NormalizedRowOutcome};

pub const PHONE_FIELDS: &[&str] = &["documento", "telefono", "operador_raw", "fecha_data"];

/// Ordered by descending length so longer operators (e.g. `FLASH MOBILE`, `GUINEA MOBILE`)
/// take precedence over shorter substrings (`FLASH`, `GUINEA`).
const OPERATORS_BY_DESC_LEN: &[&str] = &[
    "GUINEA MOBILE",
    "FLASH MOBILE",
    "MOVISTAR",
    "ESSALUD",
    "VIRGIN",
    "GUINEA",
    "SUNAT",
    "BITEL",
    "CLARO",
    "ENTEL",
    "FLASH",
    "MINSA",
    "WIN",
];

pub fn is_valid_phone(phone: &str) -> bool {
    let bytes = phone.as_bytes();
    if bytes.len() != 9 || bytes[0] != b'9' || !bytes.iter().all(u8::is_ascii_digit) {
        return false;
    }
    if bytes.iter().all(|&b| b == bytes[0]) {
        return false;
    }
    phone != "900000000" && phone != "911111111"
}

fn is_ascii_alnum_upper(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

/// Exact equivalent of Python `operator_matcher.match_operator(uppercase)`.
pub fn match_operator(uppercase: &str) -> Result<&'static str, &'static str> {
    let bytes = uppercase.as_bytes();
    let mut found: HashSet<&'static str> = HashSet::new();
    let mut i = 0;

    while i < bytes.len() {
        let prev_ok = i == 0 || !is_ascii_alnum_upper(bytes[i - 1]);
        let mut matched: Option<&'static str> = None;
        if prev_ok {
            for &op in OPERATORS_BY_DESC_LEN {
                let end = i + op.len();
                if end <= bytes.len() && &bytes[i..end] == op.as_bytes() {
                    let next_ok = end == bytes.len() || !is_ascii_alnum_upper(bytes[end]);
                    if next_ok {
                        matched = Some(op);
                        break;
                    }
                }
            }
        }
        if let Some(op) = matched {
            found.insert(op);
            i += op.len();
        } else {
            // Advance safely by one UTF-8 character
            let ch_len = uppercase[i..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
            i += ch_len;
        }
    }

    match found.len() {
        0 => Err("OPERATOR_INVALID"),
        1 => Ok(*found.iter().next().expect("single element")),
        _ => Err("OPERATOR_AMBIGUOUS"),
    }
}

fn is_iso_date_literal(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

pub fn normalize_phone_date(cell: &CellValue) -> Result<chrono::NaiveDate, &'static str> {
    if let RawCellValue::Str(s) = &cell.value {
        if !is_iso_date_literal(s.trim()) {
            return Err("DATE_INVALID");
        }
    }
    match normalize_optional_excel_date(cell) {
        Ok(Some(d)) => Ok(d),
        _ => Err("DATE_INVALID"),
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
        EtlError::StructuralFile("El batch no contiene contexto TELEFONOS completo.".to_string())
    })?;
    if batch.dataset_code.as_deref() != Some("TELEFONOS") {
        return Err(EtlError::StructuralFile(
            "El batch no contiene contexto TELEFONOS completo.".to_string(),
        ));
    }

    let raw = build_raw_record(
        row_number,
        headers,
        cells,
        batch,
        "TELEFONOS",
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

    let doc_cell = get_cell("documento");
    let documento = match cell_to_text(doc_cell) {
        Ok(Some(d)) if is_valid_dni(&d) => Some(d),
        _ => {
            push_err(&mut errors, "documento", doc_cell, "DOCUMENT_INVALID");
            None
        }
    };

    let phone_cell = get_cell("telefono");
    let telefono = match cell_to_text(phone_cell) {
        Ok(Some(p)) if is_valid_phone(&p) => Some(p),
        _ => {
            push_err(&mut errors, "telefono", phone_cell, "PHONE_INVALID");
            None
        }
    };

    let op_cell = get_cell("operador_raw");
    let op_result = match cell_to_text(op_cell) {
        Ok(opt_text) => {
            let raw_op = opt_text
                .as_deref()
                .map(collapse_whitespace)
                .unwrap_or_default();
            let upper = raw_op.to_uppercase();
            match match_operator(&upper) {
                Ok(op) => Some((raw_op, op.to_string())),
                Err(code) => {
                    push_err(&mut errors, "operador_raw", op_cell, code);
                    None
                }
            }
        }
        Err(_) => {
            push_err(&mut errors, "operador_raw", op_cell, "OPERATOR_INVALID");
            None
        }
    };

    let date_cell = get_cell("fecha_data");
    let fecha_data = match normalize_phone_date(date_cell) {
        Ok(d) => Some(d),
        Err(code) => {
            push_err(&mut errors, "fecha_data", date_cell, code);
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
    let telefono = telefono.expect("checked");
    let (operador_raw, operador) = op_result.expect("checked");
    let fecha_data = fecha_data.expect("checked");

    let rec_hash = record_hash(&[
        ("documento", NormalizedFieldValue::Str(&documento)),
        ("telefono", NormalizedFieldValue::Str(&telefono)),
        ("operador_raw", NormalizedFieldValue::Str(&operador_raw)),
        ("operador", NormalizedFieldValue::Str(&operador)),
        ("fecha_data", NormalizedFieldValue::Date(fecha_data)),
    ]);

    Ok(NormalizedRowOutcome {
        raw,
        record: Some(SearchSilverRecord::Telefono(SearchPhoneRecord {
            source_row: row_number,
            documento,
            telefono,
            operador,
            operador_raw,
            fecha_data,
            source_code: source_code.to_string(),
            batch_id: batch.batch_id,
            record_hash: rec_hash,
            created_at: ingested_at,
        })),
        errors: Vec::new(),
        warnings: Vec::new(),
    })
}
