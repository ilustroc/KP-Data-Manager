# Fase 03 — Arquitectura Modular SEARCH en `kpdm-etl v0.2.0`

## 1. Diseño del motor unificado

`kpdm-etl v0.2.0` consolida los 10 datasets SEARCH sobre un núcleo único sin duplicar la lógica de I/O, hashing, chunks, transacciones ni publicación Gold:

```text
etl-rust/src/
├── cli/mod.rs               # Subcomandos: version, health, preview, analyze-preview, validate, process, recover-publish
├── config/mod.rs            # Configuración fail-closed desde .env (rechaza root)
├── readers/                 # Streaming CSV (BOM/comillas/multilínea) y XLSX (ZIP+XML, límites anti-zip-bomb)
├── domain/
│   ├── models.rs            # SearchSilverRecord enum (10 variantes tipadas) + BatchRecord + RowError
│   ├── hashing.rs           # canonical_raw_payload, row_hash, record_hash (paridad byte-a-byte con Python)
│   └── normalizers.rs       # DNI, dígitos, YYYYMM, Decimal exacto (sin f32/f64), fechas Excel 1900/1904
├── profiles/search/
│   ├── mod.rs               # Registro SearchDataset (10 perfiles), DedupPolicy, ConflictPolicy, dispatch
│   ├── telefonos.rs         # Catálogo v1 (13 operadores, precedencia de nombres largos), teléfono, fecha
│   ├── correos.rs           # Email + bloqueo sincorreo@sincorreo.com
│   ├── direcciones.rs       # Colapso whitespace, procedencia_anio, EMPTY_ADDRESS -> scope
│   ├── familia.rs           # Texto crudo, DOCUMENT_REQUIRED, sin deduplicación
│   ├── vehiculos.rs         # Años 1900-2100, placa normalizada, firma de conflicto
│   ├── propiedades.rs       # Partida registral uppercase texto (ceros iniciales), firma de conflicto
│   ├── sbs_resumen.rs       # 5 calificaciones DECIMAL(7,4), tolerancia suma [99.50, 100.50], conflicto
│   ├── sbs_detalle.rs       # Recuperación determinística de columnas desplazadas + bloqueo ambiguo
│   └── laboral_essalud.rs   # RUC 11 dígitos, período YYYYMM, sueldo DECIMAL(18,2), situación uppercase
├── pipelines/
│   ├── personas.rs          # Normalizador PERSONAS v1 preservado intacto
│   └── search.rs            # Pipeline unificado streaming O(chunk_size) para los 10 datasets
├── preview/mod.rs           # Motor analyze-preview + generación streaming de CSV privado de errores
├── database/mod.rs          # MySQL 8.0 (sqlx-mysql): Bronze, Silver (10 tablas), Scope, Gold (10 tablas), locks
├── publication/mod.rs       # Validación de permisos FULL_REPLACE / SCOPE_REPLACE / UPSERT
├── recovery/mod.rs          # Recuperación publish-only unificada para los 10 datasets
└── metrics/mod.rs           # Eventos JSON compatibles con EtlProcessRunner.php
```

## 2. Integración Laravel

- **Selección por dataset (`config/etl.php` + `EtlEngineResolver`):** 10 feature flags independientes (`ETL_RUST_PERSONAS_ENABLED` + 9 nuevas en `false` por defecto).
- **Persistencia por batch (`import_batch.etl_engine`):** inmutable una vez registrado el batch; `forBatch()` es fail-closed y nunca realiza fallback silencioso a Python.
- **Preview asíncrono integral:** `SearchImportPreviewService` enruta cualquier dataset SEARCH habilitado en Rust a la cola `etl` (`GenerateSearchPreview`), ejecutando `kpdm-etl preview` (PERSONAS, FAMILIA) o `kpdm-etl analyze-preview` (los otros 8 datasets), persistiendo `analysis_json`, `analysis_mapping_hash` y `errors_csv_path` en `kp_control.search_import_previews`.
