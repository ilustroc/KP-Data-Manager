# Runbook de Despliegue y Rollback — KP-Data-Manager V2 (PERSONAS en Rust)

> **IMPORTANTE:** Este runbook está diseñado para ejecutarse manualmente por SSH sobre el VPS de producción (`/var/www/kp-data-manager`, Ubuntu 24.04, MySQL 8.0.46) **únicamente tras la revisión y aprobación del Pull Request**. Nunca ejecutar despliegue automático ni usar credenciales `root` desde la aplicación.

---

## Parte A — Despliegue controlado

### 1. Prevalidación del estado Git en producción
```bash
cd /var/www/kp-data-manager
git status -sb
git rev-parse HEAD
```
Confirmar working tree limpio y registrar el SHA actual para rollback.

### 2. Verificación de recursos disponibles
```bash
free -h
df -h /var/www/kp-data-manager
systemctl status kpdm-etl.service php8.3-fpm nginx mysql --no-pager
```
Confirmar >= 5 GB libres en disco y memoria/swap saludables.

### 3. Comprobación de batches activos
```sql
SELECT batch_id, tipo, dataset_code, estado, fecha_inicio
FROM kp_control.import_batch
WHERE estado IN ('PENDIENTE', 'PROCESANDO');
```
No continuar si existen batches `PROCESANDO`. Esperar a que finalicen.

### 4. Respaldo de datos y configuración
```bash
cp /var/www/kp-data-manager/.env /var/backups/kpdm/.env.$(date +%Y%m%d_%H%M%S)
mysqldump --single-transaction --routines --triggers \
  kp_control import_batch import_dataset import_source import_dataset_source import_column_mapping \
  > /var/backups/kpdm/kp_control_pre_v2_$(date +%Y%m%d_%H%M%S).sql
```

### 5. Descarga y verificación SHA-256 del binario Linux `x86_64`
Descargar el artefacto `kpdm-etl-ubuntu2404-x86_64` generado por GitHub Actions (`rust-etl-personas.yml`) y verificar su huella:
```bash
sha256sum -c kpdm-etl.sha256
```

### 6. Instalación del binario con permisos de privilegio mínimo
```bash
sudo install -o kpdeploy -g kpdm-imports -m 0750 kpdm-etl /usr/local/bin/kpdm-etl
/usr/local/bin/kpdm-etl version
```
No instalar `rustc` ni `cargo` en el servidor de producción.

### 7. Actualización de código Laravel y assets
```bash
cd /var/www/kp-data-manager
git fetch origin
git checkout <SHA_APROBADO>
/usr/local/bin/composer83 install --no-dev --optimize-autoloader --no-interaction
npm ci && npm run build
```

### 8. Aplicación de la migración aditiva de Control (`search_import_previews`)
Revisar `database/sql/064_create_search_import_previews.sql` y aplicar:
```bash
/opt/php83/bin/php artisan migrate --force
```
Esta migración es 100% aditiva; **no modifica** `kp_bronze.search_raw_row`, `kp_silver.search_personas`, `kp_gold.search_person_index` ni ejecuta los backfills históricos `056`/`057`.

### 9. Configuración de `.env` (activación controlada vía feature flag)
Agregar/actualizar en `/var/www/kp-data-manager/.env`:
```ini
ETL_RUST_BINARY=/usr/local/bin/kpdm-etl
ETL_RUST_PERSONAS_ENABLED=true
ETL_PREVIEW_TIMEOUT_SECONDS=120
```
Limpiar y cachear configuración:
```bash
/opt/php83/bin/php artisan config:cache
/opt/php83/bin/php artisan route:cache
/opt/php83/bin/php artisan view:cache
```

### 10. Verificación de salud del binario Rust y reinicio del worker
```bash
set -a; source /var/www/kp-data-manager/etl/.env; set +a
/usr/local/bin/kpdm-etl health
sudo systemctl restart kpdm-etl.service
sudo systemctl status kpdm-etl.service --no-pager
```

### 11. Prueba de preview asíncrono y carga controlada
1. Iniciar sesión en `https://manager.ilustroc.com/cargas/nueva`.
2. Subir un archivo de prueba `PERSONAS` (`SCOPE_REPLACE`) y verificar:
   - Respuesta HTTP inmediata (sin `504 Gateway Time-out`).
   - Pantalla de preview mostrando estado `PENDIENTE` → `PROCESANDO` → `LISTO` por polling.
   - Muestra de hasta 20 registros y mapeo automático completo.
3. Confirmar el batch y verificar finalización en `COMPLETADO`.

### 12. Verificación Bronze, Silver, Gold, Control y KP-Search
```sql
SELECT batch_id, dataset_code, estado, filas_archivo, rows_valid, rows_invalid, rows_published, scope_count
FROM kp_control.import_batch ORDER BY batch_id DESC LIMIT 5;
```
Confirmar trazabilidad en `kp_bronze.search_raw_row`, `kp_silver.search_personas`, `kp_gold.search_person_index` (incluyendo `padre` y `madre`) y consulta operativa en KP-Search.

### 13. Monitorización post-despliegue
```bash
journalctl -u kpdm-etl.service -f
free -h
```

---

## Parte B — Procedimiento de Rollback (PERSONAS Rust → Python)

El rollback es **inmediato y sin pérdida de datos** porque los contratos físicos de Bronze, Silver y Gold son idénticos:

1. Editar `/var/www/kp-data-manager/.env`:
   ```ini
   ETL_RUST_PERSONAS_ENABLED=false
   ```
2. Recargar configuración y reiniciar worker:
   ```bash
   cd /var/www/kp-data-manager
   /opt/php83/bin/php artisan config:cache
   sudo systemctl restart kpdm-etl.service
   ```
3. **Regla de consistencia:**
   - Los batches ya en estado `COMPLETADO` permanecen publicados e intactos (no re-ejecutar).
   - Si un batch iniciado por Rust quedó en `PROCESANDO` o `ERROR`, **no** re-ejecutarlo automáticamente con Python. Evaluar sus conteos Bronze/Silver/Scope y, si están completos con `rows_invalid = 0`, usar `/usr/local/bin/kpdm-etl recover-publish --batch-id <ID>`, o dejarlo en `ERROR` y registrar una nueva carga con Python.
4. *(Opcional)* Si se requiere revertir también el código Laravel:
   ```bash
   git checkout <SHA_PREVIO>
   /opt/php83/bin/php artisan config:cache
   sudo systemctl restart kpdm-etl.service php8.3-fpm
   ```
   La tabla `kp_control.search_import_previews` es inofensiva y no necesita ser eliminada durante el rollback.
