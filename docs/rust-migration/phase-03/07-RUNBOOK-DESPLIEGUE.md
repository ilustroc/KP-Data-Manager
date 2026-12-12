# Runbook de Despliegue en Producción — KP-Data-Manager V2 Fase 03 (`kpdm-etl v0.2.0`)

> **Entorno objetivo verificado:** DigitalOcean VPS · Ubuntu 24.04.5 LTS x86_64 · 1 vCPU · 1.9 GiB RAM · 2 GiB Swap · MySQL 8.0.46 · PHP 8.3.6 (`/usr/bin/php`) · Composer 2.7.1 (`/usr/bin/composer`) · Node 22.23.3 (`/usr/bin/node`, `/usr/bin/npm`) · Proyecto `/var/www/kp-data-manager` · Usuario despliegue/worker `kpdeploy` · PHP-FPM `kpdmweb` · Grupo `kpdm-imports` · Binario `/usr/local/bin/kpdm-etl`.

## 1. Preflight (solo lectura)

```bash
# 1.1 Estado Git, rutas, servicios y espacio en disco (mínimo 5 GB libres para respaldos)
sudo -u kpdeploy git -C /var/www/kp-data-manager status --short
sudo -u kpdeploy git -C /var/www/kp-data-manager rev-parse HEAD
systemctl is-active nginx php8.3-fpm mysql kpdm-etl.service
df -h / /var/www/kp-data-manager /var/backups
free -h

# 1.2 Verificar batches, jobs en cola y previews activos o LISTO pendientes de confirmación
mysql -u root -p -e "
  SELECT batch_id, dataset_code, estado, etl_engine FROM kp_control.import_batch
  WHERE estado IN ('RECIBIDO','PENDIENTE','PROCESANDO');
  SELECT COUNT(*) AS jobs_pendientes FROM kp_control.jobs;
  SELECT token, dataset_code, status, expires_at FROM kp_control.search_import_previews
  WHERE status IN ('PENDIENTE','PROCESANDO','LISTO','CONFIRMANDO') AND expires_at > UTC_TIMESTAMP();
"

# 1.3 Índices requeridos por la validación de cobertura SEARCH
mysql -u root -p -e "
  SELECT TABLE_NAME, INDEX_NAME, GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX) AS columnas
  FROM information_schema.STATISTICS
  WHERE TABLE_SCHEMA = 'kp_silver' AND (TABLE_NAME, INDEX_NAME) IN (
    ('search_familiares', 'idx_search_familiares_document_batch'),
    ('search_vehiculos', 'idx_search_vehiculos_document_batch'),
    ('search_propiedades', 'idx_search_propiedades_document_batch'),
    ('search_sbs_resumen', 'idx_sbs_summary_document'),
    ('search_sbs_detalle', 'idx_sbs_detail_document_period'),
    ('search_laboral_essalud', 'idx_essalud_document_period')
  )
  GROUP BY TABLE_NAME, INDEX_NAME ORDER BY TABLE_NAME;
"
```

> **Criterio de parada:**
> - Si hay batches en `RECIBIDO`/`PENDIENTE`/`PROCESANDO` o `jobs_pendientes > 0`: esperar a que finalicen.
> - Si existen previews en estado `LISTO` o `CONFIRMANDO`: esperar a que la confirmación concluya o a que el claim abandonado se reconcilie; no borrar su archivo durante el registro.
> - La consulta de índices debe devolver seis filas y cada índice debe comenzar por `documento`. Si falta uno, detener el despliegue y revisar el esquema antes de habilitar el flag correspondiente.
> - Para cargas de 1,000,000 filas, comprobar además espacio para archivo temporal y tablespaces: el benchmark aislado midió hasta 2,319.34 MiB de crecimiento InnoDB para un batch SBS_DETALLE, sin incluir respaldos ni el archivo de entrada.

## 2. Respaldos privados comprimidos y verificación SHA-256

