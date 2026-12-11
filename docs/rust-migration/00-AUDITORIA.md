# Fase 00 — Auditoría Integral de KP-Data-Manager

- **Fecha de auditoría:** 2026-12-11
- **Worktree aislado:** `C:\GitHub\KP-Data-Manager-Rust`
- **Rama de trabajo:** `feature/rust-etl-personas-v2`
- **SHA inicial (`origin/master`):** `dd0670ddde8202683e5bffc9c5a18f68c5f65f7e` (`dd0670d`)
- **Proyecto original (`C:\GitHub\KP-Data-Manager`):** sin modificar (en rama `fix/wandoo-loan-instance-identity` con trabajo local previo intacto).

## 1. Diagnóstico de la incidencia en producción (`504 Gateway Time-out`)

### Síntoma observado
Al subir un archivo XLSX de `PERSONAS` (~232,000 filas, 10 columnas, ~21 MB) a `POST /cargas/search/preview`:
- Nginx supera el timeout (~60 s) y devuelve `504 Gateway Time-out`.
- PHP-FPM (`kpdmweb`) alcanza ~94.8% de CPU durante >3 minutos en un VPS de 2 GB RAM / 2 GB swap.

### Causa raíz confirmada en código
En `app/Services/Imports/SearchSpreadsheetPreviewReader.php` (líneas 38–56):
```php
foreach ($sheet->getRowIterator() as $index => $row) {
    ...
    $totalRows++;
    if (count($rows) < $limit) {
        $rows[] = $values;
    }
    $inspectRow?->__invoke($index, $headers, $values);
}
```
1. Aunque `PersonasImportDefinition::requiresFullPreviewAnalysis()` devuelve `false` y solo requiere una muestra de 20 filas no vacías (`config('imports.search.preview_rows', 20)`), `SearchSpreadsheetPreviewReader::read()` **recorre el 100% de las filas del XLSX** en PHP/OpenSpout dentro de la petición HTTP síncrona.
2. En `SearchImportController::confirm()`, si el usuario modifica el mapping o confirma, `SearchImportPreviewService::analyze()` vuelve a invocar `readPreview()` cuando el análisis es nulo o el mapping cambió, repitiendo la lectura síncrona si no se corta temprano.
3. En un VPS compartido de 2 GB RAM, parsear 232,000 filas XLSX en PHP-FPM satura CPU y bloquea el worker web.

### Solución arquitectónica
1. **Preview asíncrono para `PERSONAS`:** `POST /cargas/search/preview` almacena el archivo en storage privado, registra una solicitud de preview en Control (`search_import_previews`), encola un job (`GenerateSearchPreview`) y responde inmediatamente al navegador con redirección a la pantalla de preview con polling.
2. **Lectura streaming temprana en Rust (`kpdm-etl preview`):** el binario Rust abre el CSV/XLSX de forma incremental y se detiene inmediatamente al obtener los encabezados + hasta 20 filas no vacías, sin recorrer el resto del archivo ni depender de una petición HTTP abierta.
3. **Procesamiento completo en Rust (`kpdm-etl process` / `kpdm-etl recover-publish`):** el job en cola (`ProcessImportBatch`) invoca el binario Rust nativo para `PERSONAS`, eliminando la sobrecarga de Python/openpyxl y manteniendo memoria RSS acotada.

## 2. Entorno de herramientas verificado (local)

| Herramienta | Versión verificada | Uso |
|---|---|---|
| Git | 2.50.1.windows.1 | Control de versiones y worktree |
| PHP | 8.5.0 CLI (plataforma Composer fijada en 8.3.35) | Laravel y PHPUnit |
| Rust / Cargo | `rustc 1.100.1` / `cargo 1.100.1` (`rustfmt`, `clippy` instalados) | Motor `kpdm-etl` |
| Python | 3.12.10 (`etl/.venv`) | Pruebas comparativas y regresión ETL Python |
| Docker | 29.8.2 | Contenedores MySQL 8.0.46 aislados |
| MySQL Client | 8.0.42 | Validación SQL |
| GitHub CLI (`gh`) | 2.96.0 | Publicación y Pull Request Draft |
| Node / npm | v22.18.0 / 11.16.0 | Assets Vite / Tailwind |
| `cargo-audit` / `cargo-deny` | No instalados localmente (se documenta y se ejecuta en CI) | Auditoría de crates |

## 3. Infraestructura objetivo de producción

- DigitalOcean VPS — Ubuntu 24.04 LTS (`x86_64`)
- Nginx + PHP-FPM 8.3 (`/run/php/kpdm.sock`, usuario `kpdmweb`)
- MySQL Community Server **8.0.46** (MySQL 5.7 está oficialmente retirado)
- RAM: ~2 GB + Swap: 2 GB, Disco: 48 GB (~24 GB libres)
- Servicio worker ETL: `kpdm-etl.service`, despliegue con usuario `kpdeploy` en `/var/www/kp-data-manager`
- Dominio: `manager.ilustroc.com`

