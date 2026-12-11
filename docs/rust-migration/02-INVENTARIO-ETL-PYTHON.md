# Inventario Completo del Motor ETL Python (`etl/`)

Este documento registra todas las responsabilidades actuales del motor Python en `etl/src/` para planificar la migración progresiva sin perder reglas de negocio. En esta entrega **únicamente se migra `PERSONAS`**; todos los demás módulos permanecen en Python sin cambios.

## 1. Núcleo e infraestructura Python

| Módulo | Responsabilidad | Estado en esta entrega |
|---|---|---|
| `etl/src/config.py` | Carga `.env`, valida `ETL_DB_USERNAME` (rechaza `root`, `jesus_admin`, `kp_data_manager_app`), identificadores de BD, `storage_root`, `insert_batch_size` (5000), `search_publication_lock_timeout` (10s). | Paridad implementada en `etl-rust/src/config/` |
| `etl/src/worker.py` | CLI `python -m src.worker --batch-id ID [--publish-only]`, logs JSON estructurados a stdout, diagnóstico seguro de errores MySQL (`pymysql`), cierre de conexión garantizado. | Paridad en `kpdm-etl process` / `recover-publish` |
| `etl/src/metrics.py` | `SearchMetrics`: medición por fase (`parse_normalize`, `bronze_insert`, `bronze_id_lookup`, `silver_insert`, `scope_lookup`, `scope_insert`, `dedup_lookup`, `preflight`, `gold_source_validation`, `gold_insert`, `gold_delete`, `integrity_validation`, `batch_final_lock`, `batch_finalize`, `commit`, `total`), `peak_memory_mb` RSS. | Paridad en `etl-rust/src/metrics/` |
| `etl/src/db.py` | Conexión `pymysql`, transacciones explícitas, advisory locks `GET_LOCK`/`RELEASE_LOCK`, operaciones Bronze/Silver/Gold/Control para PAGOS, CARTERAS y SEARCH. | Subconjunto PERSONAS migrado a `etl-rust/src/database/` |
| `etl/src/domain/normalizers.py` | `cell_to_text` (preserva ceros en máscaras `^0+$`), `normalize_date`, `normalize_optional_excel_date`, `normalize_optional_text`, `normalize_money` (`Decimal`), `normalize_phone`, `value_for_error`. | Núcleo reutilizable en `etl-rust/src/domain/` |
| `etl/src/domain/search_hashing.py` | `canonical_raw_payload`, `row_hash` (SHA-256), `record_hash` (SHA-256) con JSON compacto `separators=(",", ":")`, `ensure_ascii=False`. | Paridad byte-a-byte en `etl-rust/src/domain/hashing.rs` |
| `etl/src/parsers/` | `search_parser.py` (CSV `utf-8-sig` `,`/`;`, XLSX `openpyxl read_only=True`), `csv_parser.py`, `xlsx_parser.py`, `cartera_parser.py`. | Lectores CSV y XLSX streaming en `etl-rust/src/readers/` |

## 2. Datasets SEARCH

| Dataset | Perfil Python | Tablas Silver / Gold | Modos permitidos | Motor en V2 (Fase 02) |
|---|---|---|---|---|
| **PERSONAS** | `profiles/search/personas.py` | `kp_silver.search_personas` → `kp_gold.search_person_index` | `FULL_REPLACE`, `SCOPE_REPLACE` | **Rust** (vía feature flag) |
| TELEFONOS | `profiles/search/telefonos.py` + `operator_matcher.py` | `kp_silver.search_telefonos` → `kp_gold.search_telefonos` | `FULL_REPLACE`, `SCOPE_REPLACE`, `UPSERT` | Python |
| CORREOS | `profiles/search/correos.py` | `kp_silver.search_correos` → `kp_gold.search_correos` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |
| DIRECCIONES | `profiles/search/direcciones.py` | `kp_silver.search_direcciones` → `kp_gold.search_direcciones` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |
| FAMILIA | `profiles/search/familia.py` | `kp_silver.search_familiares` → `kp_gold.search_familiares` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |
| VEHICULOS | `profiles/search/vehiculos.py` | `kp_silver.search_vehiculos` → `kp_gold.search_vehiculos` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |
| PROPIEDADES | `profiles/search/propiedades.py` | `kp_silver.search_propiedades` → `kp_gold.search_propiedades` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |
| SBS_RESUMEN | `profiles/search/sbs_resumen.py` | `kp_silver.search_sbs_resumen` → `kp_gold.search_sbs_resumen` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |
| SBS_DETALLE | `profiles/search/sbs_detalle.py` | `kp_silver.search_sbs_detalle` → `kp_gold.search_sbs_detalle` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |
| LABORAL_ESSALUD | `profiles/search/laboral_essalud.py` | `kp_silver.search_laboral_essalud` → `kp_gold.search_laboral_essalud` | `FULL_REPLACE`, `SCOPE_REPLACE` | Python |

## 3. Otros dominios ETL (fuera de alcance en Fases 00–02)

| Dominio | Módulos Python | Motor en V2 (Fase 02) |
|---|---|---|
| PAGOS | `loaders/pagos_loader.py`, `parsers/csv_parser.py`, `parsers/xlsx_parser.py` | Python |
| CARTERA BBVA | `loaders/cartera_loader.py`, `profiles/carteras/bbva.py` | Python |
| CARTERA CAJA AREQUIPA | `loaders/cartera_loader.py`, `profiles/carteras/caja_arequipa.py` | Python |
| CARTERA COMPARTAMOS | `loaders/cartera_loader.py`, `profiles/carteras/compartamos.py` | Python |
| CARTERA CONFIANZA | `loaders/cartera_loader.py`, `profiles/carteras/confianza.py` | Python |
| CARTERA WANDOO | `loaders/cartera_loader.py`, `profiles/carteras/wandoo.py` | Python |
| ASIGNACIONES MENSUALES | `monthly_assignment_generator.py`, `monthly_assignment_preflight.py`, `domain/monthly_assignment.py` | Python |
| Recuperación `publish-only` | `loaders/search_loader.py::recover_publish` | Rust para `PERSONAS` (cuando flag ON), Python para resto |