```bash
TS=$(date -u +%Y%m%d_%H%M%S)
BACKUP_DIR="/var/backups/kpdm-phase03-$TS"
sudo install -d -o root -g root -m 0700 "$BACKUP_DIR"

# 2.1 Respaldo privado de configuración y binario v0.1.0 (permisos restringidos 0600/0700)
sudo cp -a /var/www/kp-data-manager/.env "$BACKUP_DIR/laravel.env"
sudo cp -a /var/www/kp-data-manager/etl/.env "$BACKUP_DIR/etl.env"
sudo cp -a /usr/local/bin/kpdm-etl "$BACKUP_DIR/kpdm-etl.v0.1.0"
sudo chmod 0600 "$BACKUP_DIR/laravel.env" "$BACKUP_DIR/etl.env"

# 2.2 Conteos de referencia de las 10 tablas Gold
mysql -u root -p -e "
  SELECT 'PERSONAS' ds, COUNT(*) n FROM kp_gold.search_person_index UNION ALL
  SELECT 'TELEFONOS', COUNT(*) FROM kp_gold.search_telefonos UNION ALL
  SELECT 'CORREOS', COUNT(*) FROM kp_gold.search_correos UNION ALL
  SELECT 'DIRECCIONES', COUNT(*) FROM kp_gold.search_direcciones UNION ALL
  SELECT 'FAMILIA', COUNT(*) FROM kp_gold.search_familiares UNION ALL
  SELECT 'VEHICULOS', COUNT(*) FROM kp_gold.search_vehiculos UNION ALL
  SELECT 'PROPIEDADES', COUNT(*) FROM kp_gold.search_propiedades UNION ALL
  SELECT 'SBS_RESUMEN', COUNT(*) FROM kp_gold.search_sbs_resumen UNION ALL
  SELECT 'SBS_DETALLE', COUNT(*) FROM kp_gold.search_sbs_detalle UNION ALL
  SELECT 'LABORAL_ESSALUD', COUNT(*) FROM kp_gold.search_laboral_essalud;
" | sudo tee "$BACKUP_DIR/gold_counts_before.txt"

# 2.3 Respaldo comprimido de kp_control, las 10 tablas Gold, Silver y Bronze SEARCH necesarios para recuperación
mysqldump -u root -p --single-transaction --routines --triggers kp_control \
  | gzip -c | sudo tee "$BACKUP_DIR/kp_control.sql.gz" > /dev/null

mysqldump -u root -p --single-transaction kp_gold \
  search_person_index search_telefonos search_correos search_direcciones search_familiares \
  search_vehiculos search_propiedades search_sbs_resumen search_sbs_detalle search_laboral_essalud \
  | gzip -c | sudo tee "$BACKUP_DIR/kp_gold_search_10.sql.gz" > /dev/null

mysqldump -u root -p --single-transaction kp_silver \
  search_personas search_telefonos search_correos search_direcciones search_familiares \
  search_vehiculos search_propiedades search_sbs_resumen search_sbs_detalle search_laboral_essalud \
  | gzip -c | sudo tee "$BACKUP_DIR/kp_silver_search_10.sql.gz" > /dev/null

mysqldump -u root -p --single-transaction kp_bronze search_raw_row \
  | gzip -c | sudo tee "$BACKUP_DIR/kp_bronze_search_raw.sql.gz" > /dev/null

# 2.4 Manifiesto SHA-256 de todos los respaldos y verificación de integridad
(cd "$BACKUP_DIR" && sudo sha256sum kpdm-etl.v0.1.0 kp_control.sql.gz kp_gold_search_10.sql.gz kp_silver_search_10.sql.gz kp_bronze_search_raw.sql.gz | sudo tee backups.sha256)
(cd "$BACKUP_DIR" && sudo sha256sum --strict -c backups.sha256)
```

## 3. Modo mantenimiento y detención controlada del worker

```bash
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan down --retry=60
sudo systemctl stop kpdm-etl.service
```

## 4. Actualización Git fast-forward, dependencias PHP y compilación de assets

```bash
sudo -u kpdeploy git -C /var/www/kp-data-manager fetch origin master
sudo -u kpdeploy git -C /var/www/kp-data-manager merge --ff-only origin/master
sudo -u kpdeploy /usr/bin/composer install --working-dir=/var/www/kp-data-manager --no-dev --optimize-autoloader --no-interaction
sudo -u kpdeploy bash -lc 'cd /var/www/kp-data-manager && /usr/bin/npm ci && /usr/bin/npm run build'
```

## 5. Instalación estricta del binario Linux `kpdm-etl v0.2.0` (`root:kpdm-imports 0750`)

```bash
# Copiar el artefacto descargado de GitHub Actions (`kpdm-etl` y `kpdm-etl.sha256`) a /tmp/kpdm-v0.2.0/
cd /tmp/kpdm-v0.2.0
sha256sum --strict -c kpdm-etl.sha256
sudo install -o root -g kpdm-imports -m 0750 kpdm-etl /usr/local/bin/kpdm-etl
ls -la /usr/local/bin/kpdm-etl
sudo -u kpdeploy /usr/local/bin/kpdm-etl version
```

Confirmar que:
- Propietario/grupo/modo exactos: `-rwxr-x--- root kpdm-imports`.
- `version` devuelve `"0.2.0"` y los 10 datasets en `supported_datasets`.

## 6. Migraciones SQL `066` y `067` mediante cuenta administrativa (sin ampliar privilegios de Laravel)

> `kp_data_manager_app`@`127.0.0.1` no posee permisos `DDL` ni `INSERT` sobre `kp_control.migrations`. No conceder privilegios generales.

