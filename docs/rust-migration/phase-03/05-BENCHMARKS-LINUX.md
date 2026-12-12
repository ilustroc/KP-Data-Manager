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

## 2. Importación integral Bronze–Silver–Gold en MySQL 8.0.46

La evidencia de cada escenario se conserva en [`benchmark_e2e_results.json`](benchmark_e2e_results.json). El script `etl-rust/scripts/benchmark_e2e_all10.py` crea un archivo sintético CSV o XLSX, registra un batch real en esquemas MySQL desechables, ejecuta `kpdm-etl process` y registra el estado `COMPLETADO` y los conteos de Bronze, Silver y Gold. El tiempo `wall_seconds` comienza al lanzar `process` y termina cuando concluye; excluye la generación del fixture y el registro previo del batch. `rust_peak_rss_mb` procede de la métrica `total` del proceso Rust. `mysql_before` y `mysql_after` registran memoria instrumentada, páginas de buffer pool, tablas temporales y tamaño físico de los tablespaces InnoDB; `mysql_tablespace_delta_mb` es la diferencia entre ambas lecturas.

MySQL y el runner se fijaron al mismo núcleo lógico (`cpuset-cpus=0`). MySQL dispone de 1.5 GiB RAM y un buffer pool InnoDB de 512 MiB; el runner dispone de 0.5 GiB RAM. El límite agregado es 1 vCPU, 2 GiB RAM y 4 GiB RAM+swap. Se reinician los esquemas desechables antes de cada escenario. Los resultados de `preview` de la sección anterior no forman parte de esta medición.

### Diez datasets, 232,000 filas por formato

Los 20 batches terminaron `COMPLETADO` con 232,000 filas en Bronze, Silver y Gold cada uno. La memoria MySQL instrumentada al terminar estuvo entre 875.88 y 889.24 MiB; el JSON contiene las lecturas antes y después de cada ejecución. Cada celda de tiempo muestra segundos de `process` y pico RSS del binario Rust en MiB.

| Dataset | CSV: s / RSS MiB | XLSX: s / RSS MiB | Crecimiento InnoDB MiB por carga |
|---|---:|---:|---:|
| PERSONAS | 90.52 / 24.73 | 87.09 / 24.91 | 635.38 |
| TELEFONOS | 75.34 / 19.76 | 93.74 / 20.12 | 399.36 |
| CORREOS | 80.37 / 18.46 | 75.44 / 17.73 | 355.39 |
| DIRECCIONES | 109.59 / 21.81 | 113.70 / 23.05 | 531.37 |
| FAMILIA | 93.04 / 21.10 | 104.65 / 21.12 | 463.37 |
| VEHICULOS | 78.85 / 122.75 | 83.87 / 123.37 | 571.36 |
| PROPIEDADES | 68.84 / 95.66 | 101.85 / 94.86 | 451.36 |
| SBS_RESUMEN | 127.55 / 130.30 | 135.58 / 128.83 | 507.39 |
| SBS_DETALLE | 128.60 / 22.89 | 99.60 / 22.99 | 575.34 |
| LABORAL_ESSALUD | 70.42 / 19.46 | 84.68 / 20.26 | 515.34 |

### Datasets de alto volumen, 500,000 y 1,000,000 filas

Los 16 batches adicionales terminaron `COMPLETADO`. En cada caso, los conteos Bronze, Silver y Gold igualaron exactamente las filas solicitadas. La memoria MySQL instrumentada al cierre estuvo entre 877.33 y 877.50 MiB. El crecimiento físico InnoDB alcanzó 2,319.34 MiB en SBS_DETALLE de 1,000,000 filas; comprobar espacio libre para datos temporales, tablespaces y respaldos antes de ejecutar una carga de ese tamaño.

| Dataset | Filas | CSV: s / RSS MiB | XLSX: s / RSS MiB | Crecimiento InnoDB MiB por carga |
|---|---:|---:|---:|---:|
| TELEFONOS | 500,000 | 233.66 / 19.89 | 152.78 / 20.13 | 807.36 |
| TELEFONOS | 1,000,000 | 629.79 / 19.39 | 482.01 / 20.08 | 1,563.36 |
| DIRECCIONES | 500,000 | 307.69 / 22.18 | 189.93 / 22.10 | 1,079.37 |
| DIRECCIONES | 1,000,000 | 843.26 / 22.34 | 705.11 / 23.09 | 2,115.37 |
| SBS_DETALLE | 500,000 | 335.35 / 22.83 | 184.53 / 23.31 | 1,187.34 |
| SBS_DETALLE | 1,000,000 | 910.48 / 22.89 | 724.47 / 23.25 | 2,319.34 |
| LABORAL_ESSALUD | 500,000 | 298.82 / 20.20 | 182.77 / 20.07 | 1,059.34 |
| LABORAL_ESSALUD | 1,000,000 | 822.38 / 20.17 | 689.14 / 20.21 | 2,067.34 |

**Resultado global:** 36/36 escenarios integrales aprobados, sin omisiones; tiempo de `process` entre 68.84 y 910.48 s, pico RSS Rust entre 17.73 y 130.30 MiB. El binario Linux Ubuntu 24.04 usado en esta medición tiene SHA-256 `6a8d9c74a93822385b0cf6f2b2efb1769674cdce0cf92566d71189205b11cb76`; el JSON registra este hash y todas las métricas por escenario. El artefacto de GitHub Actions se construye por separado y se verifica con el `kpdm-etl.sha256` incluido en su ZIP.

## 3. Impacto de la optimización de memoria (`f0352a8`)

- `TELEFONOS` 232k filas: **`109.98 MB` -> `62.57 MB`** (-43% RSS)
- `TELEFONOS` 500k filas: **`215.33 MB` -> `120.25 MB`** (-44% RSS)
- `DIRECCIONES` / `SBS_DETALLE` / `LABORAL_ESSALUD` 232k filas: **`87 MB` -> `57.6 MB`** (-34% RSS)
- `DIRECCIONES` / `SBS_DETALLE` / `LABORAL_ESSALUD` 500k filas: **`169 MB` -> `110.4 MB`** (-35% RSS)

## 4. Referencia productiva real VPS (2 GB RAM, 1 vCPU)

- `PERSONAS` batch `#55` (232,351 filas XLSX, 20.68 MB): **136 s** end-to-end (Bronze + Silver + Gold + Control), pico del servicio ETL **`114.73 MiB`**, memoria libre tras carga **`867 MiB`**.
- Ningún timeout HTTP 504: todos los análisis pesados corren de forma 100% asíncrona en `kpdm-etl.service`.
