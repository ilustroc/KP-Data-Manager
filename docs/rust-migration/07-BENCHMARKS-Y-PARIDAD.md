# Resultados de Paridad Python vs. Rust y Benchmarks Sintéticos (PERSONAS)

Todos los benchmarks y pruebas de paridad se ejecutaron exclusivamente con **datos 100% sintéticos** y contenedores MySQL 8.0.46 aislados (cero datos personales reales, cero acceso a producción).

## 1. Pruebas de paridad Python vs. Rust (MySQL 8.0.46)

Ejecutado mediante `etl-rust/scripts/parity_python_vs_rust.py` sobre dos juegos de esquemas completamente independientes (`py_*` vs `rs_*`) con los contratos SQL reales (`024`, `026`, `027`, `028`, `029`) y usuario ETL de privilegio mínimo:

| Escenario | Resultado | Detalle verificado |
|---|---|---|
| 1. `FULL_REPLACE` CSV (UTF-8 BOM, ceros iniciales, Unicode `Ñ/Ü/Á/É`, `NULL`, fechas ISO y `DD/MM/YYYY`, placeholders `/ /`) | **PASS (100% paridad)** | `import_batch`, `import_error`, `import_scope_document`, `search_raw_row` (`raw_payload` + `row_hash` SHA-256), `search_personas` (`record_hash` SHA-256), `search_person_index` (incluyendo `padre` y `madre`) |
| 2. `SCOPE_REPLACE` XLSX (actualización parcial, alta nueva, preservación de documentos fuera de alcance) | **PASS (100% paridad)** | Paridad exacta en Bronze, Silver, Scope y Gold |
| 3. Errores de validación y duplicados intra-batch (`COMPLETADO_CON_ERRORES`) | **PASS (100% paridad)** | `rows_published = 0`, Gold intacto, mismos registros en `import_error` |
| 4a. Contención de Advisory Lock (`kpdm:search:<sha256[:40]>`) | **PASS** | Rust falla controladamente, marca `ERROR`, ejecuta rollback y deja Gold intacto |
| 4b. Recuperación `recover-publish` (`--publish-only`) | **PASS** | Rust recupera batch `ERROR` → `COMPLETADO` y publica Gold verificando integridad Bronze/Silver/Scope |

## 2. Benchmarks sintéticos (50k, 232k, 500k, 1M filas)

Datos exactos capturados en `docs/rust-migration/benchmark_results.json` mediante `etl-rust/scripts/benchmark_personas.py` (Windows x86_64, `kpdm-etl` compilado en `--release`):

### Comparativa de Preview (muestra de 20 filas)

| Filas | Formato | Tamaño | PHP Preview actual (`OpenSpout`) | Rust Preview (`kpdm-etl preview`) | Mejora |
|---:|---|---:|---:|---:|---:|
| 50,000 | CSV | 5.57 MB | 1.30 s (48 MB) | **0.052 s** (16.9 ms interno) | **25x** |
| 50,000 | XLSX | 3.10 MB | 22.12 s (48 MB) | **0.055 s** (22.6 ms interno) | **402x** |
| 232,000 | CSV | 26.01 MB | 6.95 s (48 MB) | **0.053 s** (17.5 ms interno) | **131x** |
| **232,000** | **XLSX** | **14.46 MB** | **62.87 s** *(supera timeout 60 s → 504)* | **0.042 s** *(18.5 ms interno)* | **~1,497x** |
| 500,000 | CSV | 56.18 MB | *(omitido)* | **0.038 s** (11.3 ms interno) | — |
| 500,000 | XLSX | 31.20 MB | *(omitido)* | **0.034 s** (14.0 ms interno) | — |
| 1,000,000 | CSV | 112.46 MB | *(omitido)* | **0.034 s** (10.6 ms interno) | — |

### Comparativa de lectura + normalización + validación completa

