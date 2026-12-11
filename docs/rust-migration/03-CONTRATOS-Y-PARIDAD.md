# Contratos y Paridad Python ↔ Rust (Dataset PERSONAS v1)

## 1. Contrato de entrada CSV y XLSX

### Columnas canónicas obligatorias (`PersonasImportDefinition.php`, perfil v1)
1. `documento` (`DOCUMENTO`, alias `DNI`) — obligatorio, regex `^[0-9]{8}$` (8 dígitos ASCII exactos, preservando ceros iniciales).
2. `paterno` (`PATERNO`, alias `APELLIDO PATERNO`) — opcional, texto max 150 chars.
3. `materno` (`MATERNO`, alias `APELLIDO MATERNO`) — opcional, texto max 150 chars.
4. `nombres` (`NOMBRES`, alias `NOMBRE`) — opcional, texto max 255 chars.
5. `fecha_nacimiento` (`NACIMIENTO`, alias `FECHA NACIMIENTO`, `FECHA DE NACIMIENTO`) — opcional, fecha (`YYYY-MM-DD`, `DD/MM/YYYY` o serial Excel 1900/1904; espacios o `/` solos equivalen a `NULL`).
6. `direccion_origen` (`DIRECCION`, alias `DIRECCIÓN`) — opcional, texto max 65,535 chars.
7. `sexo` (`SEXO`) — opcional, código fuente preservado como texto, max 50 chars.
8. `estado_civil` (`ESTADO CIVIL`) — opcional, texto max 100 chars.
9. `padre` (`PADRE`) — opcional, texto max 500 chars.
10. `madre` (`MADRE`) — opcional, texto max 500 chars.

### Reglas estructurales
- **CSV:** UTF-8 estricto (con o sin BOM), delimitador `,` o `;` auto-detectado, comillas RFC 4180, saltos de línea dentro de campos, filas vacías omitidas.
- **XLSX:** primera hoja, encabezados en fila 1 (trim + reemplazo de `\u00a0` por espacio, sin columnas vacías intermedias ni duplicadas), filas vacías omitidas, `number_format` con máscara `^0+$` aplica `zfill` cuando la celda es numérica entera no negativa.
- **Nombre completo derivado:** `" ".join(part for part in (nombres, paterno, materno) if part is not None) or None`.
- **Semántica de NULL en actualización:** En `FULL_REPLACE` y `SCOPE_REPLACE`, un campo vacío (`NULL`) en la nueva carga reemplaza el valor anterior en `kp_gold.search_person_index`. Esta semántica se conserva intacta respecto a Python y se muestra una advertencia clara en la UI del preview.

## 2. Paridad de Huellas SHA-256

### `raw_payload` y `row_hash` (`kp_bronze.search_raw_row`)
JSON compacto sin espacios (`separators=(",", ":")`, Unicode sin escapar):
```json
{"version":1,"fields":[{"position":1,"name":"DOCUMENTO","cell":{"type":"string","value":"00001234"}},...]}
```
Tipos de `cell`:
- `null` → `{"type":"null","value":null}`
- `boolean` → `{"type":"boolean","value":true}`
- `string` → `{"type":"string","value":"..."}`
- `integer` → `{"type":"integer","value":"123"}`
- `decimal` → `{"type":"decimal","value":"123.45"}` (sin notación científica)
- `date` → `{"type":"date","value":"YYYY-MM-DD"}`
- `datetime` → `{"type":"datetime","value":"YYYY-MM-DD HH:MM:SS"}`
- `time` → `{"type":"time","value":"HH:MM:SS"}`

`row_hash = sha256(raw_payload.as_bytes()).hex_lowercase()`.

### `record_hash` (`kp_silver.search_personas`)
Orden exacto de los 11 campos normalizados:
`documento`, `paterno`, `materno`, `nombres`, `nombre_completo`, `fecha_nacimiento`, `direccion_origen`, `sexo`, `estado_civil`, `padre`, `madre`.
```json
{"version":1,"fields":[{"position":1,"name":"documento","value":{"type":"string","value":"00001234"}},...]}
```
Tipos de `value`: `null`, `date` (`YYYY-MM-DD`), `string`.
`record_hash = sha256(payload.as_bytes()).hex_lowercase()`.

