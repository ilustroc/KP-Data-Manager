pub mod correos;
pub mod direcciones;
pub mod familia;
pub mod laboral_essalud;
pub mod propiedades;
pub mod sbs_detalle;
pub mod sbs_resumen;
pub mod telefonos;
pub mod vehiculos;

use std::collections::HashMap;

use chrono::NaiveDateTime;

use crate::domain::hashing::{canonical_raw_payload, row_hash};
use crate::domain::models::{
    BatchRecord, CellValue, ColumnMappingRow, RowError, SearchRawRecord, SearchSilverRecord,
};
use crate::domain::normalizers::normalize_header;
use crate::errors::EtlError;
use crate::pipelines::personas::{PersonasV1Normalizer, PERSON_FIELDS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchDataset {
    Personas,
    Telefonos,
    Correos,
    Direcciones,
    Familia,
    Vehiculos,
    Propiedades,
    SbsResumen,
    SbsDetalle,
    LaboralEssalud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupPolicy {
    None,
    ErrorOnDocument,
    ErrorOnDocumentPhone,
    SilentSkipRecordHash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    None,
    VehiclePlate,
    Property,
    SbsSummary,
}

impl SearchDataset {
    pub const ALL: &'static [SearchDataset] = &[
        Self::Personas,
        Self::Telefonos,
        Self::Correos,
        Self::Direcciones,
        Self::Familia,
        Self::Vehiculos,
        Self::Propiedades,
        Self::SbsResumen,
        Self::SbsDetalle,
        Self::LaboralEssalud,
    ];

    pub fn from_code(code: &str) -> Result<Self, EtlError> {
        match code.trim().to_ascii_uppercase().as_str() {
            "PERSONAS" => Ok(Self::Personas),
            "TELEFONOS" => Ok(Self::Telefonos),
            "CORREOS" => Ok(Self::Correos),
            "DIRECCIONES" => Ok(Self::Direcciones),
            "FAMILIA" => Ok(Self::Familia),
            "VEHICULOS" => Ok(Self::Vehiculos),
            "PROPIEDADES" => Ok(Self::Propiedades),
            "SBS_RESUMEN" => Ok(Self::SbsResumen),
            "SBS_DETALLE" => Ok(Self::SbsDetalle),
            "LABORAL_ESSALUD" => Ok(Self::LaboralEssalud),
            _ => Err(EtlError::StructuralFile(format!(
                "Dataset SEARCH no soportado: {code}"
            ))),
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Personas => "PERSONAS",
            Self::Telefonos => "TELEFONOS",
            Self::Correos => "CORREOS",
            Self::Direcciones => "DIRECCIONES",
            Self::Familia => "FAMILIA",
            Self::Vehiculos => "VEHICULOS",
            Self::Propiedades => "PROPIEDADES",
            Self::SbsResumen => "SBS_RESUMEN",
            Self::SbsDetalle => "SBS_DETALLE",
            Self::LaboralEssalud => "LABORAL_ESSALUD",
        }
    }

    pub fn default_source_code(self) -> &'static str {
        match self {
            Self::Personas => "BASE_PERSONAS",
            Self::Telefonos => "BASE_TELEFONOS",
            Self::Correos => "BASE_CORREOS",
            Self::Direcciones => "BASE_DIRECCIONES",
            Self::Familia => "BASE_FAMILIA",
            Self::Vehiculos => "BASE_VEHICULOS",
            Self::Propiedades => "BASE_SUNARP",
            Self::SbsResumen => "BASE_SBS",
            Self::SbsDetalle => "BASE_SBS_DETALLE",
            Self::LaboralEssalud => "BASE_ESSALUD",
        }
    }

    pub fn target_fields(self) -> &'static [&'static str] {
        match self {
            Self::Personas => PERSON_FIELDS,
            Self::Telefonos => telefonos::PHONE_FIELDS,
            Self::Correos => correos::EMAIL_FIELDS,
            Self::Direcciones => direcciones::ADDRESS_FIELDS,
            Self::Familia => familia::FAMILY_FIELDS,
            Self::Vehiculos => vehiculos::VEHICLE_FIELDS,
            Self::Propiedades => propiedades::PROPERTY_FIELDS,
            Self::SbsResumen => sbs_resumen::SBS_SUMMARY_FIELDS,
            Self::SbsDetalle => sbs_detalle::SBS_DETAIL_FIELDS,
            Self::LaboralEssalud => laboral_essalud::ESSALUD_FIELDS,
        }
    }

    pub fn expected_headers(self) -> &'static [&'static str] {
        match self {
            Self::Personas => &[
                "DOCUMENTO",
                "PATERNO",
                "MATERNO",
                "NOMBRES",
                "NACIMIENTO",
                "DIRECCION",
                "SEXO",
                "ESTADO CIVIL",
                "PADRE",
                "MADRE",
            ],
            Self::Telefonos => &["DOCUMENTO", "TELEFONO", "OPERADOR", "FECHA DATA"],
            Self::Correos => &["DOCUMENTO", "CORREO_ORIGINAL"],
            Self::Direcciones => &[
                "DOCUMENTO",
                "DIRECCION",
                "DEPARTAMENTO",
                "PROVINCIA",
                "DISTRITO",
                "DATA PROCEDENCIA",
            ],
            Self::Familia => &[
                "DOCUMENTO",
                "DOCUMENTO FAM.",
                "PATERNO FAM.",
                "MATERNO FAM.",
                "NOMBRES FAM.",
                "NACIMIENTO FAM.",
                "TIPO FAM.",
            ],
            Self::Vehiculos => &[
                "DOCUMENTO",
                "NOMBRE COMPLETO",
                "CLASE",
                "COMPRA",
                "FABRICACION",
                "MARCA",
                "PLACA",
                "# TRANSFERENCIA",
            ],
            Self::Propiedades => &[
                "DOCUMENTO",
                "PARTIDA_REGISTRAL",
                "ZONA_REGISTRAL",
                "OFICINA",
            ],
            Self::SbsResumen => &[
                "COD_SBS",
                "FECHA_REPORTE_SBS",
                "DOCUMENTO",
                "CANTIDAD_EMPRESAS",
                "CALIFICACION_NORMAL",
                "CALIFICACION_CPP",
                "CALIFICACION_DEFICIENTE",
                "CALIFICACION_DUDOSO",
                "CALIFICACION_PERDIDAD",
            ],
            Self::SbsDetalle => &[
                "FECHA_REPORTE_SBS",
                "DOCUMENTO",
                "COD_SBS",
                "ENTIDAD",
                "TIPO_CREDITO",
                "CONDICION",
                "MONTO",
                "DIAS_ATRASO",
            ],
            Self::LaboralEssalud => &[
                "DOCUMENTO",
                "FECHA",
                "RUC",
                "NOMBRE EMPRESA",
                "SUELDO",
                "SITUACION",
            ],
        }
    }

    pub fn silver_table(self) -> &'static str {
        match self {
            Self::Personas => "search_personas",
            Self::Telefonos => "search_telefonos",
            Self::Correos => "search_correos",
            Self::Direcciones => "search_direcciones",
            Self::Familia => "search_familiares",
            Self::Vehiculos => "search_vehiculos",
            Self::Propiedades => "search_propiedades",
            Self::SbsResumen => "search_sbs_resumen",
            Self::SbsDetalle => "search_sbs_detalle",
            Self::LaboralEssalud => "search_laboral_essalud",
        }
    }

    pub fn silver_id_column(self) -> &'static str {
        match self {
            Self::Personas => "person_id",
            Self::Telefonos => "phone_id",
            Self::Correos => "email_id",
            Self::Direcciones => "address_id",
            Self::Familia => "family_id",
            Self::Vehiculos => "vehicle_id",
            Self::Propiedades => "property_id",
            Self::SbsResumen => "summary_id",
            Self::SbsDetalle => "detail_id",
            Self::LaboralEssalud => "employment_id",
        }
    }

    pub fn gold_table(self) -> &'static str {
        match self {
            Self::Personas => "search_person_index",
            Self::Telefonos => "search_telefonos",
            Self::Correos => "search_correos",
            Self::Direcciones => "search_direcciones",
            Self::Familia => "search_familiares",
            Self::Vehiculos => "search_vehiculos",
            Self::Propiedades => "search_propiedades",
            Self::SbsResumen => "search_sbs_resumen",
            Self::SbsDetalle => "search_sbs_detalle",
            Self::LaboralEssalud => "search_laboral_essalud",
        }
    }

    pub fn dedup_policy(self) -> DedupPolicy {
        match self {
            Self::Familia => DedupPolicy::None,
            Self::Personas => DedupPolicy::ErrorOnDocument,
            Self::Telefonos => DedupPolicy::ErrorOnDocumentPhone,
            Self::Correos
            | Self::Direcciones
            | Self::Vehiculos
            | Self::Propiedades
            | Self::SbsResumen
            | Self::SbsDetalle
            | Self::LaboralEssalud => DedupPolicy::SilentSkipRecordHash,
        }
    }

    pub fn conflict_policy(self) -> ConflictPolicy {
        match self {
            Self::Vehiculos => ConflictPolicy::VehiclePlate,
            Self::Propiedades => ConflictPolicy::Property,
            Self::SbsResumen => ConflictPolicy::SbsSummary,
            _ => ConflictPolicy::None,
        }
    }

    pub fn allows_scope_without_silver(self) -> bool {
        matches!(self, Self::Direcciones)
    }

    pub fn uses_ascii_scope_predicates(self) -> bool {
        matches!(self, Self::SbsDetalle | Self::LaboralEssalud)
    }

    pub fn requires_full_preview_analysis(self) -> bool {
        !matches!(self, Self::Personas | Self::Familia)
    }

    pub fn supports_refresh_mode(
        self,
        refresh_mode: Option<&str>,
        source_code: Option<&str>,
    ) -> bool {
        match refresh_mode {
            Some("FULL_REPLACE") | Some("SCOPE_REPLACE") => true,
            Some("UPSERT") => {
                matches!(self, Self::Telefonos) && source_code == Some("BASE_TELEFONOS")
            }
            _ => false,
        }
    }

    pub fn suggest_mapping(self, headers: &[String]) -> Vec<ColumnMappingRow> {
        if matches!(self, Self::Personas) {
            return crate::pipelines::personas::suggest_personas_mapping(headers)
                .unwrap_or_default();
        }
        let normalized_map: HashMap<String, (usize, &String)> = headers
            .iter()
            .enumerate()
            .map(|(idx, h)| (normalize_header(h), (idx, h)))
            .collect();

        let targets = self.target_fields();
        let expected = self.expected_headers();
        let mut rows = Vec::with_capacity(targets.len());
        for (target, exp_hdr) in targets.iter().zip(expected.iter()) {
            if let Some((idx, orig)) = normalized_map.get(&normalize_header(exp_hdr)) {
                rows.push(ColumnMappingRow {
                    source_position: idx + 1,
                    source_column: (*orig).clone(),
                    target_column: (*target).to_string(),
                });
            }
        }
        rows
    }
}

