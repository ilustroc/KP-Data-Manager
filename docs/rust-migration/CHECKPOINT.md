# CHECKPOINT — Migración ETL Python → Rust (V2)

- **Última actualización:** 2026-12-11
- **Worktree:** `C:\GitHub\KP-Data-Manager-Rust`
- **Rama:** `feature/rust-etl-personas-v2`
- **SHA inicial (`origin/master`):** `dd0670ddde8202683e5bffc9c5a18f68c5f65f7e`

## Estado de fases

| Fase | Estado | Resumen |
|---|---|---|
| Fase 00 — Auditoría y Arquitectura | **COMPLETADA** | Worktree aislado, auditoría completa, ADRs, contratos, baseline `pytest` (580 passed, 18 skipped) y PHPUnit PERSONAS/Runner (16 passed, 67 assertions) |
| Fase 01 — Motor ETL Rust (`etl-rust/`) | **COMPLETADA** | Binario `kpdm-etl` compilado en release, 0 warnings clippy, `fmt --check` OK, 6/6 unit tests OK, `Cargo.lock` versionado |
| Fase 02 — Migración PERSONAS + Preview asíncrono + Laravel | En curso | — |
| Pruebas de Paridad Python vs. Rust (MySQL 8.0.46) | Pendiente | — |
| Benchmarks (50k, 232k, 500k, 1M) | Pendiente | — |
| CI/CD, Runbooks y Draft PR | Pendiente | — |
