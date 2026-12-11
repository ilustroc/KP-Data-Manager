# Preview Asíncrono Integral (Fase 03.6)

## 1. Flujo extremo a extremo sin bloqueo HTTP

1. **Recepción (`POST /cargas/search/preview`):** Laravel valida tamaño (límite 50 MB), extensión (`csv`/`xlsx`), SHA-256, guarda el archivo en `storage/app/private/search-previews/<user_id>/<token>.<ext>` con permisos `kpdm-imports` (`0640`), registra la fila `PENDIENTE` en `kp_control.search_import_previews`, despacha `GenerateSearchPreview` a la cola `etl` y responde de inmediato con redirección a la vista de polling.
2. **Procesamiento en cola (`kpdm-etl.service`):**
   - **Muestra inicial (`PERSONAS`, `FAMILIA`):** ejecuta `kpdm-etl preview --limit 20` (early-stop en milisegundos).
   - **Análisis completo obligatorio (`TELEFONOS`, `CORREOS`, `DIRECCIONES`, `VEHICULOS`, `PROPIEDADES`, `SBS_RESUMEN`, `SBS_DETALLE`, `LABORAL_ESSALUD`):** ejecuta `kpdm-etl analyze-preview --dataset <CODE> --limit 20 --error-limit 100 --errors-out <private_csv>`, persistiendo:
     - `headers_json`, `rows_json`, `suggested_mapping_json`
     - `analysis_json` (contadores, métricas por dataset, hasta 100 errores y advertencias enmascarados)
     - `analysis_mapping_hash` (SHA-256 del mapping analizado)
     - `errors_csv_path` (CSV privado completo con UTF-8 BOM cuando `totalErrors > 0`)
3. **Descarga de errores (`GET /cargas/search/preview/{token}/errores`):** Si existe `errors_csv_path`, `SearchImportController::downloadErrors` transmite el archivo privado directamente vía `fpassthru()` en memoria O(1) sin re-escanear la planilla en HTTP.
4. **Modificación de mapping:** Si el usuario altera el mapping antes de confirmar, `SearchImportPreviewService::analyze` invalida el análisis previo y re-ejecuta `kpdm-etl analyze-preview` en Rust con el nuevo mapping (nunca hace fallback a PHP para previews Rust).
5. **Cancelación, expiración y confirmación:** `cancelAsync`, `cleanupAsyncRecord` y `forget` eliminan tanto el archivo fuente temporal (si se cancela/expira) como `errors_csv_path`.

## 2. Extensión aditiva de esquema (`kp_control.search_import_previews`)

- Migración Laravel: `database/migrations/2026_12_11_000003_add_analysis_columns_to_search_import_previews_table.php`
- SQL equivalente autorizado para DBA/root: `database/sql/066_extend_search_import_previews_analysis.sql`
- Columnas agregadas (todas `NULL` por defecto, 100% compatibles con filas v0.1.0):
  - `analysis_json LONGTEXT NULL`
  - `analysis_mapping_hash CHAR(64) NULL`
  - `errors_csv_path VARCHAR(255) NULL`
