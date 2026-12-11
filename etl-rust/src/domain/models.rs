use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rust_decimal::Decimal;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum RawCellValue {
    Null,
    Bool(bool),
    Str(String),
    Int(i64),
    Decimal(Decimal),
    Date(NaiveDate),
    DateTime(NaiveDateTime),
    Time(NaiveTime),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CellValue {
    pub value: RawCellValue,
    pub number_format: Option<String>,
    pub is_xlsx_float: bool,
    pub has_workbook_epoch: bool,
    pub epoch_1904: bool,
}

impl CellValue {
    pub fn null() -> Self {
        Self {
            value: RawCellValue::Null,
            number_format: None,
            is_xlsx_float: false,
            has_workbook_epoch: false,
            epoch_1904: false,
        }
    }

    pub fn from_str_opt(value: Option<String>) -> Self {
        match value {
            Some(s) => Self {
                value: RawCellValue::Str(s),
                number_format: None,
                is_xlsx_float: false,
                has_workbook_epoch: false,
                epoch_1904: false,
            },
            None => Self::null(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BatchRecord {
    pub batch_id: i64,
    pub tipo: String,
    pub estado: String,
    pub archivo_original: String,
    pub archivo_ruta: String,
    pub archivo_extension: String,
    pub archivo_sha256: Option<String>,
    pub entidad: Option<String>,
    pub perfil_version: Option<String>,
    pub dataset_code: Option<String>,
    pub source_code: Option<String>,
    pub refresh_mode: Option<String>,
    pub mapping_version: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ColumnMappingRow {
    pub source_position: usize,
    pub source_column: String,
    pub target_column: String,
}

#[derive(Debug, Clone)]
pub struct SearchSourceRow {
    pub number: u64,
    pub headers: Vec<String>,
    pub cells: Vec<CellValue>,
    pub mapped_values: HashMap<String, CellValue>,
}

#[derive(Debug, Clone)]
pub struct SearchRawRecord {
    pub batch_id: i64,
    pub dataset_code: String,
    pub source_code: String,
    pub source_row: u64,
    pub source_file: String,
    pub raw_payload: String,
    pub row_hash: String,
    pub ingested_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchPersonRecord {
    pub source_row: u64,
    pub documento: String,
    pub paterno: Option<String>,
    pub materno: Option<String>,
    pub nombres: Option<String>,
    pub nombre_completo: Option<String>,
    pub fecha_nacimiento: Option<NaiveDate>,
    pub direccion_origen: Option<String>,
    pub sexo: Option<String>,
    pub estado_civil: Option<String>,
    pub padre: Option<String>,
    pub madre: Option<String>,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct RowError {
    pub batch_id: i64,
    pub row_number: u64,
    pub field: String,
    pub value: Option<String>,
    pub message: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProcessingStats {
    pub file_rows: u64,
    pub inserted_rows: u64,
    pub duplicate_rows: u64,
    pub error_rows: u64,
    pub scope_count: u64,
}

#[derive(Debug, Clone)]
pub struct ProcessingResult {
    pub batch_id: i64,
    pub status: String,
    pub stats: ProcessingStats,
}
