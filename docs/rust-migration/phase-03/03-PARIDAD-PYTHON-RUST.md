# Resultados de Paridad Python vs. Rust (MySQL 8.0.46 — 10 Datasets SEARCH)

Ejecutado sobre esquemas aislados (`py_*` vs `rs_*`) en MySQL `8.0.46` real con cuenta ETL de privilegios mínimos y `ETL_INSERT_BATCH_SIZE=2` (para forzar deduplicación y conflictos entre chunks) en `parity_python_vs_rust.py` y `parity_search_all.py`.

## Matriz de paridad byte-a-byte

| Dataset | FULL_REPLACE (CSV) | SCOPE_REPLACE (XLSX) | UPSERT | Errores y Conflictos | Recover-Publish | Estado |
|---|---|---|---|---|---|---|
| `PERSONAS` | PASS (100%) | PASS (100%) | N/A | PASS (100%) | PASS (+lock contention) | **PASS** |
| `TELEFONOS` | PASS (100%) | PASS (100%) | PASS (100%) | PASS (`DUPLICATE_DOCUMENT_PHONE`, `OPERATOR_AMBIGUOUS`) | PASS | **PASS** |
| `CORREOS` | PASS (100%) | PASS (100%) | N/A | PASS (`EMAIL_INVALID`, `sincorreo`) | PASS | **PASS** |
| `DIRECCIONES` | PASS (100%) | PASS (100% + `EMPTY_ADDRESS` limpia scope) | N/A | PASS (`DOCUMENT_INVALID`) | PASS | **PASS** |
| `FAMILIA` | PASS (100%, sin dedup) | PASS (100%) | N/A | PASS (`DOCUMENT_REQUIRED`) | PASS | **PASS** |
| `VEHICULOS` | PASS (100%) | PASS (100%) | N/A | PASS (`VEHICLE_PLATE_CONFLICT`) | PASS | **PASS** |
| `PROPIEDADES` | PASS (100%) | PASS (100%) | N/A | PASS (`PROPERTY_CONFLICT`) | PASS | **PASS** |
| `SBS_RESUMEN` | PASS (100%) | PASS (100%) | N/A | PASS (`SBS_SUMMARY_CONFLICT`, `SBS_PERCENTAGE_TOTAL_INVALID`) | PASS | **PASS** |
| `SBS_DETALLE` | PASS (100% + shifted recovery) | PASS (100%) | N/A | PASS (`SBS_DETAIL_COLUMN_SHIFT_AMBIGUOUS`) | PASS | **PASS** |
| `LABORAL_ESSALUD` | PASS (100%) | PASS (100%) | N/A | PASS (`RUC_INVALID`, `SALARY_INVALID`, `PERIOD_INVALID`) | PASS | **PASS** |

## Campos comparados byte-a-byte

- `kp_control.import_batch`: `estado`, `filas_archivo`, `filas_insertadas`, `filas_duplicadas`, `filas_error`, `rows_valid`, `rows_invalid`, `rows_published`, `scope_count`.
- `kp_bronze.search_raw_row`: `source_row`, `raw_payload`, `row_hash`.
- `kp_silver.search_*`: todas las columnas funcionales + `record_hash`.
- `kp_gold.search_*`: todas las columnas publicadas vigentes (incluyendo preservación de registros previos fuera de scope).
- `kp_control.import_scope_document`: conjunto exacto de documentos.
- `kp_control.import_error`: `numero_fila`, `campo`, `valor`, `error`.

**Divergencias encontradas:** `0`.