## 3. Reglas de duplicados, estados e integridad

- **Duplicados intra-batch e inter-chunk:** Si un `documento` se repite dentro del mismo batch `PERSONAS` (en el mismo chunk o ya insertado en `kp_silver.search_personas` para ese `batch_id`), se registra un `import_error` (`campo='documento'`, `error='Documento duplicado dentro del mismo batch PERSONAS'`) y **no** se inserta en Silver.
- **Bloqueo de publicación ante errores:** Si `error_rows > 0`, el batch finaliza en `COMPLETADO_CON_ERRORES` con `rows_published = 0` y **no publica Gold**.
- **Estados de `import_batch`:** `PENDIENTE` → `PROCESANDO` (claim atómico) → `COMPLETADO` | `COMPLETADO_CON_ERRORES` | `ERROR`.
- **Advisory Lock:** `kpdm:search:` + primeros 40 caracteres hex de `SHA-256("PERSONAS|BASE_PERSONAS")` adquirido con `GET_LOCK(lock_name, timeout)` y liberado con `RELEASE_LOCK(lock_name)` en la misma sesión MySQL.
- **Publicación Gold (`kp_gold.search_person_index`):**
  - `SCOPE_REPLACE`: `DELETE gold INNER JOIN import_scope_document` para `batch_id` y `source_code`, seguido de `INSERT INTO search_person_index SELECT ... FROM search_personas WHERE batch_id = ?`.
  - `FULL_REPLACE`: `INSERT ... ON DUPLICATE KEY UPDATE` desde `search_personas`, seguido de `DELETE FROM search_person_index WHERE source_code = ? AND batch_id <> ?`.
- **Integridad previa al commit:** Conteos exactos (`bronze_count == file_rows`, `silver_count == inserted_rows`, `scope_count == stats.scope_count`), correspondencia bidireccional `search_personas` ↔ `import_scope_document`, `published_count == silver_count`, lock `FOR UPDATE` sobre `import_batch` y `import_dataset_source`, actualización atómica a `COMPLETADO`, y `COMMIT`.
- **Recuperación `recover-publish` (`--publish-only`):** Preflight sobre batch en `PROCESANDO` o `ERROR` con `rows_invalid = 0`, verificando conteos Bronze/Silver/Scope y fuente activa antes de publicar Gold y cerrar en `COMPLETADO`.

## 4. Contrato JSON Laravel ↔ `kpdm-etl`

- Eventos de métricas: `event: "search_phase_metric"` con exactamente las 16 fases aceptadas por `EtlProcessRunner.php` y los mismos campos numéricos/booleanos.
- Eventos de ciclo de vida: `worker_completed`, `worker_rejected`, `worker_crashed`, `worker_connection_cleanup_failed`.
- Comando `kpdm-etl preview`: devuelve un objeto JSON estructurado con `schema_version`, `headers`, `rows` (hasta `limit`), `sample_row_count`, `empty_rows_skipped`, `truncated`, `duration_seconds`, `peak_memory_mb`.
- Ningún campo emitido puede contener datos de personas en logs de error o diagnósticos.

## 5. Contratos que cambian vs. contratos conservados

| Contrato | Estado | Detalle |
|---|---|---|
| Tablas Bronze/Silver/Gold de PERSONAS | **Conservado sin cambios** | Cero DDL destructivo sobre tablas existentes |
| Tablas Control existentes (`import_batch`, etc.) | **Conservado + extensión opcional no destructiva** | Se añade tabla nueva `search_import_previews` para preview asíncrono y columna `etl_engine` opcional/retrocompatible |
| Preview síncrono en HTTP para PERSONAS | **Adaptado (V2)** | Reemplazado por preview asíncrono en cola + polling cuando Rust está activo |
| CLI de ejecución para PERSONAS | **Nuevo binario `kpdm-etl`** | Invocado por `EtlProcessRunner` según motor resuelto |
