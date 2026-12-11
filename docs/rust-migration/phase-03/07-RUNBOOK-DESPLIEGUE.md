# Runbook de Despliegue en Producción — KP-Data-Manager V2 Fase 03 (`kpdm-etl v0.2.0`)

> **Entorno objetivo verificado:** DigitalOcean VPS · Ubuntu 24.04.5 LTS x86_64 · 1 vCPU · 1.9 GiB RAM · 2 GiB Swap · MySQL 8.0.46 · PHP 8.3.6 (`/usr/bin/php`) · Composer 2.7.1 (`/usr/bin/composer`) · Node 22.23.3 (`/usr/bin/node`) · Proyecto `/var/www/kp-data-manager` · Usuario despliegue/worker `kpdeploy` · PHP-FPM `kpdmweb` · Grupo `kpdm-imports` · Binario `/usr/local/bin/kpdm-etl`.

## 1. Preflight (solo lectura)

```bash
# 1.1 Estado Git, rutas y servicios
sudo -u kpdeploy git -C /var/www/kp-data-manager status --short
sudo -u kpdeploy git -C /var/www/kp-data-manager rev-parse HEAD
systemctl is-active nginx php8.3-fpm mysql kpdm-etl.service
df -h / /var/www/kp-data-manager
free -h

# 1.2 Verificar que NO existan batches ni previews activos
mysql -u root -p -e "
  SELECT batch_id, dataset_code, estado, etl_engine FROM kp_control.import_batch
  WHERE estado IN ('RECIBIDO','PENDIENTE','PROCESANDO');
  SELECT token, dataset_code, status, expires_at FROM kp_control.search_import_previews
  WHERE status IN ('PENDIENTE','PROCESANDO');
"
```

> **Detener si hay batches o previews activos.** Esperar a que finalicen antes de continuar.

## 2. Respaldos obligatorios

```bash
TS=$(date -u +%Y%m%d_%H%M%S)
mkdir -p /var/backups/kpdm-phase03-$TS

# 2.1 Respaldo de configuración y binario v0.1.0
cp -a /var/www/kp-data-manager/.env /var/backups/kpdm-phase03-$TS/laravel.env
cp -a /var/www/kp-data-manager/etl/.env /var/backups/kpdm-phase03-$TS/etl.env
cp -a /usr/local/bin/kpdm-etl /var/backups/kpdm-phase03-$TS/kpdm-etl.v0.1.0
sha256sum /var/backups/kpdm-phase03-$TS/kpdm-etl.v0.1.0 > /var/backups/kpdm-phase03-$TS/kpdm-etl.v0.1.0.sha256

# 2.2 Conteos de referencia Gold antes del despliegue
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
" > /var/backups/kpdm-phase03-$TS/gold_counts_before.txt

# 2.3 Respaldo lógico de kp_control (metadatos, batches, previews)
mysqldump -u root -p --single-transaction --routines --triggers kp_control \
  > /var/backups/kpdm-phase03-$TS/kp_control.sql
```

## 3. Modo mantenimiento y detención controlada del worker

```bash
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan down --retry=60
sudo systemctl stop kpdm-etl.service
```

## 4. Actualización de código (fast-forward controlado)

```bash
sudo -u kpdeploy git -C /var/www/kp-data-manager fetch origin master
sudo -u kpdeploy git -C /var/www/kp-data-manager merge --ff-only origin/master
sudo -u kpdeploy /usr/bin/composer install --working-dir=/var/www/kp-data-manager --no-dev --optimize-autoloader --no-interaction
```

## 5. Instalación del binario Linux `kpdm-etl v0.2.0` (verificación SHA-256 estricta)

```bash
# Copiar el artefacto descargado de GitHub Actions (`kpdm-etl` y `kpdm-etl.sha256`) a /tmp/kpdm-v0.2.0/
cd /tmp/kpdm-v0.2.0
sha256sum --strict -c kpdm-etl.sha256
sudo install -o root -g root -m 0755 kpdm-etl /usr/local/bin/kpdm-etl
/usr/local/bin/kpdm-etl version
```

Confirmar que `version` devuelve `"0.2.0"` y los 10 datasets en `supported_datasets`.

## 6. Migración aditiva autorizada (cuenta administrativa MySQL)

> **Incidente conocido de Fase 02:** `kp_data_manager_app`@`127.0.0.1` no tiene permiso `DDL` ni `INSERT` en `kp_control.migrations`. No ampliar privilegios de Laravel. Aplicar DDL con cuenta administrativa y registrar la migración explícitamente:

```bash
# 6.1 Verificar columnas actuales de search_import_previews
mysql -u root -p -e "SHOW COLUMNS FROM kp_control.search_import_previews;"

# 6.2 Aplicar SQL aditivo 066
mysql -u root -p < /var/www/kp-data-manager/database/sql/066_extend_search_import_previews_analysis.sql

# 6.3 Registrar migración en kp_control.migrations (ajustar batch según MAX(batch)+1)
mysql -u root -p -e "
  INSERT INTO kp_control.migrations (migration, batch)
  SELECT '2026_12_11_000003_add_analysis_columns_to_search_import_previews_table', COALESCE(MAX(batch), 0) + 1
  FROM kp_control.migrations
  WHERE NOT EXISTS (
    SELECT 1 FROM kp_control.migrations
    WHERE migration = '2026_12_11_000003_add_analysis_columns_to_search_import_previews_table'
  );
"
```

> **Permisos:** No se crean tablas nuevas; `kp_data_manager_app` ya posee `SELECT, INSERT, UPDATE` sobre `kp_control.search_import_previews`. No se requieren `GRANT` adicionales.

## 7. Health check ETL, cachés y activación progresiva de flags

```bash
# 7.1 Health check con usuario kpdeploy y etl/.env real
sudo -u kpdeploy /usr/local/bin/kpdm-etl health --env-file /var/www/kp-data-manager/etl/.env

# 7.2 Verificar feature flags en /var/www/kp-data-manager/.env
# Mantener ETL_RUST_PERSONAS_ENABLED=true y habilitar progresivamente los 9 datasets aprobados:
# ETL_RUST_TELEFONOS_ENABLED=true
# ETL_RUST_CORREOS_ENABLED=true
# ETL_RUST_DIRECCIONES_ENABLED=true
# ETL_RUST_FAMILIA_ENABLED=true
# ETL_RUST_VEHICULOS_ENABLED=true
# ETL_RUST_PROPIEDADES_ENABLED=true
# ETL_RUST_SBS_RESUMEN_ENABLED=true
# ETL_RUST_SBS_DETALLE_ENABLED=true
# ETL_RUST_LABORAL_ESSALUD_ENABLED=true

# 7.3 Regenerar cachés Laravel y levantar servicios
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan optimize:clear
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan config:cache
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan route:cache
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan view:cache
sudo systemctl start kpdm-etl.service
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan up
```

## 8. Validación post-despliegue

1. Verificar HTTP 200 en `https://manager.ilustroc.com/login` y `systemctl is-active nginx php8.3-fpm mysql kpdm-etl.service`.
2. Ejecutar una carga controlada (o preview) de validación por dataset habilitado verificando `import_batch.etl_engine = 'rust'` y `estado = 'COMPLETADO'`.
3. Verificar consultas en KP-Search (sin modificar KP-Search) y monitorizar `free -h`, `df -h` y `journalctl -u kpdm-etl.service -n 50`.
