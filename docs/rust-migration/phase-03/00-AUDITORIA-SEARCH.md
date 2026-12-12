# Fase 03.0 — Auditoría Integral de Datasets SEARCH y Línea Base Productiva (Fase 02)

## 1. Línea base productiva confirmada (Fase 02 — PERSONAS en Rust v0.1.0)

> Esta sección registra evidencia real de producción (distinta de benchmarks sintéticos). No se realizó acceso adicional a producción en Fase 03.

- **Fecha:** 2026-12-11
- **Commit desplegado:** `1d155503fcc2358ccf9647a805e56f1ef27443da` (PR #9 MERGED)
- **Batch:** `#55` · **Motor confirmado en MySQL:** `rust` (`kpdm-etl v0.1.0`)
- **Archivo:** `PERSONAS_DICIEMBRE_LIMPIO.xlsx` (20.68 MB) · **Modo:** `SCOPE_REPLACE`
- **Infraestructura:** DigitalOcean VPS · Ubuntu 24.04.5 LTS x86_64 · 1 vCPU · 1.9 GiB RAM · 2 GiB Swap · MySQL 8.0.46 · PHP 8.3.6 · Node 22.23.3 · Composer 2.7.1

| Indicador | Resultado productivo real |
|---|---|
| Filas archivo / Bronze / Silver / Gold batch / Scope | `232,351` / `232,351` / `232,351` / `232,351` / `232,351` |
| Errores / Silver sin correspondencia Gold | `0` / `0` |
| Duración total (registro -> COMPLETADO) | `136 s` |
| Preview inicial del lector Rust | `0.002562 s` |
| Total Gold antes -> después (neto) | `69,558` -> `251,797` (`+182,239`) |
| Registros previos conservados en Gold | `19,446` |
| Cobertura batch: padre / madre / nacimiento | `225,046` / `226,245` / `232,351` |
| Pico de memoria del servicio `kpdm-etl.service` | `114.73 MiB` |
| Memoria disponible tras la carga | `867 MiB` |
| Disco libre tras la carga | `23 GB` |
| Estado de servicios (`nginx`, `php8.3-fpm`, `mysql`, `kpdm-etl`) | Activos (HTTP login `200`, jobs pendientes `0`) |

## 2. Inventario auditado de los 10 datasets SEARCH

| Dataset | Fuente oficial | Perfil | Modos permitidos | Preview completo | Deduplicación en batch | Conflictos en batch |
|---|---|---|---|---|---|---|
| `PERSONAS` | `BASE_PERSONAS` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | No (muestra 20) | Error por `documento` | No |
| `TELEFONOS` | `BASE_TELEFONOS` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE`, `UPSERT` | Sí | Error `DUPLICATE_DOCUMENT_PHONE` por `(documento, telefono)` | No |
| `CORREOS` | `BASE_CORREOS` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | Sí | Skip silencioso por `record_hash` | No |
| `DIRECCIONES` | `BASE_DIRECCIONES` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | Sí | Skip silencioso por `record_hash` | No (`EMPTY_ADDRESS` entra a scope sin Silver) |
| `FAMILIA` | `BASE_FAMILIA` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | No (muestra 20) | Sin deduplicación (1:1 por `source_row_number`) | No |
| `VEHICULOS` | `BASE_VEHICULOS` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | Sí | Skip silencioso por `record_hash` | Error `VEHICLE_PLATE_CONFLICT` por `(documento, placa)` |
| `PROPIEDADES` | `BASE_SUNARP` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | Sí | Skip silencioso por `record_hash` | Error `PROPERTY_CONFLICT` por `(documento, partida_registral)` |
| `SBS_RESUMEN` | `BASE_SBS` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | Sí | Skip silencioso por `record_hash` | Error `SBS_SUMMARY_CONFLICT` por `(documento, fecha_reporte_sbs, cod_sbs)` |
| `SBS_DETALLE` | `BASE_SBS_DETALLE` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | Sí | Skip silencioso por `record_hash` | No (recuperación de columnas desplazadas + bloqueo ambiguo) |
| `LABORAL_ESSALUD` | `BASE_ESSALUD` | v1 | `FULL_REPLACE`, `SCOPE_REPLACE` | Sí | Skip silencioso por `record_hash` | No |

## 3. Hallazgos críticos de paridad preservados

1. **Encabezado histórico `CALIFICACION_PERDIDAD`** en `SBS_RESUMEN`: conservado exactamente sin corrección unilateral.
2. **Predicados de integridad Silver↔Scope con conversión de collation** en `SBS_DETALLE` y `LABORAL_ESSALUD` (`055`/`058`): `CONVERT(silver.documento USING utf8mb4) COLLATE utf8mb4_unicode_ci` y `CONVERT(scope.documento USING ascii) COLLATE ascii_bin` preservados exactamente para aprovechar índices compuestos `(batch_id, documento)`.
3. **Semántica de filas vacías en `DIRECCIONES`**: único dataset con `allows_scope_without_silver = true`; una fila con `documento` válido y los 4 campos de dirección vacíos no crea registro Silver pero sí entra en `import_scope_document` (en `SCOPE_REPLACE` limpia direcciones previas en Gold).
4. **Semántica `UPSERT` en `TELEFONOS`**: exclusiva de `TELEFONOS` / `BASE_TELEFONOS` (`allows_upsert = 1`), ejecuta `INSERT ... ON DUPLICATE KEY UPDATE` sin `DELETE`, preservando teléfonos de batches previos fuera del archivo.
5. **Módulos fuera de alcance**: `PAGOS`, `CARTERAS` (BBVA, Caja Arequipa, Compartamos, Confianza, Wandoo) y `ASIGNACIONES` permanecen íntegramente en Python.
