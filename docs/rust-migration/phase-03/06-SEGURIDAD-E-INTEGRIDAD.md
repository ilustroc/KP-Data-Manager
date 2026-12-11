# Seguridad, Integridad y Controles de Fallo (Fase 03.7)

## 1. Controles de seguridad preservados y extendidos

- **Sin credenciales ni PII en logs:** `kpdm-etl` emite únicamente eventos JSON estructurados con `batch_id`, `dataset_code`, `stage`, `error_type`, `error_code` y contadores; jamás imprime documentos, teléfonos, direcciones, sueldos, correos ni familiares en stdout/stderr.
- **Rechazo fail-closed de cuenta root:** `Settings::from_environment` rechaza usuarios MySQL privilegiados (`root`, `admin`, `mysql.sys`, etc.) y exige cuenta ETL dedicada con privilegios mínimos.
- **Protección contra path traversal y archivos alterados:** validación estricta bajo `IMPORT_STORAGE_ROOT` + verificación obligatoria de `archivo_sha256` antes de procesar.
- **Límites anti-zip-bomb en XLSX:** lector ZIP+XML con límites de tamaño descomprimido y ratio de compresión.
- **Aislamiento de previews privados:** autorización estricta por `user_id`, expiración automática (`expires_at`), cancelación con borrado de archivo fuente y de `errors_csv_path`, y permisos `0640` / grupo `kpdm-imports`.
- **Auditoría de dependencias:** `cargo audit --file Cargo.lock` bloqueante en CI (cero vulnerabilidades activas, sin `continue-on-error`).
- **Verificación criptográfica estricta de artefactos:** `sha256sum --strict -c kpdm-etl.sha256` más prueba negativa de alteración de 1 byte en CI.

## 2. Garantías de integridad transaccional

- **Bronze inmutable:** `kp_bronze.search_raw_row` conserva `raw_payload` canónico y `row_hash` SHA-256 idéntico byte-a-byte a Python.
- **Silver histórico y Gold vigente:** sin `TRUNCATE`, `REPLACE INTO` ni `INSERT IGNORE`.
- **Advisory lock por `(dataset_code, source_code)`:** `GET_LOCK('kpdm:search:' || sha256(dataset|source)[:40], timeout)` adquirido y liberado en la misma sesión MySQL.
- **Validación bidireccional Silver↔Scope y Gold==Silver:** previa al `COMMIT` en todos los datasets (respetando `allows_scope_without_silver` exclusivo de `DIRECCIONES` y predicados collation-safe en `SBS_DETALLE` y `LABORAL_ESSALUD`).
- **Persistencia inmutable del motor (`import_batch.etl_engine`):** `EtlEngineResolver::forBatch()` es fail-closed; desactivar una feature flag solo afecta nuevas cargas y jamás cambia el motor de batches ya registrados ni realiza fallback silencioso a Python.