| Filas | Formato | Python (`openpyxl`/`csv` + `PersonasV1Normalizer`) | Rust (`kpdm-etl validate --release`) | Throughput Rust | Mejora |
|---:|---|---:|---:|---:|---:|
| 50,000 | CSV | 12.76 s (3,918 filas/s) | **0.66 s** | **76,113 filas/s** | **19.4x** |
| 50,000 | XLSX | 36.90 s (1,355 filas/s) | **1.47 s** | **33,932 filas/s** | **25.0x** |
| 232,000 | CSV | 38.66 s (6,001 filas/s) | **2.72 s** | **85,428 filas/s** | **14.2x** |
| **232,000** | **XLSX** | **122.74 s** (1,890 filas/s) | **5.85 s** | **39,678 filas/s** | **21.0x** |
| 500,000 | CSV | *(omitido)* | **5.28 s** | **94,698 filas/s** | — |
| 500,000 | XLSX | *(omitido)* | **13.03 s** | **38,360 filas/s** | — |
| 1,000,000 | CSV | *(omitido)* | **11.41 s** | **87,633 filas/s** | — |

## 3. Evaluación frente a objetivos iniciales

- **Eliminar 504 en `/cargas/search/preview`:** Cumplido por doble vía: arquitectura asíncrona (el HTTP POST solo guarda y encola) + lectura Rust early-stop en **0.042 s** para 232,000 filas XLSX (objetivo < 10 s).
- **Cero divergencias funcionales frente a Python:** Cumplido (100% paridad verificada en MySQL 8.0.46).
- **Memoria acotada:** Lector XLSX streaming sin cargar el workbook completo; la medición RSS exacta en Linux (`VmHWM` desde `/proc/self/status`) se emite automáticamente en cada ejecución sobre Ubuntu 24.04.

## 4. Validación real en Linux `x86_64` con límite de 2 GB RAM / 4 GB swap (`benchmark_linux_vps_results.json`)

Ejecutado dentro de contenedor Linux `x86_64` (`--memory=2g --memory-swap=4g`) contra MySQL 8.0.46 usando archivos XLSX con `sharedStrings.xml` realistas (DNIs únicos con ceros iniciales + 100,000 direcciones extensas únicas con Unicode) y CSV equivalentes.

### 4.1 Rendimiento del lector (`preview` y `validate`) con pico RSS real (`VmHWM`)

| Filas | Formato | Tamaño | Preview (s) | Preview Pico RSS | Validate (s) | Validate filas/s | Validate Pico RSS |
|---:|---|---:|---:|---:|---:|---:|---:|
| 232,000 | CSV | 39.30 MB | **0.0068 s** | **4.17 MB** | **1.87 s** | 124,058 filas/s | **30.06 MB** |
| **232,000** | **XLSX** | **13.57 MB** | **0.0554 s** | **4.53 MB** | **2.66 s** | **87,274 filas/s** | **54.26 MB** |
| 500,000 | CSV | 84.83 MB | **0.0098 s** | **4.35 MB** | **4.36 s** | 114,792 filas/s | **55.60 MB** |
| **500,000** | **XLSX** | **28.93 MB** | **0.0938 s** | **4.64 MB** | **5.83 s** | **85,821 filas/s** | **94.24 MB** |
| 1,000,000 | CSV | 169.76 MB | **0.0055 s** | **4.27 MB** | **7.32 s** | 136,552 filas/s | **107.19 MB** |
| **1,000,000** | **XLSX** | **57.58 MB** | **0.1975 s** | **4.55 MB** | **12.11 s** | **82,562 filas/s** | **172.55 MB** |

### 4.2 Importación completa E2E en MySQL 8.0.46 (232,000 personas XLSX)

- **Tiempo total E2E (Bronze + Silver + Scope + Gold + Validación de integridad + Commit):** **51.20 s** (**4,531.5 filas/s**)
- **Pico RSS real (`VmHWM`) del proceso Rust `kpdm-etl`:** **49.87 MB** *(muy por debajo del objetivo de 128–256 MB para un VPS de 2 GB)*
- **Integridad verificada:** `bronze_count = 232,000`, `silver_count = 232,000`, `gold_count = 232,000`, `estado = 'COMPLETADO'`.
- **Desglose por fase:**
  - `parse_normalize`: **3.61 s** (64,315 filas/s)
  - `dedup_lookup`: **2.82 s**
  - `bronze_insert`: **15.57 s** (14,897 filas/s)
  - `bronze_id_lookup`: **1.53 s**
  - `silver_insert`: **10.47 s** (22,150 filas/s)
  - `scope_lookup` + `scope_insert`: **2.70 s** + **4.33 s**
  - `gold_insert`: **6.84 s** (33,905 filas/s)
  - `integrity_validation`: **1.55 s**
  - `commit`: **1.37 s**