pub struct NormalizedRowOutcome {
    pub raw: SearchRawRecord,
    pub record: Option<SearchSilverRecord>,
    pub errors: Vec<RowError>,
    pub warnings: Vec<RowError>,
}

pub fn build_raw_record(
    row_number: u64,
    headers: &[String],
    cells: &[CellValue],
    batch: &BatchRecord,
    dataset_code: &str,
    source_code: &str,
    ingested_at: NaiveDateTime,
) -> SearchRawRecord {
    let raw_payload = canonical_raw_payload(headers, cells);
    let r_hash = row_hash(&raw_payload);
    SearchRawRecord {
        batch_id: batch.batch_id,
        dataset_code: dataset_code.to_string(),
        source_code: source_code.to_string(),
        source_row: row_number,
        source_file: batch.archivo_original.clone(),
        raw_payload,
        row_hash: r_hash,
        ingested_at,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn normalize_search_row(
    dataset: SearchDataset,
    row_number: u64,
    headers: &[String],
    cells: &[CellValue],
    target_positions: &HashMap<String, usize>,
    batch: &BatchRecord,
    ingested_at: NaiveDateTime,
    error_value_max_length: usize,
) -> Result<NormalizedRowOutcome, EtlError> {
    match dataset {
        SearchDataset::Personas => {
            let norm = PersonasV1Normalizer::new(error_value_max_length);
            let (raw, person, errors) = norm.normalize(
                row_number,
                headers,
                cells,
                target_positions,
                batch,
                ingested_at,
            )?;
            Ok(NormalizedRowOutcome {
                raw,
                record: person.map(SearchSilverRecord::Persona),
                errors,
                warnings: Vec::new(),
            })
        }
        SearchDataset::Telefonos => telefonos::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::Correos => correos::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::Direcciones => direcciones::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::Familia => familia::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::Vehiculos => vehiculos::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::Propiedades => propiedades::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::SbsResumen => sbs_resumen::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::SbsDetalle => sbs_detalle::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
        SearchDataset::LaboralEssalud => laboral_essalud::normalize(
            row_number,
            headers,
            cells,
            target_positions,
            batch,
            ingested_at,
            error_value_max_length,
        ),
    }
}
