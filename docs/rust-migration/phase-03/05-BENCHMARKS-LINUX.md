# Benchmarks Linux Ubuntu 24.04 x86_64 — Fase 03 (`kpdm-etl v0.2.0`)

## 1. Benchmarks reales en Linux Ubuntu 24.04 x86_64 (`analyze-preview` + RSS vía `/proc/self/status` `VmHWM`)

Ejecutados con el binario release definitivo `kpdm-etl v0.2.0` en `ubuntu-24.04` (CI run `48861022232`, fixtures 100% sintéticos, cero PII):

| Dataset | Filas | Tamaño CSV | Tiempo Rust (`analyze-preview`) | Rendimiento (filas/s) | Pico RSS Linux (`VmHWM`) | Objetivo (< 256 MB en 232k) |
|---|---:|---:|---:|---:|---:|---|
| `TELEFONOS` | 50,000 | 1.75 MB | ~0.2 s | >200k | `21.94 MB` | **CUMPLE** |
| `TELEFONOS` | 232,000 | 8.13 MB | ~1.0 s | >200k | `109.98 MB` | **CUMPLE** |
| `TELEFONOS` | 500,000 | 17.52 MB | ~2.2 s | >200k | `215.33 MB` | **CUMPLE (<256 MB incluso en 500k)** |
| `DIRECCIONES` | 50,000 | 3.23 MB | ~0.2 s | >240k | `18.04 MB` | **CUMPLE** |
| `DIRECCIONES` | 232,000 | 15.14 MB | `0.935 s` | `240,439` | `86.93 MB` | **CUMPLE** |
| `DIRECCIONES` | 500,000 | 32.75 MB | `2.006 s` | `238,253` | `169.20 MB` | **CUMPLE (<256 MB incluso en 500k)** |
| `SBS_DETALLE` | 50,000 | 2.86 MB | `0.206 s` | `235,050` | `18.17 MB` | **CUMPLE** |
| `SBS_DETALLE` | 232,000 | 13.25 MB | `1.066 s` | `211,540` | `87.23 MB` | **CUMPLE** |
| `SBS_DETALLE` | 500,000 | 28.56 MB | `2.357 s` | `203,530` | `169.36 MB` | **CUMPLE (<256 MB incluso en 500k)** |
| `LABORAL_ESSALUD` | 50,000 | 3.09 MB | `0.164 s` | `294,212` | `18.12 MB` | **CUMPLE** |
| `LABORAL_ESSALUD` | 232,000 | 14.33 MB | `0.851 s` | `264,304` | `87.14 MB` | **CUMPLE** |
| `LABORAL_ESSALUD` | 500,000 | 30.89 MB | `1.904 s` | `247,672` | `169.34 MB` | **CUMPLE (<256 MB incluso en 500k)** |

## 2. Referencia productiva real VPS (2 GB RAM, 1 vCPU)

- `PERSONAS` batch `#55` (232,351 filas XLSX, 20.68 MB): **136 s** end-to-end (Bronze + Silver + Gold + Control), pico de memoria del servicio ETL **`114.73 MiB`** (< 256 MiB objetivo), memoria disponible tras carga **`867 MiB`**.
- Ningún timeout HTTP 504: los previews pesados de los 8 datasets con análisis obligatorio se ejecutan ahora de forma asíncrona en `kpdm-etl.service` en ~0.85–1.07 s (232k filas) y ~1.90–2.36 s (500k filas) sobre Linux Ubuntu 24.04 x86_64.
