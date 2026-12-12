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
   - Si `analysis_identity` no coincide con el mapping enviado: `requestReanalysis()` bloquea la fila, exige propietario, estado `LISTO`, vencimiento y generación anterior; confirma `LISTO -> PENDIENTE` con una generación nueva antes de despachar. Un fallo de despacho deja la generación en `ERROR`.
   - Antes de confirmar verifica integridad SHA-256 y ejecuta `LISTO -> CONFIRMANDO` condicionado por propietario, vencimiento, generación y ausencia de batch registrado.
   - El registro copia el archivo al destino del batch; en una misma transacción registra el batch y `CONFIRMANDO -> CONFIRMADO` con `registered_batch_id`. Ante fallo previo al commit, la fuente sigue disponible y el claim vuelve a `LISTO`; nunca vuelve a `LISTO` si el batch está registrado. Tras cinco minutos, un claim abandonado se reconcilia al consultar el preview.
   - Si falla el despacho después del commit, el batch permanece registrado y pendiente. Reenviar la confirmación redirige al mismo batch y reintenta el despacho; no crea otro batch.
5. **Descarga de errores (`GET /cargas/search/preview/{token}/errores`):**
   - Para datasets Rust **nunca recurre a analizadores PHP (`writeErrors`)**: valida propiedad, expiración, estado `LISTO`, generación, identidad y hash del mapping; exige la ruta privada exacta `token.g<gen>.errors.csv`. Abre el archivo antes de transmitirlo vía `fpassthru()`. Si falta, solicita regeneración asíncrona.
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

La extensión `067_add_registered_batch_to_search_import_previews.sql` agrega `registered_batch_id BIGINT UNSIGNED NULL UNIQUE` para enlazar atómicamente la confirmación con su batch.