## 4. Hallazgos clave en la auditoría de código

1. **Comunicación Laravel ↔ ETL (`EtlProcessRunner.php`):**
   - Ejecuta el worker como subproceso con `Illuminate\Support\Facades\Process`.
   - Parsea líneas JSON en `stdout` con eventos `search_phase_metric` (lista cerrada de 16 fases válidas) y toma el último diagnóstico JSON (`event`, `stage`, `error_type`, `error_code`, `db_driver`, `connection_phase`, `retryable`).
   - Sanitiza estrictamente cada campo con regex `/^[A-Za-z0-9_.-]{1,120}$/` para evitar fugas de PII o datos crudos en logs.
2. **Consistencia del motor por batch:**
   - Actualmente `config/etl.php` solo configura Python (`python_binary`, `workdir`).
   - En V2 se añade selección explícita por dataset (`config('etl.engines')`) con feature flag para `PERSONAS` (`ETL_RUST_PERSONAS_ENABLED`, default `false` hasta activación controlada) y columna/registro persistente del motor asignado al batch para que reintentos y recuperación `publish-only` usen siempre el mismo motor sin mezclar Rust y Python sobre un mismo batch.
3. **Contratos SQL MySQL 8.0 conservados:**
   - `kp_control.import_batch`, `import_error`, `import_column_mapping`, `import_scope_document`, `import_dataset`, `import_source`, `import_dataset_source`.
   - `kp_bronze.search_raw_row` (append-only, `raw_payload` JSON, `row_hash` CHAR(64) no único).
   - `kp_silver.search_personas` (UNIQUE `(batch_id, documento)`, incluye `padre`, `madre`, `source_raw_id`, `record_hash`).
   - `kp_gold.search_person_index` (PK `documento`, incluye `padre` y `madre` ya desplegados vía `056`/`057`).
4. **Advisory lock de publicación SEARCH:**
   - Nombre exacto: `"kpdm:search:" + sha256(f"{dataset_code}|{source_code}")[:40]`.
   - Para `PERSONAS|BASE_PERSONAS`, debe adquirirse con `GET_LOCK(name, timeout)` y liberarse con `RELEASE_LOCK(name)` sobre la **misma sesión MySQL** dedicada.
5. **Referencias históricas a MySQL 5.7:**
   - `README.md` todavía mencionaba MySQL 5.7.33. Se actualiza la documentación activa a MySQL 8.0.46 conservando los documentos y scripts SQL históricos intactos como antecedente técnico.

## 5. Auditoría de configuración real de producción (paridad Python ↔ Rust)

| Aspecto | Configuración existente (`etl/.env.example` / `.env.example`) | Compatibilidad Rust (`kpdm-etl`) |
|---|---|---|
| Variables DB | `ETL_DB_HOST`, `ETL_DB_PORT`, `ETL_DB_USERNAME`, `ETL_DB_PASSWORD`, `ETL_CONTROL_DATABASE`, `ETL_BRONZE_DATABASE`, `ETL_SILVER_DATABASE`, `ETL_GOLD_DATABASE` | **100% idénticas** |
| Usuario ETL autorizado | `kp_data_manager_etl` (ejemplo oficial en `etl/.env.example`) | **Permitido** — solo se bloquean `root`, `jesus_admin` y `kp_data_manager_app` (igual que `etl/src/config.py`) |
| Directorio privado | `ETL_IMPORT_STORAGE_ROOT=../storage/app/private/imports` | Resuelto relativo a `env_file.parent()` (cuando se pasa `--env-file`) o a `config('etl.workdir')` (`etl/`), idéntico a Python |
| Permisos `kpdmweb` ↔ `kpdeploy` | `IMPORT_SHARED_GROUP=kpdm-imports`, `IMPORT_FILE_MODE=0640`, `IMPORT_DIRECTORY_MODE=2750` | `SearchImportPreviewService::enqueueAsyncRustPreview()` ejecuta `ImportFileAccessService::prepare($storedPath)` antes de encolar `GenerateSearchPreview` para que `kpdeploy` pueda leer el archivo subido por `kpdmweb` |
| Cola y timeouts (`kpdm-etl.service`) | `ETL_QUEUE=etl`, `ETL_PROCESS_TIMEOUT_SECONDS=3600`, `ETL_JOB_TIMEOUT_SECONDS=3660`, `DB_QUEUE_RETRY_AFTER=3720` | `GenerateSearchPreview` usa cola `etl`, `$tries = 1`, `ShouldBeUnique`, timeout `ETL_PREVIEW_TIMEOUT_SECONDS + 30` (150 s << 3720 s) |
| Previews pendientes, expirados y cancelados | TTL `imports.search.preview_ttl_minutes` (30 min) | `getState()` / `get()` validan ownership (`user_id`), expiración (`expires_at`, limpiando archivo temporal) y estados terminales (`CANCELADO`/`CONFIRMADO`); `POST /cancelar` elimina archivo temporal inmediatamente |
