# Benchmarks Fase 03 — Análisis Completo y Procesamiento (`kpdm-etl v0.2.0`)

## 1. Benchmarks sintéticos `analyze-preview` (CSV — binario `--release --locked`)

Ejecutados con `etl-rust/scripts/benchmark_search_phase03.py` (fixtures 100% sintéticos, cero PII):

| Dataset | Filas | Tamaño CSV | Tiempo Rust (`analyze-preview`) | Tiempo wall | Rendimiento (filas/s) |
|---|---:|---:|---:|---:|---:|
| `TELEFONOS` | 50,000 | 1.75 MB | `0.294 s` | `0.331 s` | `151,110` |
| `TELEFONOS` | 232,000 | 8.13 MB | `1.557 s` | `1.735 s` | `133,728` |
| `TELEFONOS` | 500,000 | 17.52 MB | `3.408 s` | `3.801 s` | `131,544` |
| `DIRECCIONES` | 50,000 | 3.23 MB | `0.317 s` | `0.346 s` | `144,398` |
| `DIRECCIONES` | 232,000 | 15.14 MB | `1.856 s` | `1.948 s` | `119,115` |
| `DIRECCIONES` | 500,000 | 32.75 MB | `4.461 s` | `4.660 s` | `107,301` |
| `SBS_DETALLE` | 50,000 | 2.86 MB | `0.340 s` | `0.368 s` | `135,940` |
| `SBS_DETALLE` | 232,000 | 13.25 MB | `1.888 s` | `1.993 s` | `116,426` |
| `SBS_DETALLE` | 500,000 | 28.56 MB | `4.951 s` | `5.246 s` | `95,305` |
| `LABORAL_ESSALUD` | 50,000 | 3.09 MB | `0.328 s` | `0.359 s` | `139,358` |
| `LABORAL_ESSALUD` | 232,000 | 14.33 MB | `1.585 s` | `1.670 s` | `138,961` |
| `LABORAL_ESSALUD` | 500,000 | 30.89 MB | `3.283 s` | `3.554 s` | `140,674` |

> **Medición Linux Ubuntu 24.04 x86_64 (incluyendo pico RSS real vía `/proc/self/status` `VmHWM`):** ejecutada automáticamente en el workflow CI `mysql8-parity-python-vs-rust` sobre runner `ubuntu-24.04` con el binario definitivo `kpdm-etl v0.2.0`.

## 2. Referencia productiva real VPS (2 GB RAM, 1 vCPU)

- `PERSONAS` batch `#55` (232,351 filas XLSX, 20.68 MB): **136 s** end-to-end (Bronze + Silver + Gold + Control), pico de memoria del servicio ETL **`114.73 MiB`** (< 256 MiB objetivo), memoria disponible tras carga **`867 MiB`**.
- Ningún timeout HTTP 504: los previews pesados de los 8 datasets con análisis obligatorio se ejecutan ahora de forma asíncrona en `kpdm-etl.service` en ~1.5–5 segundos para 232k–500k filas.
