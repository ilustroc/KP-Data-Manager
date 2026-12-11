# Runbook de Rollback — KP-Data-Manager V2 Fase 03

El rollback distingue cinco niveles independientes. **Nunca reprocesar automáticamente con Python un batch ya registrado o parcialmente escrito con Rust.**

## 1. Rollback de configuración (desactivación inmediata para nuevas cargas)

Para devolver uno o varios datasets a Python sin tocar código ni binario:

1. Editar `/var/www/kp-data-manager/.env` poniendo `ETL_RUST_<DATASET>_ENABLED=false` (manteniendo `ETL_RUST_PERSONAS_ENABLED=true`).
2. Ejecutar:
   ```bash
   sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan config:cache
   sudo systemctl restart kpdm-etl.service
   ```
3. **Efecto garantizado:** Las cargas nuevas del dataset desactivado volverán a usar Python; los batches ya registrados con `etl_engine = 'rust'` conservarán Rust en reintentos y recuperación.

## 2. Recuperación de batches Rust pendientes (antes de revertir binario)

> **Regla crítica:** NO reemplazar `/usr/local/bin/kpdm-etl` `v0.2.0` por `v0.1.0` mientras existan batches `PENDIENTE`, `PROCESANDO` o `ERROR` recuperables de datasets distintos a `PERSONAS` con `etl_engine = 'rust'` (ya que `v0.1.0` solo procesa `PERSONAS`).

```bash
# Comprobar batches Rust no finalizados
mysql -u root -p -e "
  SELECT batch_id, dataset_code, estado, etl_engine
  FROM kp_control.import_batch
  WHERE etl_engine = 'rust' AND estado IN ('PENDIENTE','PROCESANDO','ERROR');
"
# Recuperar publish-only si Bronze/Silver/Scope están íntegros:
sudo -u kpdeploy /usr/local/bin/kpdm-etl recover-publish --batch-id <ID> --env-file /var/www/kp-data-manager/etl/.env
```

## 3. Rollback del ejecutable (`v0.2.0` -> `v0.1.0`)

Solo cuando no existan batches Rust pendientes de los 9 datasets nuevos:

```bash
cd /var/backups/kpdm-phase03-<TS>
sha256sum --strict -c kpdm-etl.v0.1.0.sha256
sudo systemctl stop kpdm-etl.service
sudo install -o root -g root -m 0755 kpdm-etl.v0.1.0 /usr/local/bin/kpdm-etl
/usr/local/bin/kpdm-etl version
sudo systemctl start kpdm-etl.service
```

## 4. Rollback de código Laravel

```bash
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan down --retry=60
sudo systemctl stop kpdm-etl.service
sudo -u kpdeploy git -C /var/www/kp-data-manager checkout <SHA_PREVIO_1d15550>
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan optimize:clear
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan config:cache
sudo systemctl start kpdm-etl.service
sudo -u kpdeploy /usr/bin/php /var/www/kp-data-manager/artisan up
```

> **Nota de migración:** Las 3 columnas agregadas por `066_extend_search_import_previews_analysis.sql` son estrictamente `NULL` y aditivas; **no** ejecutar `migrate:rollback` ni `DROP COLUMN` en producción para evitar pérdida de historial o bloqueos DDL innecesarios.

## 5. Recuperación de datos publicados

Si un batch publicado en Gold debe revertirse funcionalmente:
- Utilizar una nueva carga oficial `SCOPE_REPLACE` o `FULL_REPLACE` con el archivo verificado anterior (manteniendo trazabilidad Bronze/Silver), o restaurar el snapshot previo de la tabla Gold afectada tras poner el servicio en mantenimiento y verificar `gold_counts_before.txt`.
- No reiniciar MySQL ni Nginx salvo evidencia explícita de fallo en esos servicios.
