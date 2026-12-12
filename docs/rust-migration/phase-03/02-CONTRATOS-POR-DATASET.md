# Contratos Oficiales por Dataset SEARCH (v1)

## 1. PERSONAS (`BASE_PERSONAS`)
- **Encabezados (10):** `DOCUMENTO`, `PATERNO`, `MATERNO`, `NOMBRES`, `NACIMIENTO`, `DIRECCION`, `SEXO`, `ESTADO CIVIL`, `PADRE`, `MADRE`
- **Tablas:** `kp_silver.search_personas` -> `kp_gold.search_person_index`
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Muestra (20 filas)

## 2. TELEFONOS (`BASE_TELEFONOS`)
- **Encabezados (4):** `DOCUMENTO`, `TELEFONO`, `OPERADOR`, `FECHA DATA`
- **Tablas:** `kp_silver.search_telefonos` -> `kp_gold.search_telefonos` (`PK (documento, telefono)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE`, `UPSERT` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** `^9[0-9]{8}$`, rechazo de dígitos repetidos y `900000000`/`911111111`; 13 operadores canónicos con precedencia de nombres largos (`FLASH MOBILE`, `GUINEA MOBILE`); duplicado `(documento, telefono)` genera error `DUPLICATE_DOCUMENT_PHONE`.

## 3. CORREOS (`BASE_CORREOS`)
- **Encabezados (2):** `DOCUMENTO`, `CORREO_ORIGINAL`
- **Tablas:** `kp_silver.search_correos` -> `kp_gold.search_correos` (`PK (documento, correo)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** `correo = lower(correo_original)`, bloqueo `sincorreo@sincorreo.com`, duplicados exactos por `record_hash` omitidos silenciosamente.

## 4. DIRECCIONES (`BASE_DIRECCIONES`)
- **Encabezados (6):** `DOCUMENTO`, `DIRECCION`, `DEPARTAMENTO`, `PROVINCIA`, `DISTRITO`, `DATA PROCEDENCIA`
- **Tablas:** `kp_silver.search_direcciones` -> `kp_gold.search_direcciones` (`UK (documento, record_hash)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** `procedencia_anio` extraído de la primera secuencia aislada de 4 dígitos; filas con los 4 campos geográficos vacíos emiten `EMPTY_ADDRESS`, no escriben Silver pero sí entran a `import_scope_document` (`allows_scope_without_silver = true`).

## 5. FAMILIA (`BASE_FAMILIA`)
- **Encabezados (7):** `DOCUMENTO`, `DOCUMENTO FAM.`, `PATERNO FAM.`, `MATERNO FAM.`, `NOMBRES FAM.`, `NACIMIENTO FAM.`, `TIPO FAM.`
- **Tablas:** `kp_silver.search_familiares` -> `kp_gold.search_familiares` (`UK (source_code, batch_id, source_row_number)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Muestra (20 filas)
- **Reglas clave:** `documento` obligatorio (`DOCUMENT_REQUIRED`, sin regex de 8 dígitos); sin deduplicación; conserva texto fuente sin colapsar espacios.

## 6. VEHICULOS (`BASE_VEHICULOS`)
- **Encabezados (8):** `DOCUMENTO`, `NOMBRE COMPLETO`, `CLASE`, `COMPRA`, `FABRICACION`, `MARCA`, `PLACA`, `# TRANSFERENCIA`
- **Tablas:** `kp_silver.search_vehiculos` -> `kp_gold.search_vehiculos` (`UK (documento, record_hash)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** `placa = upper(placa_original)`; años `1900..=2100`; conflicto `VEHICLE_PLATE_CONFLICT` cuando `(documento, placa)` difiere en atributos.

## 7. PROPIEDADES (`BASE_SUNARP`)
- **Encabezados (4):** `DOCUMENTO`, `PARTIDA_REGISTRAL`, `ZONA_REGISTRAL`, `OFICINA`
- **Tablas:** `kp_silver.search_propiedades` -> `kp_gold.search_propiedades` (`UK (documento, record_hash)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** `partida_registral` texto obligatorio (ceros iniciales preservados, uppercase, máx. 100); conflicto `PROPERTY_CONFLICT` por `(documento, partida_registral)`.

## 8. SBS_RESUMEN (`BASE_SBS`)
- **Encabezados (9):** `COD_SBS`, `FECHA_REPORTE_SBS`, `DOCUMENTO`, `CANTIDAD_EMPRESAS`, `CALIFICACION_NORMAL`, `CALIFICACION_CPP`, `CALIFICACION_DEFICIENTE`, `CALIFICACION_DUDOSO`, `CALIFICACION_PERDIDAD`
- **Tablas:** `kp_silver.search_sbs_resumen` -> `kp_gold.search_sbs_resumen` (`PK (documento, fecha_reporte_sbs, cod_sbs)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** `DECIMAL(7,4)` exacto sin flotantes; suma de las 5 calificaciones en `[99.50, 100.50]` cuando las 5 están presentes; conflicto `SBS_SUMMARY_CONFLICT`.

## 9. SBS_DETALLE (`BASE_SBS_DETALLE`)
- **Encabezados (8):** `FECHA_REPORTE_SBS`, `DOCUMENTO`, `COD_SBS`, `ENTIDAD`, `TIPO_CREDITO`, `CONDICION`, `MONTO`, `DIAS_ATRASO`
- **Tablas:** `kp_silver.search_sbs_detalle` -> `kp_gold.search_sbs_detalle` (`UK (documento, record_hash)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** Catálogo `NOR|CPP|DEF|DUD|PER`; recuperación determinística de columnas desplazadas (`SBS_DETAIL_SHIFTED_COLUMNS_RECOVERED`) y bloqueo de desplazamientos ambiguos (`SBS_DETAIL_COLUMN_SHIFT_AMBIGUOUS`); predicados collation-safe con `idx_sbs_detail_batch_document`.

## 10. LABORAL_ESSALUD (`BASE_ESSALUD`)
- **Encabezados (6):** `DOCUMENTO`, `FECHA`, `RUC`, `NOMBRE EMPRESA`, `SUELDO`, `SITUACION`
- **Tablas:** `kp_silver.search_laboral_essalud` -> `kp_gold.search_laboral_essalud` (`UK (documento, record_hash)`)
- **Modos:** `FULL_REPLACE`, `SCOPE_REPLACE` · **Preview:** Análisis completo obligatorio
- **Reglas clave:** RUC 11 dígitos, período `YYYYMM`, sueldo `DECIMAL(18,2)` no negativo, situación uppercase; predicados collation-safe con `idx_essalud_batch_document`.
