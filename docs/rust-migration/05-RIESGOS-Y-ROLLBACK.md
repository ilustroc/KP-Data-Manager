# Riesgos, Mitigaciones y Plan de Rollback

## 1. Matriz de riesgos

| ID | Riesgo | Impacto | Mitigación |
|---|---|---|---|
| R1 | Consumo excesivo de RAM al leer XLSX grandes en VPS de 2 GB | OOM kill del worker o MySQL | Lector XLSX streaming (`zip` + `quick-xml`) con early-stop en preview y chunks fijos (`insert_batch_size`); medición de RSS en benchmarks 50k–1M |
| R2 | Divergencia en `row_hash` o `record_hash` respecto a Python | Ruptura de paridad / auditoría | Pruebas de paridad automatizadas comparando SHA-256 byte-a-byte entre Python y Rust con fixtures sintéticos (fechas, ceros, Unicode, NULL, decimales) |
| R3 | Pérdida de confirmación tras `COMMIT` o doble publicación en reintento | Inconsistencia Gold o duplicación | Advisory lock `kpdm:search:<hash>` en la misma sesión, estado atómico `COMPLETADO` dentro de la misma transacción, prohibición de fallback automático a Python |
| R4 | Archivo XLSX malicioso (zip bomb / XML expandido) | Agotamiento de disco o memoria | Límites estrictos de tamaño descomprimido por entrada y ratio de descompresión en el lector XLSX Rust |
| R5 | Exposición de PII en logs o previews de otros usuarios | Incidente de seguridad | Diagnósticos JSON sanitizados sin valores de filas; ownership estricto por `user_id` y expiración en `search_import_previews` |
| R6 | Incompatibilidad de glibc en binario Linux para Ubuntu 24.04 | Falla al arrancar `kpdm-etl` en producción | Compilación release en CI sobre `ubuntu-24.04` con verificación de `ldd` y publicación de `SHA256SUMS` |

## 2. Estrategia de Rollback (PERSONAS Rust → Python)

1. **Sin pérdida de datos:** Los esquemas físicos de Bronze (`search_raw_row`), Silver (`search_personas`) y Gold (`search_person_index`) son 100% idénticos entre Rust y Python.
2. **Rollback inmediato de nuevos batches:**
   - Cambiar `ETL_RUST_PERSONAS_ENABLED=false` en `.env` de producción.
   - Ejecutar `php artisan config:cache` y reiniciar `kpdm-etl.service`.
   - Todas las nuevas cargas de `PERSONAS` volverán al flujo Python existente.
3. **Batches ya confirmados (`COMPLETADO`):** No requieren reprocesamiento ni reversión.
4. **Batches en `PROCESANDO` o `ERROR` iniciados por Rust:**
   - No re-ejecutar automáticamente con Python.
   - Evaluar estado real en `kp_control.import_batch`, `kp_bronze`, `kp_silver` e `import_scope_document`; si Bronze/Silver/Scope están completos y `rows_invalid = 0`, usar `kpdm-etl recover-publish --batch-id <ID>` o marcar `ERROR` y crear una nueva carga.
5. **Tabla `search_import_previews`:** No es destructiva ni afecta ninguna tabla existente; puede permanecer inactiva si se desactiva la feature flag.
