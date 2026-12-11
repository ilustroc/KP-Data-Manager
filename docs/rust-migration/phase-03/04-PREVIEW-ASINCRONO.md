# Preview Asíncrono Integral — Arquitectura Endurecida (Fase 03.6)

## 1. Cero análisis pesados dentro de HTTP

1. **Recepción (`POST /cargas/search/preview`):** Laravel valida tamaño (límite 50 MB), extensión (`csv`/`xlsx`), SHA-256, guarda el archivo en `storage/app/private/search-previews/<user_id>/<token>.<ext>` (`0640` / grupo `kpdm-imports`), registra `status = 'PENDIENTE'`, `analysis_generation = 1`, despacha `GenerateSearchPreview($token, 1)` a la cola `etl` y responde de inmediato.
2. **Procesamiento en cola (`kpdm-etl.service`):**
   - **Muestra inicial (`PERSONAS`, `FAMILIA`):** `kpdm-etl preview --limit 20` (early-stop).
   - **Análisis completo obligatorio (los 8 datasets restantes):** `kpdm-etl analyze-preview --dataset <CODE> --limit 20 --error-limit 100 --errors-out <token>.g<gen>.errors.csv`.
   - Verifica SHA-256 del archivo antes de leer y persiste `analysis_json`, `mapping_json`, `analysis_mapping_hash`, `analysis_identity` y `errors_csv_path` únicamente si `(token, status='PROCESANDO', analysis_generation=gen)` coincide (un job antiguo jamás puede sobrescribir una generación posterior).
3. **Identidad verificable del análisis (`analysis_identity`):**
   - SHA-256 canónico de: `contract_version (v2-rust-search-1)`, `file_sha256`, `dataset_code`, `source_code`, `profile_version`, `refresh_mode`, `mapping` (ordenado), `user_id` y `etl_engine`.
4. **Cambio de mapping en confirmación (`POST /cargas/search/confirmar`):**
   - **Nunca ejecuta Rust de forma síncrona en HTTP.**
   - Si `analysis_identity` no coincide con el mapping enviado: invoca `requestReanalysis()` -> invalida `analysis_json`/`analysis_identity`/`errors_csv_path`, elimina el CSV de errores obsoleto, incrementa `analysis_generation`, despacha `GenerateSearchPreview($token, $newGen)` y redirige al polling.
   - Antes de confirmar verifica integridad SHA-256 del archivo y ejecuta un claim atómico `claimForConfirmation()` (`LISTO -> CONFIRMADO` con `analysis_generation`) que bloquea confirmaciones concurrentes duplicadas.
5. **Descarga de errores (`GET /cargas/search/preview/{token}/errores`):**
   - Para datasets Rust **nunca recurre a analizadores PHP (`writeErrors`)**: valida propiedad, expiración, estado `LISTO` e identidad del análisis, y transmite `errors_csv_path` en O(1) vía `fpassthru()`. Si el reporte no está disponible, encola regeneración asíncrona sin bloquear HTTP.
   - Todas las celdas del CSV de errores están protegidas contra inyección de fórmulas Excel (`=`, `+`, `-`, `@`, `\t`, `\r` prefijadas con `'`).

## 2. Modelo de memoria del análisis Rust (`etl-rust/src/preview/mod.rs`)

- La lectura de filas es streaming; la deduplicación exacta, el conteo de documentos/scope y la detección de conflictos crecen linealmente con las **identidades únicas** (`O(unique_identities)`) utilizando claves compactas inline sin truncamiento:
  - DNIs de 8 dígitos: `[u8; 8]` (8 bytes, sin asignación en heap).
  - Teléfonos celulares: `u32` (4 bytes, sin asignación en heap).
  - Deduplicación por registro y conflictos: SHA-256 completo de 256 bits (`[u8; 32]`, sin truncamiento).
  - Valores de error truncados a 500 caracteres y muestras en JSON acotadas a `error_limit = 100`.

## 3. Extensión aditiva de esquema (`066_extend_search_import_previews_analysis.sql`)

Columnas agregadas a `kp_control.search_import_previews`:
- `analysis_generation BIGINT UNSIGNED NOT NULL DEFAULT 1`
- `mapping_json JSON NULL`
- `analysis_json LONGTEXT NULL`
- `analysis_mapping_hash CHAR(64) NULL`
- `analysis_identity CHAR(64) NULL`
- `errors_csv_path VARCHAR(255) NULL`
