use crate::domain::models::BatchRecord;
use crate::errors::EtlError;

pub fn permission_column_for_personas(batch: &BatchRecord) -> Result<&'static str, EtlError> {
    match batch.refresh_mode.as_deref() {
        Some("FULL_REPLACE") => Ok("allows_full_replace"),
        Some("SCOPE_REPLACE") => Ok("allows_scope_replace"),
        _ => Err(EtlError::Publication(
            "Modo de publicación SEARCH no soportado para PERSONAS.".to_string(),
        )),
    }
}
