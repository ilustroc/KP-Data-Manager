# Runbook de Despliegue y Rollback — KP-Data-Manager V2 (PERSONAS en Rust)

> **IMPORTANTE:** Este runbook debe ejecutarse manualmente por SSH en el VPS de producción (`/var/www/kp-data-manager`, Ubuntu 24.04, MySQL 8.0.46) **solo tras aprobar el Pull Request y validar todos los workflows de GitHub Actions**. No asumir rutas fijas de PHP/Composer; ejecutar primero el Preflight de solo lectura. No instalar `rustc` ni `cargo` en producción.

---

## Parte A — Preflight de solo lectura (obligatorio antes de tocar nada)

Ejecutar como usuario `kpdeploy` (o con `sudo -u kpdeploy` donde corresponda) sin modificar archivos ni bases de datos:

```bash
# 1. Identificar binarios reales de PHP, Composer y Node (no asumir rutas fijas)
PHP_BIN="$(command -v php8.3 || command -v php)"
COMPOSER_BIN="$(command -v composer)"
echo "PHP_BIN=$PHP_BIN ($($PHP_BIN -v | head -n1))"
echo "COMPOSER_BIN=$COMPOSER_BIN ($($COMPOSER_BIN --version))"

# 2. Verificar usuarios, grupos y permisos del storage privado
id kpdeploy
id kpdmweb
ls -ld /var/www/kp-data-manager /var/www/kp-data-manager/storage/app/private/imports

# 3. Inspeccionar el servicio del worker ETL y PHP-FPM
systemctl cat kpdm-etl.service --no-pager
systemctl status kpdm-etl.service php8.3-fpm nginx mysql --no-pager

# 4. Verificar recursos (VPS 2 GB RAM / 2 GB swap / disco)
free -h
df -h /var/www/kp-data-manager /tmp

# 5. Verificar estado Git actual como kpdeploy (preservar cualquier cambio local existente)
cd /var/www/kp-data-manager
sudo -u kpdeploy git status -sb
sudo -u kpdeploy git rev-parse HEAD
```

### Verificación SQL de solo lectura (sin cargas ni previews activos)
```sql
-- 1. Confirmar que no existen batches activos
SELECT batch_id, tipo, dataset_code, estado, fecha_inicio
FROM kp_control.import_batch
WHERE estado IN ('RECIBIDO', 'PENDIENTE', 'PROCESANDO');

-- 2. Confirmar que no existen previews asíncronos pendientes (si la tabla ya existiera)
SELECT COUNT(*) AS active_previews
FROM information_schema.tables
WHERE table_schema = 'kp_control' AND table_name = 'search_import_previews';

-- 3. Registrar conteos base de PERSONAS antes del cambio
SELECT
    (SELECT COUNT(*) FROM kp_silver.search_personas) AS silver_personas_count,
    (SELECT COUNT(*) FROM kp_gold.search_person_index) AS gold_personas_count;
```
**Puerta de seguridad:** No continuar si existen batches en `PENDIENTE`/`PROCESANDO` o cambios locales sin resguardar.

---

## Parte B — Respaldos obligatorios

```bash
BACKUP_DIR="/var/backups/kpdm/v2_$(date +%Y%m%d_%H%M%S)"
mkdir -p "$BACKUP_DIR"

# Respaldo de archivos de configuración (sin imprimir credenciales)
cp /var/www/kp-data-manager/.env "$BACKUP_DIR/laravel.env"
cp /var/www/kp-data-manager/etl/.env "$BACKUP_DIR/etl.env"

# Respaldo lógico de tablas Control y PERSONAS afectadas
mysqldump --single-transaction --routines --triggers \
  kp_control import_batch import_dataset import_source import_dataset_source import_column_mapping \
  > "$BACKUP_DIR/kp_control_tables.sql"

mysqldump --single-transaction \
  kp_gold search_person_index \
  > "$BACKUP_DIR/kp_gold_search_person_index.sql"
```

---

## Parte C — Instalación del binario Linux y despliegue controlado

### 1. Descarga y verificación SHA-256 estricta del artefacto Linux `x86_64`
Descargar el artefacto `kpdm-etl-ubuntu2404-x86_64` del workflow `Rust ETL V2 (PERSONAS) CI & Release Artifact` en un directorio temporal:
```bash
cd /tmp/kpdm-release
sha256sum --strict -c kpdm-etl.sha256
ldd ./kpdm-etl
```
Si `sha256sum --strict -c` falla, **abortar inmediatamente**.

### 2. Instalación del ejecutable con privilegio mínimo (sin instalar Rust/Cargo)
```bash
sudo install -o kpdeploy -g kpdm-imports -m 0750 /tmp/kpdm-release/kpdm-etl /usr/local/bin/kpdm-etl
sudo -u kpdeploy /usr/local/bin/kpdm-etl version
rm -rf /tmp/kpdm-release
```

### 3. Actualización Git controlada como `kpdeploy` (`--ff-only`)
Si el preflight detectó cambios locales no versionados, resguardarlos explícitamente antes (`git stash push -u` solo tras revisión humana) y nunca ejecutar `git reset --hard`:
```bash
cd /var/www/kp-data-manager
sudo -u kpdeploy git fetch origin master
sudo -u kpdeploy git merge --ff-only origin/master
```

### 4. Dependencias y assets (usando las rutas detectadas en el preflight)
```bash
cd /var/www/kp-data-manager
sudo -u kpdeploy "$COMPOSER_BIN" install --no-dev --optimize-autoloader --no-interaction
sudo -u kpdeploy npm ci && sudo -u kpdeploy npm run build
```

