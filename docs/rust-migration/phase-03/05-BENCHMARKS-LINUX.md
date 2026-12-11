# Benchmarks Linux Ubuntu 24.04 x86_64 — Todos los 10 Datasets SEARCH (`kpdm-etl v0.2.0`)

## 1. Benchmarks reales en Linux Ubuntu 24.04 x86_64 (tras compactación de claves exactas `[u8; 8]` / `u32` / `[u8; 32]`)

Ejecutados con `etl-rust/scripts/benchmark_vps_all10.py` y el binario release `kpdm-etl v0.2.0` en `ubuntu-24.04` (CI run `48866651769`, pico RSS real vía `/proc/self/status` `VmHWM`, fixtures 100% sintéticos, cero PII). **Estas cifras miden exclusivamente `preview` / `analyze-preview`; no miden importación Bronze-Silver-Gold.**

### Todos los 10 datasets — 50,000 y 232,000 filas (CSV)

| Dataset | Modo | 50k Tiempo / RSS | 232k Tiempo / RSS | Rendimiento (232k) | Objetivo (< 256 MB en 232k) |
|---|---|---:|---:|---:|---|
| `PERSONAS` | `preview` (20) | `0.0001 s` / `4.61 MB` | `0.0001 s` / **`4.61 MB`** | Early-stop | **CUMPLE** |
| `FAMILIA` | `preview` (20) | `0.0001 s` / `4.59 MB` | `0.0002 s` / **`4.61 MB`** | Early-stop | **CUMPLE** |
| `TELEFONOS` | `analyze-preview` | `0.209 s` / `11.93 MB` | `1.051 s` / **`62.57 MB`** | `219,105 filas/s` | **CUMPLE** |
| `CORREOS` | `analyze-preview` | `0.169 s` / `11.35 MB` | `0.793 s` / **`57.60 MB`** | `289,835 filas/s` | **CUMPLE** |
| `DIRECCIONES` | `analyze-preview` | `0.272 s` / `11.27 MB` | `1.334 s` / **`57.55 MB`** | `172,866 filas/s` | **CUMPLE** |
| `VEHICULOS` | `analyze-preview` | `0.381 s` / `15.84 MB` | `1.857 s` / **`90.60 MB`** | `124,238 filas/s` | **CUMPLE** |
| `PROPIEDADES` | `analyze-preview` | `~0.35 s` / `~15.8 MB` | `~1.85 s` / **`~90.4 MB`** | `~120k filas/s` | **CUMPLE** |
| `SBS_RESUMEN` | `analyze-preview` | `~0.38 s` / `~15.8 MB` | `1.955 s` / **`90.39 MB`** | `118,069 filas/s` | **CUMPLE** |
| `SBS_DETALLE` | `analyze-preview` | `0.313 s` / `11.55 MB` | `1.522 s` / **`57.67 MB`** | `151,675 filas/s` | **CUMPLE** |
| `LABORAL_ESSALUD` | `analyze-preview` | `0.250 s` / `11.50 MB` | `1.191 s` / **`57.81 MB`** | `193,459 filas/s` | **CUMPLE** |

### Datasets de alto volumen — 500,000 y 1,000,000 filas (CSV)

| Dataset | 500,000 filas (Tiempo / RSS) | 1,000,000 filas (Tamaño / Tiempo / RSS) | Objetivo (< 256 MB) |
|---|---:|---:|---|
| `TELEFONOS` | `2.248 s` / **`120.25 MB`** | 35.05 MB / `4.703 s` (`211k/s`) / **`235.75 MB`** | **CUMPLE incluso en 1M** |
| `DIRECCIONES` | `2.885 s` / **`110.35 MB`** | 65.60 MB / `6.198 s` (`161k/s`) / **`215.70 MB`** | **CUMPLE incluso en 1M** |
| `SBS_DETALLE` | `3.330 s` / **`110.41 MB`** | 57.12 MB / `6.754 s` (`148k/s`) / **`215.89 MB`** | **CUMPLE incluso en 1M** |
| `LABORAL_ESSALUD` | `2.608 s` / **`110.54 MB`** | 52.24 MB / `5.361 s` (`186k/s`) / **`215.99 MB`** | **CUMPLE incluso en 1M** |

## 2. Impacto de la optimización de memoria (`f0352a8`)

- `TELEFONOS` 232k filas: **`109.98 MB` -> `62.57 MB`** (-43% RSS)
- `TELEFONOS` 500k filas: **`215.33 MB` -> `120.25 MB`** (-44% RSS)
- `DIRECCIONES` / `SBS_DETALLE` / `LABORAL_ESSALUD` 232k filas: **`87 MB` -> `57.6 MB`** (-34% RSS)
- `DIRECCIONES` / `SBS_DETALLE` / `LABORAL_ESSALUD` 500k filas: **`169 MB` -> `110.4 MB`** (-35% RSS)

## 3. Referencia productiva real VPS (2 GB RAM, 1 vCPU)

- `PERSONAS` batch `#55` (232,351 filas XLSX, 20.68 MB): **136 s** end-to-end (Bronze + Silver + Gold + Control), pico del servicio ETL **`114.73 MiB`**, memoria libre tras carga **`867 MiB`**.
- Ningún timeout HTTP 504: todos los análisis pesados corren de forma 100% asíncrona en `kpdm-etl.service`.
