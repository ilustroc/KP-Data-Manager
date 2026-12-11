use crate::domain::models::BatchRecord;
use crate::errors::EtlError;

pub fn permission_column_for_search(batch: &BatchRecord) -> Result<&'static str, EtlError> {
    match batch.refresh_mode.as_deref() {
        Some("FULL_REPLACE") => Ok("allows_full_replace"),
        Some("SCOPE_REPLACE") => Ok("allows_scope_replace"),
        Some("UPSERT") => {
            if batch.dataset_code.as_deref() == Some("TELEFONOS")
                && batch.source_code.as_deref() == Some("BASE_TELEFONOS")
            {
                Ok("allows_upsert")
            } else {
                Err(EtlError::Publication(
                    "UPSERT está autorizado únicamente para TELEFONOS / BASE_TELEFONOS."
                        .to_string(),
                ))
            }
        }
        _ => Err(EtlError::Publication(
            "Modo de publicación SEARCH no soportado.".to_string(),
        )),
    }
}

pub fn permission_column_for_personas(batch: &BatchRecord) -> Result<&'static str, EtlError> {
    permission_column_for_search(batch)
}