### 5. Aplicar únicamente las migraciones nuevas autorizadas
Revisar:
- `database/migrations/2026_12_11_000001_create_search_import_previews_table.php` (`064_create_search_import_previews.sql`)
- `database/migrations/2026_12_11_000002_add_etl_engine_to_import_batch_table.php` (`065_add_etl_engine_to_import_batch.sql`)

```bash
sudo -u kpdeploy "$PHP_BIN" artisan migrate --status
sudo -u kpdeploy "$PHP_BIN" artisan migrate --force
```
Estas migraciones son 100% aditivas sobre `kp_control`. No alteran `kp_bronze`, `kp_silver`, `kp_gold` ni re-ejecutan `056`/`057`.

### 6. Verificar salud de `kpdm-etl` con la cuenta ETL existente (`etl/.env`)
```bash
sudo -u kpdeploy /usr/local/bin/kpdm-etl health --env-file /var/www/kp-data-manager/etl/.env
```
Confirmar respuesta JSON `{"event":"health_ok","status":"ok",...}` sin imprimir secretos.

### 7. Activar `PERSONAS` en Rust mediante feature flag (manteniendo Python para los demás datasets)
En `/var/www/kp-data-manager/.env`:
```ini
ETL_RUST_BINARY=/usr/local/bin/kpdm-etl
ETL_RUST_PERSONAS_ENABLED=true
ETL_PREVIEW_TIMEOUT_SECONDS=120
```
Verificar invariante de timeouts: `ETL_PROCESS_TIMEOUT_SECONDS (3600) < ETL_JOB_TIMEOUT_SECONDS (3660) < DB_QUEUE_RETRY_AFTER (3720)`.

Recargar caché y reiniciar worker:
```bash
cd /var/www/kp-data-manager
sudo -u kpdeploy "$PHP_BIN" artisan config:cache
sudo -u kpdeploy "$PHP_BIN" artisan route:cache
sudo -u kpdeploy "$PHP_BIN" artisan view:cache
sudo systemctl restart kpdm-etl.service
sudo systemctl status kpdm-etl.service --no-pager
```

### 8. Validación funcional post-despliegue
1. En `https://manager.ilustroc.com/cargas/nueva`, subir una carga controlada de `PERSONAS` (`SCOPE_REPLACE`).
2. Confirmar que `POST /cargas/search/preview` responde inmediatamente sin `504` y pasa `PENDIENTE` → `PROCESANDO` → `LISTO`.
3. Confirmar el batch y verificar `etl_engine = 'rust'`, `estado = 'COMPLETADO'` en `kp_control.import_batch`.
4. Verificar trazabilidad en Bronze, Silver, Gold (`padre` y `madre`) y consulta operativa en KP-Search.
5. Verificar que un dataset distinto (ej. `TELEFONOS`) sigue resolviendo a `python`.

---

## Parte D — Procedimiento de Rollback (diferenciado por capa)

### 1. Rollback de configuración (inmediato, sin pérdida de datos)
Detiene el uso de Rust para **nuevas cargas** de `PERSONAS` mientras mantiene la consistencia de cargas ya registradas (porque `import_batch.etl_engine` persiste el motor original de cada batch):
```bash
# En /var/www/kp-data-manager/.env cambiar:
# ETL_RUST_PERSONAS_ENABLED=false
cd /var/www/kp-data-manager
sudo -u kpdeploy "$PHP_BIN" artisan config:cache
sudo systemctl restart kpdm-etl.service
```
- Las nuevas cargas de `PERSONAS` volverán a ejecutarse en Python.
- Los batches ya confirmados (`COMPLETADO`) no se tocan ni se reprocesan.
- Si algún batch iniciado por Rust quedó en `PROCESANDO` o `ERROR`, **no** se ejecutará con Python; se recupera con `/usr/local/bin/kpdm-etl recover-publish --batch-id <ID> --env-file /var/www/kp-data-manager/etl/.env` o se deja en `ERROR` para registrar una carga nueva.

### 2. Rollback de código (si se detecta un defecto en Laravel/UI)
```bash
cd /var/www/kp-data-manager
sudo -u kpdeploy git checkout <SHA_PREVIO_DEL_PREFLIGHT>
sudo -u kpdeploy "$COMPOSER_BIN" install --no-dev --optimize-autoloader --no-interaction
sudo -u kpdeploy "$PHP_BIN" artisan config:cache
sudo -u kpdeploy "$PHP_BIN" artisan route:cache
sudo -u kpdeploy "$PHP_BIN" artisan view:cache
sudo systemctl restart kpdm-etl.service php8.3-fpm
```
Las columnas/tablas aditivas (`search_import_previews`, `import_batch.etl_engine`) son retrocompatibles y no requieren `migrate:rollback` en emergencia.

### 3. Recuperación de datos publicados (solo si se confirmó una publicación funcionalmente errónea)
1. Detener nuevas cargas de `PERSONAS` (`ETL_RUST_PERSONAS_ENABLED=false` y verificar que no haya batches `PROCESANDO`).
2. Restaurar `kp_gold.search_person_index` desde `$BACKUP_DIR/kp_gold_search_person_index.sql` o ejecutar una nueva carga oficial `FULL_REPLACE` con la base validada.
3. No eliminar registros históricos de `kp_bronze.search_raw_row` ni `kp_silver.search_personas` (mantener auditoría íntegra).
