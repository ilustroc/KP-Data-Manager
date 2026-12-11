# Plan de Migración Progresiva ETL Python → Rust

## Alcance de esta entrega (V2 — Fases 00, 01 y 02)

| Fase | Objetivo | Puerta de calidad |
|---|---|---|
| **Fase 00** | Auditoría, inventario de contratos, arquitectura V2, ADRs y línea base | Documentación en `docs/rust-migration/`, baseline tests en verde, worktree aislado limpio |
| **Fase 01** | Motor Rust `etl-rust/` (`kpdm-etl`): CLI, lectores CSV/XLSX streaming, normalizadores, hashing SHA-256, capa MySQL 8.0, observabilidad | `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --locked`, `cargo build --release --locked` |
| **Fase 02** | Migración completa de `PERSONAS`: pipeline Bronze/Silver/Gold/Recovery, preview asíncrono en Laravel + UI polling, selector de motor con feature flag, pruebas de paridad Python vs. Rust, benchmarks y CI/CD | Paridad 100% en MySQL 8.0.46, benchmarks 50k/232k/500k/1M documentados, PHPUnit + pytest + cargo test en verde, Draft PR |

## Fases futuras (fuera de esta entrega)

- **Fase 03:** Migración de `TELEFONOS` (incluyendo modo `UPSERT` y matcher de operadores).
- **Fase 04:** Migración de datasets asociados (`CORREOS`, `DIRECCIONES`, `FAMILIA`, `VEHICULOS`, `PROPIEDADES`).
- **Fase 05:** Migración de datasets financieros (`SBS_RESUMEN`, `SBS_DETALLE`, `LABORAL_ESSALUD`).
- **Fase 06:** Migración de `PAGOS`, `CARTERAS` (BBVA, Caja Arequipa, Compartamos, Confianza, Wandoo) y `ASIGNACIONES`.
- **Fase 07:** Retiro definitivo del entorno Python ETL en producción.
