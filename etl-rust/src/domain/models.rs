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
pub struct SearchPhoneRecord {
    pub source_row: u64,
    pub documento: String,
    pub telefono: String,
    pub operador: String,
    pub operador_raw: String,
    pub fecha_data: NaiveDate,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchEmailRecord {
    pub source_row: u64,
    pub documento: String,
    pub correo: String,
    pub correo_original: String,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchAddressRecord {
    pub source_row: u64,
    pub documento: String,
    pub direccion: Option<String>,
    pub departamento: Option<String>,
    pub provincia: Option<String>,
    pub distrito: Option<String>,
    pub data_procedencia: Option<String>,
    pub procedencia_anio: Option<u16>,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchFamilyRecord {
    pub source_row: u64,
    pub documento: String,
    pub documento_familiar: Option<String>,
    pub paterno_familiar: Option<String>,
    pub materno_familiar: Option<String>,
    pub nombres_familiar: Option<String>,
    pub nacimiento_familiar: Option<String>,
    pub tipo_familiar: Option<String>,
    pub source_code: String,
    pub batch_id: i64,
    pub source_row_number: u32,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchVehicleRecord {
    pub source_row: u64,
    pub documento: String,
    pub nombre_completo_fuente: Option<String>,
    pub clase: Option<String>,
    pub anio_compra: Option<u16>,
    pub anio_fabricacion: Option<u16>,
    pub marca: Option<String>,
    pub placa: Option<String>,
    pub placa_original: Option<String>,
    pub numero_transferencias: Option<u32>,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchPropertyRecord {
    pub source_row: u64,
    pub documento: String,
    pub partida_registral: String,
    pub zona_registral: Option<String>,
    pub oficina: Option<String>,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchSbsSummaryRecord {
    pub source_row: u64,
    pub documento: String,
    pub cod_sbs: String,
    pub fecha_reporte_sbs: String,
    pub cantidad_empresas: u32,
    pub calificacion_normal: Option<Decimal>,
    pub calificacion_cpp: Option<Decimal>,
    pub calificacion_deficiente: Option<Decimal>,
    pub calificacion_dudoso: Option<Decimal>,
    pub calificacion_perdida: Option<Decimal>,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchSbsDetailRecord {
    pub source_row: u64,
    pub fecha_reporte_sbs: String,
    pub documento: String,
    pub cod_sbs: String,
    pub entidad: Option<String>,
    pub tipo_credito: Option<String>,
    pub condicion: Option<String>,
    pub monto: Option<Decimal>,
    pub dias_atraso: Option<u32>,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub struct SearchEssaludRecord {
    pub source_row: u64,
    pub documento: String,
    pub periodo: String,
    pub ruc: String,
    pub nombre_empresa: Option<String>,
    pub sueldo: Option<Decimal>,
    pub situacion: Option<String>,
    pub source_code: String,
    pub batch_id: i64,
    pub record_hash: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone)]
pub enum SearchSilverRecord {
    Persona(SearchPersonRecord),
    Telefono(SearchPhoneRecord),
    Correo(SearchEmailRecord),
    Direccion(SearchAddressRecord),
    Familia(SearchFamilyRecord),
    Vehiculo(SearchVehicleRecord),
    Propiedad(SearchPropertyRecord),
    SbsResumen(SearchSbsSummaryRecord),
    SbsDetalle(SearchSbsDetailRecord),
    LaboralEssalud(SearchEssaludRecord),
}

impl SearchSilverRecord {
    pub fn source_row(&self) -> u64 {
        match self {
            Self::Persona(r) => r.source_row,
            Self::Telefono(r) => r.source_row,
            Self::Correo(r) => r.source_row,
            Self::Direccion(r) => r.source_row,
            Self::Familia(r) => r.source_row,
            Self::Vehiculo(r) => r.source_row,
            Self::Propiedad(r) => r.source_row,
            Self::SbsResumen(r) => r.source_row,
            Self::SbsDetalle(r) => r.source_row,
            Self::LaboralEssalud(r) => r.source_row,
        }
    }

    pub fn documento(&self) -> &str {
        match self {
            Self::Persona(r) => &r.documento,
            Self::Telefono(r) => &r.documento,
            Self::Correo(r) => &r.documento,
            Self::Direccion(r) => &r.documento,
            Self::Familia(r) => &r.documento,
            Self::Vehiculo(r) => &r.documento,
            Self::Propiedad(r) => &r.documento,
            Self::SbsResumen(r) => &r.documento,
            Self::SbsDetalle(r) => &r.documento,
            Self::LaboralEssalud(r) => &r.documento,
        }
    }

    pub fn record_hash(&self) -> &str {
        match self {
            Self::Persona(r) => &r.record_hash,
            Self::Telefono(r) => &r.record_hash,
            Self::Correo(r) => &r.record_hash,
            Self::Direccion(r) => &r.record_hash,
            Self::Familia(r) => &r.record_hash,
            Self::Vehiculo(r) => &r.record_hash,
            Self::Propiedad(r) => &r.record_hash,
            Self::SbsResumen(r) => &r.record_hash,
            Self::SbsDetalle(r) => &r.record_hash,
            Self::LaboralEssalud(r) => &r.record_hash,
        }
    }

    pub fn created_at(&self) -> NaiveDateTime {
        match self {
            Self::Persona(r) => r.created_at,
            Self::Telefono(r) => r.created_at,
            Self::Correo(r) => r.created_at,
            Self::Direccion(r) => r.created_at,
            Self::Familia(r) => r.created_at,
            Self::Vehiculo(r) => r.created_at,
            Self::Propiedad(r) => r.created_at,
            Self::SbsResumen(r) => r.created_at,
            Self::SbsDetalle(r) => r.created_at,
            Self::LaboralEssalud(r) => r.created_at,
        }
    }

    pub fn deduplication_key(&self) -> Vec<String> {
        match self {
            Self::Persona(r) => vec![r.documento.clone()],
            Self::Telefono(r) => vec![r.documento.clone(), r.telefono.clone()],
            Self::Familia(r) => vec![r.source_row_number.to_string()],
            _ => vec![self.record_hash().to_string()],
        }
    }

    pub fn conflict_key_and_signature(&self) -> Option<(Vec<String>, String)> {
        match self {
            Self::Vehiculo(r) => {
                let placa = r.placa.as_ref()?;
                let sig = format!(
                    "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                    r.nombre_completo_fuente,
                    r.clase,
                    r.anio_compra,
                    r.anio_fabricacion,
                    r.marca,
                    r.numero_transferencias
                );
                Some((vec![r.documento.clone(), placa.clone()], sig))
            }
            Self::Propiedad(r) => {
                let sig = format!("{:?}|{:?}", r.zona_registral, r.oficina);
                Some((vec![r.documento.clone(), r.partida_registral.clone()], sig))
            }
            Self::SbsResumen(r) => {
                let sig = format!(
                    "{}|{:?}|{:?}|{:?}|{:?}|{:?}",
                    r.cantidad_empresas,
                    r.calificacion_normal,
                    r.calificacion_cpp,
                    r.calificacion_deficiente,
                    r.calificacion_dudoso,
                    r.calificacion_perdida
                );
                Some((
                    vec![
                        r.documento.clone(),
                        r.fecha_reporte_sbs.clone(),
                        r.cod_sbs.clone(),
                    ],
                    sig,
                ))
            }
            _ => None,
        }
    }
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
