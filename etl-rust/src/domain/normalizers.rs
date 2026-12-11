use chrono::{Duration, NaiveDate};
use rust_decimal::Decimal;
use std::str::FromStr;

use crate::domain::models::{CellValue, RawCellValue};
use crate::errors::EtlError;

pub fn is_valid_dni(value: &str) -> bool {
    value.len() == 8 && value.bytes().all(|b| b.is_ascii_digit())
}

pub fn normalize_header(value: &str) -> String {
    value
        .replace('\u{00A0}', " ")
        .trim()
        .to_uppercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn cell_to_text(cell: &CellValue) -> Result<Option<String>, EtlError> {
    match &cell.value {
        RawCellValue::Null => Ok(None),
        RawCellValue::Str(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        RawCellValue::Bool(b) => Ok(Some(if *b {
            "TRUE".to_string()
        } else {
            "FALSE".to_string()
        })),
        RawCellValue::Int(i) => {
            let mut rendered = i.to_string();
            if *i >= 0 {
                if let Some(fmt) = cell.number_format.as_deref().map(str::trim) {
                    if !fmt.is_empty()
                        && fmt.bytes().all(|b| b == b'0')
                        && rendered.len() < fmt.len()
                    {
                        rendered = format!("{:0>width$}", rendered, width = fmt.len());
                    }
                }
            }
            Ok(Some(rendered))
        }
        RawCellValue::Decimal(d) => {
            let normalized = d.normalize();
            let mut rendered = normalized.to_string();
            if rendered.contains('.') {
                rendered = rendered
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string();
            }
            if !d.is_sign_negative() && d.fract().is_zero() {
                if let Some(fmt) = cell.number_format.as_deref().map(str::trim) {
                    if !fmt.is_empty()
                        && fmt.bytes().all(|b| b == b'0')
                        && rendered.len() < fmt.len()
                    {
                        rendered = format!("{:0>width$}", rendered, width = fmt.len());
                    }
                }
            }
            Ok(Some(rendered))
        }
        RawCellValue::Date(d) => Ok(Some(d.format("%Y-%m-%d").to_string())),
        RawCellValue::DateTime(dt) => Ok(Some(dt.format("%Y-%m-%d %H:%M:%S").to_string())),
        RawCellValue::Time(t) => Ok(Some(t.format("%H:%M:%S").to_string())),
    }
}

pub fn normalize_optional_text(
    cell: &CellValue,
    max_length: usize,
    field_label: &str,
) -> Result<Option<String>, EtlError> {
    let text = cell_to_text(cell)?;
    if let Some(ref s) = text {
        if s.chars().count() > max_length {
            return Err(EtlError::FieldNormalization(format!(
                "{field_label} excede {max_length} caracteres"
            )));
        }
    }
    Ok(text)
}

pub fn normalize_date(cell: &CellValue) -> Result<NaiveDate, EtlError> {
    match &cell.value {
        RawCellValue::Date(d) => return Ok(*d),
        RawCellValue::DateTime(dt) => return Ok(dt.date()),
        _ => {}
    }

    let text = cell_to_text(cell)?
        .ok_or_else(|| EtlError::FieldNormalization("Fecha obligatoria".to_string()))?;

    for fmt in ["%Y-%m-%d", "%d/%m/%Y"] {
        if let Ok(parsed) = NaiveDate::parse_from_str(&text, fmt) {
            return Ok(parsed);
        }
    }

    Err(EtlError::FieldNormalization(
        "Fecha inválida; usa YYYY-MM-DD o DD/MM/YYYY".to_string(),
    ))
}

pub fn excel_serial_to_date(serial: i64, epoch_1904: bool) -> Result<NaiveDate, EtlError> {
    if epoch_1904 {
        let base = NaiveDate::from_ymd_opt(1904, 1, 1)
            .ok_or_else(|| EtlError::FieldNormalization("Fecha Excel inválida".to_string()))?;
        return base
            .checked_add_signed(Duration::days(serial))
            .ok_or_else(|| EtlError::FieldNormalization("Fecha Excel inválida".to_string()));
    }

    if !(0..=2_958_465).contains(&serial) {
        return Err(EtlError::FieldNormalization(
            "Fecha Excel inválida".to_string(),
        ));
    }

    // Matches openpyxl.utils.datetime.from_excel for 1900 epoch (including Lotus 1-2-3 leap-year bug at serial 60)
    let adjusted = if serial > 60 { serial - 2 } else { serial - 1 };
    let base = NaiveDate::from_ymd_opt(1900, 1, 1)
        .ok_or_else(|| EtlError::FieldNormalization("Fecha Excel inválida".to_string()))?;
    base.checked_add_signed(Duration::days(adjusted))
        .ok_or_else(|| EtlError::FieldNormalization("Fecha Excel inválida".to_string()))
}

pub fn normalize_optional_excel_date(cell: &CellValue) -> Result<Option<NaiveDate>, EtlError> {
    if let RawCellValue::Str(s) = &cell.value {
        if s.chars().all(|c| c.is_whitespace() || c == '/') {
            return Ok(None);
        }
    }
    if matches!(cell.value, RawCellValue::Null) {
        return Ok(None);
    }
    if cell_to_text(cell)?.is_none() {
        return Ok(None);
    }

    if cell.has_workbook_epoch {
        match &cell.value {
            RawCellValue::Int(n) => {
                return Ok(Some(excel_serial_to_date(*n, cell.epoch_1904)?));
            }
            RawCellValue::Decimal(d) => {
                let trunc = d.trunc();
                let serial = trunc.to_string().parse::<i64>().map_err(|_| {
                    EtlError::FieldNormalization("Fecha Excel inválida".to_string())
                })?;
                return Ok(Some(excel_serial_to_date(serial, cell.epoch_1904)?));
            }
            _ => {}
        }
    }

    normalize_date(cell).map(Some)
}

pub fn normalize_money(
    cell: &CellValue,
    allow_zero: bool,
    field_label: &str,
) -> Result<Decimal, EtlError> {
    let text = cell_to_text(cell)?
        .ok_or_else(|| EtlError::FieldNormalization(format!("{field_label} obligatorio")))?;

    let stripped = text
        .trim()
        .strip_prefix("S/")
        .or_else(|| text.trim().strip_prefix("s/"))
        .unwrap_or(text.trim())
        .replace(',', "")
        .trim()
        .to_string();

    let value = Decimal::from_str(&stripped)
        .map_err(|_| EtlError::FieldNormalization(format!("{field_label} inválido")))?;

    let quantized = value.round_dp(2);
    let diff = (value - quantized).abs();
    let tolerance = Decimal::from_str("0.000000001").unwrap_or(Decimal::ZERO);
    if value != quantized && !(cell.is_xlsx_float && diff <= tolerance) {
        return Err(EtlError::FieldNormalization(format!(
            "{field_label} admite como máximo dos decimales"
        )));
    }

    let max_val = Decimal::from_str("9999999999999.99").unwrap_or(Decimal::MAX);
    if quantized.abs() > max_val {
        return Err(EtlError::FieldNormalization(format!(
            "{field_label} excede DECIMAL(15,2)"
        )));
    }
    if quantized.is_zero() && !allow_zero {
        return Err(EtlError::FieldNormalization(format!(
            "{field_label} cero no está permitido por configuración"
        )));
    }
    Ok(quantized)
}

pub fn value_for_error(cell: &CellValue, max_length: usize) -> Option<String> {
    let raw = match &cell.value {
        RawCellValue::Null => return None,
        RawCellValue::Str(s) => s.clone(),
        RawCellValue::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        RawCellValue::Int(i) => i.to_string(),
        RawCellValue::Decimal(d) => d.normalize().to_string(),
        RawCellValue::Date(d) => d.format("%Y-%m-%d").to_string(),
        RawCellValue::DateTime(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
        RawCellValue::Time(t) => t.format("%H:%M:%S").to_string(),
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let truncated: String = trimmed.chars().take(max_length).collect();
    Some(truncated)
}