```bash
# 6.1 Aplicar SQL aditivo 066
mysql -u root -p < /var/www/kp-data-manager/database/sql/066_extend_search_import_previews_analysis.sql

# 6.1b Aplicar SQL aditivo 067 tras verificar que 066 terminó correctamente
mysql -u root -p < /var/www/kp-data-manager/database/sql/067_add_registered_batch_to_search_import_previews.sql

# 6.2 Verificación exacta de las 7 nuevas columnas
mysql -u root -p -e "
  SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT
  FROM information_schema.COLUMNS
  WHERE TABLE_SCHEMA = 'kp_control' AND TABLE_NAME = 'search_import_previews'
    AND COLUMN_NAME IN ('analysis_generation','mapping_json','analysis_json','analysis_mapping_hash','analysis_identity','errors_csv_path','registered_batch_id')
  ORDER BY ORDINAL_POSITION;
"

# 6.3 Registro administrativo idempotente en kp_control.migrations
mysql -u root -p -e "
  INSERT INTO kp_control.migrations (migration, batch)
  SELECT '2026_12_11_000003_add_analysis_columns_to_search_import_previews_table', COALESCE(MAX(batch), 0) + 1
  FROM kp_control.migrations
  WHERE NOT EXISTS (
    SELECT 1 FROM kp_control.migrations
    WHERE migration = '2026_12_11_000003_add_analysis_columns_to_search_import_previews_table'
  );
"

# 6.4 Verificar permisos efectivos (sin ampliar DDL ni migrations)
mysql -u root -p -e "SHOW GRANTS FOR 'kp_data_manager_app'@'127.0.0.1';"
```

Registrar administrativamente la migración `067` después de verificar la columna y su índice único:

```bash
mysql -u root -p -e "
  INSERT INTO kp_control.migrations (migration, batch)
  SELECT '2026_12_11_204339_add_registered_batch_to_search_import_previews_table', COALESCE(MAX(batch), 0) + 1
  FROM kp_control.migrations
  WHERE NOT EXISTS (
    SELECT 1 FROM kp_control.migrations
    WHERE migration = '2026_12_11_204339_add_registered_batch_to_search_import_previews_table'
  );
"
```

No ejecutar la migración Laravel con la cuenta de aplicación sin privilegio DDL.

### Reconciliación de confirmaciones interrumpidas

```sql
SELECT token, user_id, status, analysis_generation, registered_batch_id, updated_at
FROM kp_control.search_import_previews
WHERE status = 'CONFIRMANDO' AND updated_at < UTC_TIMESTAMP() - INTERVAL 5 MINUTE;

SELECT p.token, p.user_id, p.registered_batch_id, b.estado
FROM kp_control.search_import_previews p
JOIN kp_control.import_batch b ON b.batch_id = p.registered_batch_id
WHERE p.status = 'CONFIRMADO' AND b.estado = 'PENDIENTE';
```

La consulta normal del preview reconcilia claims `CONFIRMANDO` antiguos sin batch registrado. Una confirmación repetida por el propietario reintenta el despacho de un batch ya registrado y pendiente. No modificar estados manualmente ni borrar archivos de un preview `CONFIRMANDO`.

## 7. Health check, cachés seguras y activación individual de flags

> **Importante:** Evitar `artisan optimize:clear` si existen archivos de caché creados por `kpdmweb` sobre los cuales `kpdeploy` no tiene permiso de borrado. Regenerar únicamente `config:cache`, `route:cache` y `view:cache` de forma controlada.

```bash
# 7.1 Health check ETL con usuario kpdeploy y etl/.env real
sudo -u kpdeploy /usr/local/bin/kpdm-etl health --env-file /var/www/kp-data-manager/etl/.env

# 7.2 Configurar feature flags en /var/www/kp-data-manager/.env
# Mantener ETL_RUST_PERSONAS_ENABLED=true y habilitar individualmente los datasets aprobados:
# ETL_RUST_TELEFONOS_ENABLED=true
# ETL_RUST_CORREOS_ENABLED=true
# ETL_RUST_DIRECCIONES_ENABLED=true
# ETL_RUST_FAMILIA_ENABLED=true
# ETL_RUST_VEHICULOS_ENABLED=true
# ETL_RUST_PROPIEDADES_ENABLED=true
# ETL_RUST_SBS_RESUMEN_ENABLED=true
# ETL_RUST_SBS_DETALLE_ENABLED=true
# ETL_RUST_LABORAL_ESSALUD_ENABLED=true

# 7.3 Regenerar cachés Laravel, iniciar worker y reactivar aplicación
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan config:cache
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan route:cache
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan view:cache
sudo systemctl start kpdm-etl.service
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan up
```

## 8. Verificación post-despliegue (sin publicar datos sintéticos en Gold de producción)

1. Confirmar servicios activos: `systemctl is-active nginx php8.3-fpm mysql kpdm-etl.service` y HTTP `200` en `/login`.
2. Validar preview asíncrono y cancelación limpia (sin confirmar publicación en Gold) o utilizar únicamente la primera carga real autorizada de cada dataset. **Nunca publicar registros sintéticos en las tablas `kp_gold.*` de producción.**
3. Verificar consultas en KP-Search y monitorear `free -h`, `df -h` y `journalctl -u kpdm-etl.service -n 50`.
