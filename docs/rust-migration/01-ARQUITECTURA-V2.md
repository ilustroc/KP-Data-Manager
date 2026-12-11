# Arquitectura KP-Data-Manager V2 (Laravel + Rust ETL + MySQL 8.0)

## 1. Visión general

KP-Data-Manager V2 mantiene Laravel (PHP 8.3, Blade, Tailwind CSS) como plano de control, autenticación, autorización y UI administrativa, e introduce un motor ETL nativo en Rust (`etl-rust/`, binario `kpdm-etl`) que reemplaza progresivamente al motor Python empezando por el dataset `PERSONAS`.

```text
Navegador (manager.ilustroc.com)
   │ HTTPS, CSRF, Sesión, Policies
   ▼
Nginx ──► PHP-FPM 8.3 (Laravel)
   │        │
   │        ├── storage/app/private/imports (archivos privados)
   │        ├── kp_control (import_batch, search_import_previews, mapping, scope, errors)
   │        └── Cola `etl` (database queue)
   │               │
   ▼               ▼
Polling HTTP    Laravel Queue Worker (kpdm-etl.service)
(estado)           │
                   ├── GenerateSearchPreview ──► kpdm-etl preview (Rust, early-stop 20 filas)
                   └── ProcessImportBatch ─────► Selector de motor por dataset
                                                    ├── PERSONAS (flag ON) ──► kpdm-etl process / recover-publish (Rust)
                                                    └── Resto datasets ──────► python -m src.worker (Python)
                                                                                  │
                                                                                  ▼
                                                                      MySQL 8.0.46 (Bronze / Silver / Gold / Control)
```

## 2. Principios de diseño para VPS de 2 GB RAM

1. **Cero procesamiento pesado en requests HTTP:** `POST /cargas/search/preview` para `PERSONAS` solo valida metadata/tamaño, guarda el archivo en disco privado, registra el preview en estado `PENDIENTE`, encola `GenerateSearchPreview` y responde en <200 ms.
2. **Lectura streaming con parada temprana (preview) y por bloques (process):**
   - `kpdm-etl preview` lee encabezados y se detiene al recolectar hasta 20 filas no vacías (o el límite configurado).
   - Para XLSX, el lector streaming ZIP + XML (`quick-xml` + `zip`) lee `xl/worksheets/sheet1.xml` en flujo y solo carga los shared strings referenciados o en streaming acotado, evitando materializar el workbook entero en RAM.
3. **Concurrencia controlada:** 1 trabajo ETL activo por worker en producción, bloques configurables (`ETL_INSERT_BATCH_SIZE`, default 5,000), memoria objetivo 128–256 MB RSS.
4. **Cero PII en logs:** `stdout`/`stderr` solo emiten JSON estructurado versionado con métricas, contadores y códigos de diagnóstico sanitizados.

## 3. Registros de Decisiones Arquitectónicas (ADR)

### ADR-001: Binario nativo Rust `kpdm-etl` invocado por subproceso desde Laravel
- **Contexto:** Laravel ya orquesta Python mediante `EtlProcessRunner` y `ProcessImportBatch` sobre la cola `etl`.
- **Decisión:** Mantener el patrón de subproceso supervisado por el worker de cola existente, sin introducir microservicios HTTP, Redis ni brokers adicionales.
- **Consecuencias:** Menor consumo de RAM en el VPS de 2 GB, despliegue simple de un único binario Linux `x86_64`, compatibilidad directa con `kpdm-etl.service` y rollback inmediato por configuración.

### ADR-002: Preview asíncrono persistido en `kp_control.search_import_previews`
- **Contexto:** El preview actual guardaba el estado en sesión PHP tras leer sincrónicamente todo el archivo en el request HTTP, causando `504 Gateway Time-out` con 232k filas.
- **Decisión:** Persistir las solicitudes de preview asíncrono de `PERSONAS` en una tabla de Control (`search_import_previews`) con `token` UUID, `user_id`, estado (`PENDIENTE`, `PROCESANDO`, `LISTO`, `ERROR`, `CANCELADO`, `CONFIRMADO`), expiración (`expires_at`), encabezados/muestra JSON y diagnóstico seguro. El polling valida ownership por `user_id` y expiración.
- **Consecuencias:** Elimina completamente el 504, permite cancelar previews pendientes, limpia archivos temporales al expirar/cancelar y evita doble lectura al confirmar.

### ADR-003: Lector XLSX streaming basado en `zip` + `quick-xml` (evaluado frente a `calamine`)
- **Contexto:** `calamine` carga la hoja completa en memoria (`Range<Data>`) al abrir/leer `worksheet_range`, lo que en archivos XLSX de 500k–1M filas puede superar el presupuesto de 128–256 MB en un VPS de 2 GB.
- **Decisión:** Implementar un lector XLSX streaming propio sobre `zip` + `quick-xml` con límites de descompresión (protección anti zip-bomb), soporte de `sharedStrings.xml`, `inlineStr`, estilos de fecha/ceros (`styles.xml`), épocas 1900 y 1904 (`workbook.xml`), y parada temprana real en `preview`. Se conserva `calamine` opcional o se documenta la comparación de memoria en benchmarks.
- **Consecuencias:** Memoria constante en lectura de filas, preview de 232k filas en milisegundos/pocos segundos (early-stop tras 20 filas) y control total sobre formatos Excel (`00000000`, fechas seriales).

### ADR-004: Selección explícita de motor por dataset con persistencia por batch
- **Contexto:** Durante la coexistencia Rust + Python, un batch iniciado con Rust nunca debe reintentarse o recuperarse automáticamente con Python (y viceversa).
- **Decisión:** Configurar `ETL_RUST_PERSONAS_ENABLED=false` (feature flag) y registrar el motor seleccionado al crear el batch (`etl_engine` opcional/configurado por dataset). `EtlProcessRunner` resuelve el ejecutable según el motor del batch; el fallback automático a Python ante un fallo de Rust queda prohibido.
- **Consecuencias:** Aislamiento total entre datasets, rollback limpio vía variable de entorno para nuevos batches y recuperación consistente (`recover-publish`) para batches en curso.

### ADR-005: MySQL 8.0.46 como único motor objetivo
- **Contexto:** MySQL 5.7 está retirado en producción.
- **Decisión:** Todas las pruebas de integración, CI/CD, migraciones nuevas y SQL del motor Rust se validan exclusivamente contra MySQL 8.0.46.
