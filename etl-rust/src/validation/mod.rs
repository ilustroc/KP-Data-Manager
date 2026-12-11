use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::domain::models::{BatchRecord, ColumnMappingRow};
use crate::errors::EtlError;

pub fn validate_mapping(
    headers: &[String],
    mapping: &[ColumnMappingRow],
    target_fields: &[&str],
) -> Result<HashMap<String, usize>, EtlError> {
    let mut mapped_targets: HashMap<String, usize> = HashMap::with_capacity(target_fields.len());

    for row in mapping {
        if row.source_position == 0 {
            return Err(EtlError::StructuralFile(
                "El mapping SEARCH contiene una posición de columna inválida.".to_string(),
            ));
        }
        let pos = row.source_position - 1;
        if mapped_targets.contains_key(&row.target_column)
            || !target_fields.contains(&row.target_column.as_str())
        {
            return Err(EtlError::StructuralFile(
                "El mapping SEARCH contiene campos canónicos inválidos o duplicados.".to_string(),
            ));
        }
        if pos >= headers.len() || headers[pos] != row.source_column {
            return Err(EtlError::StructuralFile(format!(
                "La columna mapeada '{}' no coincide con la posición {}.",
                row.source_column,
                pos + 1
            )));
        }
        mapped_targets.insert(row.target_column.clone(), pos);
    }

    let missing: Vec<&str> = target_fields
        .iter()
        .copied()
        .filter(|field| !mapped_targets.contains_key(*field))
        .collect();
    if !missing.is_empty() {
        return Err(EtlError::StructuralFile(format!(
            "El mapping SEARCH está incompleto: {}",
            missing.join(", ")
        )));
    }

    Ok(mapped_targets)
}

pub fn validated_source_path(
    batch: &BatchRecord,
    storage_root: &Path,
) -> Result<PathBuf, EtlError> {
    if batch.archivo_extension != "csv" && batch.archivo_extension != "xlsx" {
        return Err(EtlError::StructuralFile(format!(
            "Extensión no soportada: {}.",
            batch.archivo_extension
        )));
    }

    if batch.archivo_ruta.trim().is_empty() {
        return Err(EtlError::FileSecurity(
            "La ruta privada registrada no es segura.".to_string(),
        ));
    }

    let rel = Path::new(&batch.archivo_ruta);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(EtlError::FileSecurity(
            "La ruta privada registrada no es segura.".to_string(),
        ));
    }

    let canonical_root = storage_root.canonicalize().map_err(|_| {
        EtlError::FileSecurity("El directorio privado de almacenamiento no existe.".to_string())
    })?;
    let candidate = canonical_root.join(rel);
    let canonical_file = candidate.canonicalize().map_err(|_| {
        EtlError::FileSecurity(
            "El archivo privado SEARCH no existe o está fuera del storage.".to_string(),
        )
    })?;

    if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
        return Err(EtlError::FileSecurity(
            "El archivo privado SEARCH no existe o está fuera del storage.".to_string(),
        ));
    }

    File::open(&canonical_file).map_err(|_| {
        EtlError::FileSecurity(
            "El archivo privado SEARCH no es legible por el usuario ETL.".to_string(),
        )
    })?;

    Ok(canonical_file)
}

pub fn verify_source_sha256(expected: Option<&str>, path: &Path) -> Result<(), EtlError> {
    let Some(expected_hash) = expected.filter(|h| !h.trim().is_empty()) else {
        return Ok(());
    };
    let file = File::open(path).map_err(|e| {
        EtlError::FileSecurity(format!(
            "No se pudo leer el archivo para verificar SHA-256: {e}"
        ))
    })?;
    let mut reader = BufReader::with_capacity(128 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            EtlError::FileSecurity(format!("Error calculando SHA-256 del archivo: {e}"))
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_hash.trim()) {
        return Err(EtlError::FileSecurity(
            "El SHA-256 del archivo no coincide con el batch registrado.".to_string(),
        ));
    }
    Ok(())
}
