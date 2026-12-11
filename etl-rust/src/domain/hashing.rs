use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::domain::models::{CellValue, RawCellValue};

#[derive(Serialize)]
struct CanonicalCell<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    value: serde_json::Value,
    #[serde(skip)]
    _marker: std::marker::PhantomData<&'a ()>,
}

#[derive(Serialize)]
struct CanonicalRawField<'a> {
    position: usize,
    name: &'a str,
    cell: CanonicalCell<'a>,
}

#[derive(Serialize)]
struct CanonicalRawEnvelope<'a> {
    version: u8,
    fields: Vec<CanonicalRawField<'a>>,
}

#[derive(Serialize)]
struct CanonicalNormalizedValue {
    #[serde(rename = "type")]
    kind: &'static str,
    value: serde_json::Value,
}

#[derive(Serialize)]
struct CanonicalRecordField<'a> {
    position: usize,
    name: &'a str,
    value: CanonicalNormalizedValue,
}

#[derive(Serialize)]
struct CanonicalRecordEnvelope<'a> {
    version: u8,
    fields: Vec<CanonicalRecordField<'a>>,
}

#[derive(Debug, Clone)]
pub enum NormalizedFieldValue<'a> {
    Null,
    Date(NaiveDate),
    Str(&'a str),
    OwnedStr(String),
    U16(u16),
    U32(u32),
    Decimal(Decimal),
}

impl<'a> NormalizedFieldValue<'a> {
    pub fn opt_str(opt: Option<&'a str>) -> Self {
        match opt {
            Some(s) => Self::Str(s),
            None => Self::Null,
        }
    }

    pub fn opt_u16(opt: Option<u16>) -> Self {
        match opt {
            Some(v) => Self::U16(v),
            None => Self::Null,
        }
    }

    pub fn opt_u32(opt: Option<u32>) -> Self {
        match opt {
            Some(v) => Self::U32(v),
            None => Self::Null,
        }
    }

    pub fn opt_decimal(opt: Option<Decimal>) -> Self {
        match opt {
            Some(v) => Self::Decimal(v),
            None => Self::Null,
        }
    }
}

fn to_canonical_cell<'a>(cell: &CellValue) -> CanonicalCell<'a> {
    let (kind, value) = match &cell.value {
        RawCellValue::Null => ("null", serde_json::Value::Null),
        RawCellValue::Bool(b) => ("boolean", serde_json::Value::Bool(*b)),
        RawCellValue::Str(s) => ("string", serde_json::Value::String(s.clone())),
        RawCellValue::Int(i) => ("integer", serde_json::Value::String(i.to_string())),
        RawCellValue::Decimal(d) => ("decimal", serde_json::Value::String(d.to_string())),
        RawCellValue::Date(d) => (
            "date",
            serde_json::Value::String(d.format("%Y-%m-%d").to_string()),
        ),
        RawCellValue::DateTime(dt) => (
            "datetime",
            serde_json::Value::String(dt.format("%Y-%m-%d %H:%M:%S").to_string()),
        ),
        RawCellValue::Time(t) => (
            "time",
            serde_json::Value::String(t.format("%H:%M:%S").to_string()),
        ),
    };
    CanonicalCell {
        kind,
        value,
        _marker: std::marker::PhantomData,
    }
}

pub fn canonical_raw_payload(headers: &[String], cells: &[CellValue]) -> String {
    let null_cell = CellValue::null();
    let fields = headers
        .iter()
        .enumerate()
        .map(|(idx, header)| {
            let cell = cells.get(idx).unwrap_or(&null_cell);
            CanonicalRawField {
                position: idx + 1,
                name: header.as_str(),
                cell: to_canonical_cell(cell),
            }
        })
        .collect();

    let envelope = CanonicalRawEnvelope { version: 1, fields };
    serde_json::to_string(&envelope).unwrap_or_else(|_| "{\"version\":1,\"fields\":[]}".to_string())
}

pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex::encode(hasher.finalize())
}

pub fn row_hash(raw_payload: &str) -> String {
    sha256_hex(raw_payload.as_bytes())
}

pub fn record_hash(fields: &[(&str, NormalizedFieldValue<'_>)]) -> String {
    let canonical_fields = fields
        .iter()
        .enumerate()
        .map(|(idx, (name, val))| {
            let normalized = match val {
                NormalizedFieldValue::Null => CanonicalNormalizedValue {
                    kind: "null",
                    value: serde_json::Value::Null,
                },
                NormalizedFieldValue::Date(d) => CanonicalNormalizedValue {
                    kind: "date",
                    value: serde_json::Value::String(d.format("%Y-%m-%d").to_string()),
                },
                NormalizedFieldValue::Str(s) => CanonicalNormalizedValue {
                    kind: "string",
                    value: serde_json::Value::String((*s).to_string()),
                },
                NormalizedFieldValue::OwnedStr(s) => CanonicalNormalizedValue {
                    kind: "string",
                    value: serde_json::Value::String(s.clone()),
                },
                NormalizedFieldValue::U16(v) => CanonicalNormalizedValue {
                    kind: "string",
                    value: serde_json::Value::String(v.to_string()),
                },
                NormalizedFieldValue::U32(v) => CanonicalNormalizedValue {
                    kind: "string",
                    value: serde_json::Value::String(v.to_string()),
                },
                NormalizedFieldValue::Decimal(d) => CanonicalNormalizedValue {
                    kind: "string",
                    value: serde_json::Value::String(d.to_string()),
                },
            };
            CanonicalRecordField {
                position: idx + 1,
                name,
                value: normalized,
            }
        })
        .collect();

    let envelope = CanonicalRecordEnvelope {
        version: 1,
        fields: canonical_fields,
    };
    let payload = serde_json::to_string(&envelope)
        .unwrap_or_else(|_| "{\"version\":1,\"fields\":[]}".to_string());
    sha256_hex(payload.as_bytes())
}

pub fn search_publication_lock_name(dataset_code: &str, source_code: &str) -> String {
    let identity = format!("{dataset_code}|{source_code}");
    let digest = sha256_hex(identity.as_bytes());
    format!("kpdm:search:{}", &digest[..40])
}
