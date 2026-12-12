# Cierre Técnico — KP-Data-Manager V2 Fase 03

## 1. Resumen ejecutivo

- **Motor Rust:** `kpdm-etl v0.2.0` (todos los 10 datasets SEARCH soportados).
- **Rama:** `feature/rust-etl-search-v2` (base `origin/master` `1d155503fcc2358ccf9647a805e56f1ef27443da`).
- **Módulos preservados en Python:** `PAGOS`, `CARTERAS` (BBVA, Caja Arequipa, Compartamos, Confianza, Wandoo) y `ASIGNACIONES`.
- **Migraciones aditivas:** `066_extend_search_import_previews_analysis.sql` y `067_add_registered_batch_to_search_import_previews.sql`. La última añade `registered_batch_id` nullable y único para registrar el batch y la confirmación en una misma transacción; cero cambios en Bronze/Silver/Gold.

## 2. Puertas de calidad locales

- `cargo fmt --all -- --check`: **PASS**
- `cargo clippy --all-targets --all-features -- -D warnings`: **PASS (0 warnings)**
- `cargo test --locked`: **PASS (13/13: 6 core + 7 multi-dataset SEARCH & analyze-preview)**
- `cargo build --release --locked`: **PASS (`kpdm-etl v0.2.0`)**
- Paridad Python vs. Rust en MySQL 8.0.46 (`parity_python_vs_rust.py` + `parity_search_all.py`): **PASS (10/10 datasets SEARCH, 0 divergencias)**
- Regresiones Python ETL (`pytest -q`): **PASS (580 passed, 18 skipped)**
- Benchmarks de `preview` sintético: consultar `05-BENCHMARKS-LINUX.md`; sus tiempos no representan la importación integral.
- Prueba MySQL 8.0.46 con procesos/conexiones independientes: **PASS** para reanálisis simultáneo y confirmación frente a cancelación.
- Pruebas de fallos inducidos: **PASS** para registro tras copia del archivo, despacho fallido, reintento sin batch duplicado y reconciliación de una confirmación abandonada.
- Suite Laravel local: **370 passed, 1 skipped, 1686 assertions**. CI PHP 8.3/MySQL 8.0.46: **371 passed, 1692 assertions**. Los cuatro trabajos de CI del commit `86349c9` concluyeron en verde.
- DIRECCIONES omite ahora la consulta de `scope_without_silver` cuyo resultado se descartaba por su regla `EMPTY_ADDRESS`; se conserva `silver_without_scope`. El caso integral CSV de 232k filas pasó tras el ajuste y la paridad Python/Rust de los 10 datasets volvió a pasar en MySQL 8.0.46.
- La validación de cobertura de FAMILIA, VEHICULOS, PROPIEDADES, SBS_RESUMEN, SBS_DETALLE y LABORAL_ESSALUD fija los índices por `documento` existentes en el esquema. En MySQL 8.0.46, las consultas de FAMILIA y VEHICULOS superaron 283 s sin terminar y la de SBS_RESUMEN superó 87 s; con el índice correcto tardaron 2.5–3.5 s. Se conservan los mismos predicados y resultados.
- Benchmark integral MySQL 8.0.46 con 1 vCPU/2 GiB RAM: **36/36 escenarios aprobados**, diez datasets CSV/XLSX a 232k y cuatro datasets CSV/XLSX a 500k/1M. Cada batch terminó `COMPLETADO` y Bronze/Silver/Gold igualaron las filas de entrada. Tiempo `process` 68.84–910.48 s; pico RSS Rust 17.73–130.30 MiB; crecimiento InnoDB 355.39–2,319.34 MiB. Ver `05-BENCHMARKS-LINUX.md` y `benchmark_e2e_results.json`.
- GitHub Actions: `Rust Quality, Audit & Linux x86_64 Build`, `Parity Python vs Rust (MySQL 8.0.46) & Python Regressions`, `Laravel Integration, MySQL Concurrency & Rust-vs-PHP Preview Parity` y `MySQL 8.0` para Gold de PERSONAS. Ver enlaces del PR Draft.

## 3. Decisión GO / NO-GO por dataset

| Dataset | Paridad MySQL 8.0.46 | Preview Asíncrono Rust | Feature Flag | Recomendación |
|---|---|---|---|---|
| `PERSONAS` | 100% (validado en prod batch #55) | Muestra (20) | `ETL_RUST_PERSONAS_ENABLED` | **GO** |
| `TELEFONOS` | 100% (`FULL_REPLACE`, `SCOPE_REPLACE`, `UPSERT`) | Análisis completo + CSV errores | `ETL_RUST_TELEFONOS_ENABLED` | **GO** |
| `CORREOS` | 100% | Análisis completo + CSV errores | `ETL_RUST_CORREOS_ENABLED` | **GO** |
| `DIRECCIONES` | 100% (incl. `EMPTY_ADDRESS`) | Análisis completo + CSV errores | `ETL_RUST_DIRECCIONES_ENABLED` | **GO** |
| `FAMILIA` | 100% (sin dedup) | Muestra (20) | `ETL_RUST_FAMILIA_ENABLED` | **GO** |
| `VEHICULOS` | 100% (incl. conflictos placa) | Análisis completo + CSV errores | `ETL_RUST_VEHICULOS_ENABLED` | **GO** |
| `PROPIEDADES` | 100% (incl. conflictos partida) | Análisis completo + CSV errores | `ETL_RUST_PROPIEDADES_ENABLED` | **GO** |
| `SBS_RESUMEN` | 100% (incl. `CALIFICACION_PERDIDAD`) | Análisis completo + CSV errores | `ETL_RUST_SBS_RESUMEN_ENABLED` | **GO** |
| `SBS_DETALLE` | 100% (incl. shifted recovery) | Análisis completo + CSV errores | `ETL_RUST_SBS_DETALLE_ENABLED` | **GO** |
| `LABORAL_ESSALUD` | 100% (incl. collation-safe scope) | Análisis completo + CSV errores | `ETL_RUST_LABORAL_ESSALUD_ENABLED` | **GO** |
