# kpdm-etl (Rust ETL Engine V2)

Motor ETL nativo en Rust para KP-Data-Manager V2, diseñado para operar en un VPS de 2 GB de RAM con MySQL 8.0.46.

## Comandos disponibles

```bash
kpdm-etl version
kpdm-etl health
kpdm-etl preview --path <archivo> --extension <csv|xlsx> [--limit 20]
kpdm-etl validate --path <archivo> --extension <csv|xlsx> --dataset PERSONAS
kpdm-etl process --batch-id <ID>
kpdm-etl recover-publish --batch-id <ID>
```

## Puerta de calidad local

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked
cargo build --release --locked
```

## Variables de entorno

Comparte exactamente el contrato de variables de entorno de `etl/src/config.py`:
- `ETL_DB_HOST`, `ETL_DB_PORT`, `ETL_DB_USERNAME`, `ETL_DB_PASSWORD`
- `ETL_DB_CONNECT_TIMEOUT`, `ETL_DB_READ_TIMEOUT`, `ETL_DB_WRITE_TIMEOUT`
- `ETL_SEARCH_PUBLICATION_LOCK_TIMEOUT`
- `ETL_CONTROL_DATABASE`, `ETL_BRONZE_DATABASE`, `ETL_SILVER_DATABASE`, `ETL_GOLD_DATABASE`
- `ETL_IMPORT_STORAGE_ROOT`
- `ETL_INSERT_BATCH_SIZE`, `ETL_PROGRESS_UPDATE_EVERY`, `ETL_ERROR_VALUE_MAX_LENGTH`, `ETL_LOG_LEVEL`
