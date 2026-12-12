# Runbook de Rollback Seguro — KP-Data-Manager V2 Fase 03

Mantener disponibles ambos binarios (`v0.1.0` en `/var/backups/kpdm-phase03-<TS>/kpdm-etl.v0.1.0` y `v0.2.0` en `/usr/local/bin/kpdm-etl`) y conservar Python operativo durante toda la transición. **Nunca reprocesar automáticamente con Python un batch ya registrado con `etl_engine = 'rust'`.**

## 1. Rollback inmediato de configuración (solo nuevas cargas)

1. Editar `/var/www/kp-data-manager/.env` estableciendo `ETL_RUST_<DATASET>_ENABLED=false` (manteniendo `ETL_RUST_PERSONAS_ENABLED=true`).
2. Ejecutar:
   ```bash
   sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan config:cache
   sudo systemctl restart kpdm-etl.service
   ```
3. **Garantía:** Las nuevas cargas del dataset desactivado vuelven a Python; los batches ya registrados con `etl_engine = 'rust'` conservan Rust en reintentos y recuperación gracias a `EtlEngineResolver::forBatch()` (fail-closed).

## 2. Recuperación de batches Rust pendientes tras desactivar flags

> **Regla bloqueante:** NO revertir `/usr/local/bin/kpdm-etl` a `v0.1.0` mientras existan batches `PENDIENTE`, `PROCESANDO` o `ERROR` de los 9 datasets nuevos registrados con `etl_engine = 'rust'` (porque `v0.1.0` solo soporta `PERSONAS`).

```bash
mysql -u root -p -e "
  SELECT batch_id, dataset_code, estado, etl_engine
  FROM kp_control.import_batch
  WHERE etl_engine = 'rust' AND estado IN ('PENDIENTE','PROCESANDO','ERROR');
"
# Recuperar publish-only con v0.2.0 incluso después de desactivar el feature flag:
sudo -u kpdeploy /usr/local/bin/kpdm-etl recover-publish --batch-id <ID> --env-file /var/www/kp-data-manager/etl/.env
```

## 3. Reversión del ejecutable (`v0.2.0` -> `v0.1.0`)

Solo cuando la consulta del paso 2 devuelva `0` filas para datasets distintos a `PERSONAS`:

```bash
cd /var/backups/kpdm-phase03-<TS>
sudo sha256sum --strict -c backups.sha256
sudo systemctl stop kpdm-etl.service
sudo install -o root -g kpdm-imports -m 0750 kpdm-etl.v0.1.0 /usr/local/bin/kpdm-etl
sudo -u kpdeploy /usr/local/bin/kpdm-etl version
sudo systemctl start kpdm-etl.service
```

## 4. Reversión de código Laravel

```bash
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan down --retry=60
sudo systemctl stop kpdm-etl.service
sudo -u kpdeploy git -C /var/www/kp-data-manager checkout 1d155503fcc2358ccf9647a805e56f1ef27443da
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan config:cache
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan route:cache
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan view:cache
sudo systemctl start kpdm-etl.service
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan up
```

> **Migraciones `066` y `067`:** Las columnas agregadas a `kp_control.search_import_previews` son aditivas; **no** ejecutar `migrate:rollback` ni `DROP COLUMN` en producción. Esperar a que no existan previews `CONFIRMANDO` ni batches pendientes antes de retirar el binario. Batches históricos con `etl_engine = NULL` o `'python'` continúan procesándose normalmente con Python.

## 5. Recuperación de datos publicados

Si se requiere restaurar datos Gold/Silver/Control tras una incidencia funcional, restaurar selectivamente desde los respaldos verificados `kp_gold_search_10.sql.gz` / `kp_control.sql.gz` tras activar modo mantenimiento y validar contra `gold_counts_before.txt`. No reiniciar MySQL ni Nginx salvo evidencia explícita de fallo en esos servicios.
