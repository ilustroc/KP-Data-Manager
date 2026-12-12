use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::NaiveDateTime;
use sqlx_core::connection::Connection;
use sqlx_core::executor::Executor;
use sqlx_core::query::query;
use sqlx_core::query_builder::QueryBuilder;
use sqlx_core::row::Row;
use sqlx_core::sql_str::AssertSqlSafe;
use sqlx_mysql::{MySqlConnectOptions, MySqlConnection, MySqlRow, MySqlSslMode};

use crate::config::Settings;
use crate::domain::hashing::search_publication_lock_name;
use crate::domain::models::{
    BatchRecord, ColumnMappingRow, ProcessingStats, RowError, SearchPersonRecord, SearchRawRecord,
    SearchSilverRecord,
};
use crate::errors::EtlError;
use crate::metrics::SearchMetrics;
use crate::profiles::search::{DedupPolicy, SearchDataset};
use crate::publication::permission_column_for_search;

// Keep each multi-row INSERT well below MySQL's 65,535 prepared-statement parameter limit
// (1000 rows * 16 columns = 16,000 parameters).
const SQL_SUB_BATCH_SIZE: usize = 1000;

pub struct MySqlDatabase {
    conn: MySqlConnection,
    settings: Settings,
    pub connection_phase: &'static str,
}

fn map_sqlx_err(stage: &str, err: sqlx_core::Error) -> EtlError {
    let mut error_code = None;
    let mut retryable = false;
    match &err {
        sqlx_core::Error::Database(db_err) => {
            if let Some(code) = db_err.code() {
                error_code = code.parse::<u32>().ok();
            }
            // Common transient MySQL error codes: lock wait timeout (1205), deadlock (1213), server gone (2006/2013)
            retryable = matches!(error_code, Some(1205 | 1213 | 2006 | 2013));
        }
        sqlx_core::Error::Io(_)
        | sqlx_core::Error::PoolTimedOut
        | sqlx_core::Error::WorkerCrashed => {
            retryable = true;
        }
        _ => {}
    }
    EtlError::Database {
        stage: stage.to_string(),
        message: format!("Error MySQL en {stage}: {err}"),
        error_code,
        retryable,
    }
}

impl MySqlDatabase {
    pub async fn connect(settings: Settings) -> Result<Self, EtlError> {
        let opts = MySqlConnectOptions::new()
            .host(&settings.db_host)
            .port(settings.db_port)
            .username(&settings.db_username)
            .password(&settings.db_password)
            .database(&settings.control_database)
            .charset("utf8mb4")
            .collation("utf8mb4_unicode_ci")
            .ssl_mode(MySqlSslMode::Preferred);

        let connect_timeout = Duration::from_secs(settings.db_connect_timeout);
        let mut conn = tokio::time::timeout(connect_timeout, MySqlConnection::connect_with(&opts))
            .await
            .map_err(|_| EtlError::Database {
                stage: "connect".to_string(),
                message: "Tiempo agotado al conectar con MySQL.".to_string(),
                error_code: None,
                retryable: true,
            })?
            .map_err(|e| map_sqlx_err("connect", e))?;

        conn.execute("SET time_zone = '+00:00'")
            .await
            .map_err(|e| map_sqlx_err("connect_init", e))?;

        Ok(Self {
            conn,
            settings,
            connection_phase: "ready",
        })
    }

    pub async fn health_check(&mut self) -> Result<String, EtlError> {
        self.connection_phase = "execute";
        let row = query("SELECT VERSION() AS version")
            .fetch_one(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("health", e))?;
        Ok(get_string_col(&row, "version"))
    }

    pub async fn get_batch(&mut self, batch_id: i64) -> Result<Option<BatchRecord>, EtlError> {
        self.connection_phase = "execute";
        let sql = format!(
            "SELECT batch_id, tipo, entidad, perfil_version, dataset_code, source_code, \
                    refresh_mode, mapping_version, estado, archivo, archivo_original, \
                    archivo_ruta, archivo_extension, archivo_sha256 \
             FROM `{}`.`import_batch` WHERE batch_id = ? LIMIT 1",
            self.settings.control_database
        );
        let row = query(AssertSqlSafe(sql))
            .bind(batch_id)
            .fetch_optional(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("get_batch", e))?;

        let Some(row) = row else {
            return Ok(None);
        };

        let archivo = get_string_col(&row, "archivo");
        let archivo_original = get_opt_string_col(&row, "archivo_original");
        let original_name = archivo_original.unwrap_or(archivo);
        let ext_opt = get_opt_string_col(&row, "archivo_extension");
        let extension = ext_opt
            .unwrap_or_else(|| original_name.rsplit('.').next().unwrap_or("").to_string())
            .to_ascii_lowercase();

        let mapping_ver_opt = get_opt_i64_col(&row, "mapping_version");
        let batch_id_val = get_opt_i64_col(&row, "batch_id").unwrap_or(batch_id);

        Ok(Some(BatchRecord {
            batch_id: batch_id_val,
            tipo: get_string_col(&row, "tipo"),
            estado: get_string_col(&row, "estado"),
            archivo_original: original_name,
            archivo_ruta: get_opt_string_col(&row, "archivo_ruta").unwrap_or_default(),
            archivo_extension: extension,
            archivo_sha256: get_opt_string_col(&row, "archivo_sha256"),
            entidad: get_opt_string_col(&row, "entidad"),
            perfil_version: get_opt_string_col(&row, "perfil_version"),
            dataset_code: get_opt_string_col(&row, "dataset_code"),
            source_code: get_opt_string_col(&row, "source_code"),
            refresh_mode: get_opt_string_col(&row, "refresh_mode"),
            mapping_version: mapping_ver_opt,
        }))
    }

    pub async fn claim_batch(
        &mut self,
        batch_id: i64,
        started_at: NaiveDateTime,
    ) -> Result<bool, EtlError> {
        self.connection_phase = "execute";
        let sql = format!(
            "UPDATE `{}`.`import_batch` \
             SET estado = 'PROCESANDO', fecha_inicio = ?, fecha_fin = NULL, \
                 filas_archivo = 0, filas_insertadas = 0, \
                 filas_duplicadas = 0, filas_error = 0, mensaje_error = NULL, \
                 rows_valid = IF(tipo = 'SEARCH', 0, rows_valid), \
                 rows_invalid = IF(tipo = 'SEARCH', 0, rows_invalid), \
                 rows_published = IF(tipo = 'SEARCH', 0, rows_published), \
                 scope_count = IF(tipo = 'SEARCH', 0, scope_count), \
                 validated_at = IF(tipo = 'SEARCH', NULL, validated_at), \
                 published_at = IF(tipo = 'SEARCH', NULL, published_at) \
             WHERE batch_id = ? AND estado = 'PENDIENTE'",
            self.settings.control_database
        );
        let res = query(AssertSqlSafe(sql))
            .bind(started_at)
            .bind(batch_id)
            .execute(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("claim_batch", e))?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn update_progress(
        &mut self,
        batch_id: i64,
        stats: &ProcessingStats,
    ) -> Result<(), EtlError> {
        self.connection_phase = "execute";
        let sql = format!(
            "UPDATE `{}`.`import_batch` \
             SET filas_archivo = ?, filas_insertadas = ?, \
                 filas_duplicadas = ?, filas_error = ?, \
                 rows_valid = IF(tipo = 'SEARCH', ?, rows_valid), \
                 rows_invalid = IF(tipo = 'SEARCH', ?, rows_invalid), \
                 scope_count = IF(tipo = 'SEARCH', ?, scope_count) \
             WHERE batch_id = ? AND estado = 'PROCESANDO'",
            self.settings.control_database
        );
        query(AssertSqlSafe(sql))
            .bind(stats.file_rows)
            .bind(stats.inserted_rows)
            .bind(stats.duplicate_rows)
            .bind(stats.error_rows)
            .bind(stats.inserted_rows)
            .bind(stats.error_rows)
            .bind(stats.scope_count)
            .bind(batch_id)
            .execute(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("update_progress", e))?;
        Ok(())
    }

    pub async fn get_search_mapping(
        &mut self,
        batch: &BatchRecord,
    ) -> Result<Vec<ColumnMappingRow>, EtlError> {
        let (Some(ds), Some(src), Some(ver)) = (
            batch.dataset_code.as_deref(),
            batch.source_code.as_deref(),
            batch.mapping_version,
        ) else {
            return Err(EtlError::StructuralFile(
                "El batch SEARCH no tiene mapping completo.".to_string(),
            ));
        };

        let sql = format!(
            "SELECT source_position, source_column, target_column \
             FROM `{}`.`import_column_mapping` \
             WHERE dataset_code = ? AND source_code = ? \
               AND mapping_version = ? AND is_active = 1 \
             ORDER BY source_position",
            self.settings.control_database
        );
        let rows = query(AssertSqlSafe(sql))
            .bind(ds)
            .bind(src)
            .bind(ver)
            .fetch_all(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("get_search_mapping", e))?;

        let mut result = Vec::with_capacity(rows.len());
        for r in rows {
            let pos = get_u64_col(&r, "source_position");
            result.push(ColumnMappingRow {
                source_position: usize::try_from(pos).unwrap_or(0),
                source_column: get_string_col(&r, "source_column"),
                target_column: get_string_col(&r, "target_column"),
            });
        }
        Ok(result)
    }

    pub async fn existing_personas_documents(
        &mut self,
        batch_id: i64,
        documents: &[String],
    ) -> Result<HashSet<String>, EtlError> {
        let mut found = HashSet::new();
        if documents.is_empty() {
            return Ok(found);
        }

        for chunk in documents.chunks(SQL_SUB_BATCH_SIZE) {
            let mut qb = QueryBuilder::new(format!(
                "SELECT documento FROM `{}`.`search_personas` WHERE batch_id = ",
                self.settings.silver_database
            ));
            qb.push_bind(batch_id);
            qb.push(" AND documento IN (");
            let mut separated = qb.separated(", ");
            for doc in chunk {
                separated.push_bind(doc);
            }
            separated.push_unseparated(")");

            let rows = qb
                .build()
                .fetch_all(&mut self.conn)
                .await
                .map_err(|e| map_sqlx_err("dedup_lookup", e))?;
            for r in rows {
                let doc = get_string_col(&r, "documento");
                if !doc.is_empty() {
                    found.insert(doc);
                }
            }
        }
        Ok(found)
    }

    pub async fn existing_search_record_keys(
        &mut self,
        dataset: SearchDataset,
        batch_id: i64,
        records: &[SearchSilverRecord],
    ) -> Result<HashSet<Vec<String>>, EtlError> {
        let mut found: HashSet<Vec<String>> = HashSet::new();
        if records.is_empty() {
            return Ok(found);
        }

        match dataset.dedup_policy() {
            DedupPolicy::None => Ok(found),
            DedupPolicy::ErrorOnDocument => {
                let docs: Vec<String> = records.iter().map(|r| r.documento().to_string()).collect();
                let existing = self.existing_personas_documents(batch_id, &docs).await?;
                for d in existing {
                    found.insert(vec![d]);
                }
                Ok(found)
            }
            DedupPolicy::ErrorOnDocumentPhone => {
                for chunk in records.chunks(SQL_SUB_BATCH_SIZE / 2) {
                    let mut qb = QueryBuilder::new(format!(
                        "SELECT documento, telefono FROM `{}`.`search_telefonos` WHERE batch_id = ",
                        self.settings.silver_database
                    ));
                    qb.push_bind(batch_id);
                    qb.push(" AND (");
                    for (idx, rec) in chunk.iter().enumerate() {
                        if let SearchSilverRecord::Telefono(p) = rec {
                            if idx > 0 {
                                qb.push(" OR ");
                            }
                            qb.push("(documento = ");
                            qb.push_bind(&p.documento);
                            qb.push(" AND telefono = ");
                            qb.push_bind(&p.telefono);
                            qb.push(")");
                        }
                    }
                    qb.push(")");

                    let rows = qb
                        .build()
                        .fetch_all(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("dedup_lookup", e))?;
                    for r in rows {
                        found.insert(vec![
                            get_string_col(&r, "documento"),
                            get_string_col(&r, "telefono"),
                        ]);
                    }
                }
                Ok(found)
            }
            DedupPolicy::SilentSkipRecordHash => {
                let table = dataset.silver_table();
                for chunk in records.chunks(SQL_SUB_BATCH_SIZE) {
                    let mut qb = QueryBuilder::new(format!(
                        "SELECT record_hash FROM `{}`.`{table}` WHERE batch_id = ",
                        self.settings.silver_database
                    ));
                    qb.push_bind(batch_id);
                    qb.push(" AND record_hash IN (");
                    let mut separated = qb.separated(", ");
                    for rec in chunk {
                        separated.push_bind(rec.record_hash());
                    }
                    separated.push_unseparated(")");

                    let rows = qb
                        .build()
                        .fetch_all(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("dedup_lookup", e))?;
                    for r in rows {
                        let h = get_string_col(&r, "record_hash");
                        if !h.is_empty() {
                            found.insert(vec![h]);
                        }
                    }
                }
                Ok(found)
            }
        }
    }

    pub async fn insert_personas_chunk(
        &mut self,
        raw_records: &[SearchRawRecord],
        persons: &[SearchPersonRecord],
        errors: &[RowError],
        scope_documents: &[String],
        metrics: &mut SearchMetrics,
    ) -> Result<u64, EtlError> {
        let wrapped: Vec<SearchSilverRecord> = persons
            .iter()
            .cloned()
            .map(SearchSilverRecord::Persona)
            .collect();
        self.insert_search_chunk(
            SearchDataset::Personas,
            raw_records,
            &wrapped,
            errors,
            scope_documents,
            metrics,
        )
        .await
    }

    pub async fn insert_search_chunk(
        &mut self,
        dataset: SearchDataset,
        raw_records: &[SearchRawRecord],
        records: &[SearchSilverRecord],
        errors: &[RowError],
        scope_documents: &[String],
        metrics: &mut SearchMetrics,
    ) -> Result<u64, EtlError> {
        if raw_records.is_empty() {
            return Ok(0);
        }
        let batch_id = raw_records[0].batch_id;
        let dataset_code = &raw_records[0].dataset_code;
        let source_code = &raw_records[0].source_code;
        let ingested_at = raw_records[0].ingested_at;

        self.begin_transaction().await?;
        let outcome: Result<u64, EtlError> = async {
            // 1. Bronze insert
            let t0 = Instant::now();
            let mut phys = 0u64;
            for sub in raw_records.chunks(SQL_SUB_BATCH_SIZE) {
                let mut qb = QueryBuilder::new(format!(
                    "INSERT INTO `{}`.`search_raw_row` \
                     (`batch_id`, `dataset_code`, `source_code`, `source_row`, `source_file`, \
                      `raw_payload`, `row_hash`, `ingested_at`) ",
                    self.settings.bronze_database
                ));
                qb.push_values(sub, |mut b, rec| {
                    b.push_bind(rec.batch_id)
                        .push_bind(&rec.dataset_code)
                        .push_bind(&rec.source_code)
                        .push_bind(rec.source_row)
                        .push_bind(&rec.source_file)
                        .push_bind(&rec.raw_payload)
                        .push_bind(&rec.row_hash)
                        .push_bind(rec.ingested_at);
                });
                qb.build()
                    .execute(&mut self.conn)
                    .await
                    .map_err(|e| map_sqlx_err("bronze_insert", e))?;
                phys += 1;
            }
            metrics.record(
                "bronze_insert",
                t0.elapsed().as_secs_f64(),
                raw_records.len() as u64,
                1,
                1,
                phys,
                false,
            );

            let mut inserted_scope: u64 = 0;

            if !records.is_empty() {
                // 2. Bronze ID lookup
                let t_lookup = Instant::now();
                let mut raw_ids: HashMap<u64, u64> = HashMap::with_capacity(records.len());
                let mut phys_lookup = 0u64;
                for sub in records.chunks(SQL_SUB_BATCH_SIZE) {
                    let mut qb = QueryBuilder::new(format!(
                        "SELECT source_row, raw_id FROM `{}`.`search_raw_row` WHERE batch_id = ",
                        self.settings.bronze_database
                    ));
                    qb.push_bind(batch_id);
                    qb.push(" AND dataset_code = ");
                    qb.push_bind(dataset_code);
                    qb.push(" AND source_code = ");
                    qb.push_bind(source_code);
                    qb.push(" AND source_row IN (");
                    let mut sep = qb.separated(", ");
                    for rec in sub {
                        sep.push_bind(rec.source_row());
                    }
                    sep.push_unseparated(")");

                    let rows = qb
                        .build()
                        .fetch_all(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("bronze_id_lookup", e))?;
                    phys_lookup += 1;
                    for r in rows {
                        let srow = get_u64_col(&r, "source_row");
                        let rid = get_u64_col(&r, "raw_id");
                        raw_ids.insert(srow, rid);
                    }
                }
                metrics.record(
                    "bronze_id_lookup",
                    t_lookup.elapsed().as_secs_f64(),
                    records.len() as u64,
                    1,
                    0,
                    phys_lookup,
                    false,
                );

                // 3. Silver insert
                let t_silver = Instant::now();
                let phys_silver = self
                    .insert_silver_records(dataset, records, &raw_ids)
                    .await?;
                metrics.record(
                    "silver_insert",
                    t_silver.elapsed().as_secs_f64(),
                    records.len() as u64,
                    1,
                    1,
                    phys_silver,
                    false,
                );
            }

            // 4. Scope lookup + insert (runs even when records is empty if scope_documents is non-empty, e.g. DIRECCIONES empty address)
            let docs: Vec<String> = if !scope_documents.is_empty() {
                scope_documents.to_vec()
            } else {
                let mut seen = HashSet::new();
                records
                    .iter()
                    .filter(|r| seen.insert(r.documento().to_string()))
                    .map(|r| r.documento().to_string())
                    .collect()
            };

            if !docs.is_empty() {
                let t_sl = Instant::now();
                let mut existing_docs = HashSet::new();
                let mut phys_sl = 0u64;
                for sub in docs.chunks(SQL_SUB_BATCH_SIZE) {
                    let mut qb = QueryBuilder::new(format!(
                        "SELECT documento FROM `{}`.`import_scope_document` WHERE batch_id = ",
                        self.settings.control_database
                    ));
                    qb.push_bind(batch_id);
                    qb.push(" AND documento IN (");
                    let mut sep = qb.separated(", ");
                    for d in sub {
                        sep.push_bind(d);
                    }
                    sep.push_unseparated(")");
                    let rows = qb
                        .build()
                        .fetch_all(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("scope_lookup", e))?;
                    phys_sl += 1;
                    for r in rows {
                        let d = get_string_col(&r, "documento");
                        if !d.is_empty() {
                            existing_docs.insert(d);
                        }
                    }
                }
                metrics.record(
                    "scope_lookup",
                    t_sl.elapsed().as_secs_f64(),
                    docs.len() as u64,
                    1,
                    0,
                    phys_sl,
                    false,
                );

                let new_docs: Vec<&String> = docs
                    .iter()
                    .filter(|d| !existing_docs.contains(d.as_str()))
                    .collect();

                if !new_docs.is_empty() {
                    let t_si = Instant::now();
                    let mut phys_si = 0u64;
                    for sub in new_docs.chunks(SQL_SUB_BATCH_SIZE) {
                        let mut qb = QueryBuilder::new(format!(
                            "INSERT INTO `{}`.`import_scope_document` (`batch_id`, `documento`, `created_at`) ",
                            self.settings.control_database
                        ));
                        qb.push_values(sub, |mut b, d| {
                            b.push_bind(batch_id).push_bind(*d).push_bind(ingested_at);
                        });
                        qb.build()
                            .execute(&mut self.conn)
                            .await
                            .map_err(|e| map_sqlx_err("scope_insert", e))?;
                        phys_si += 1;
                    }
                    inserted_scope = new_docs.len() as u64;
                    metrics.record(
                        "scope_insert",
                        t_si.elapsed().as_secs_f64(),
                        inserted_scope,
                        1,
                        1,
                        phys_si,
                        false,
                    );
                }
            }

            // 5. Errors insert
            if !errors.is_empty() {
                for sub in errors.chunks(SQL_SUB_BATCH_SIZE) {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{}`.`import_error` \
                         (`batch_id`, `numero_fila`, `campo`, `valor`, `error`, `created_at`) ",
                        self.settings.control_database
                    ));
                    qb.push_values(sub, |mut b, e| {
                        b.push_bind(e.batch_id)
                            .push_bind(e.row_number)
                            .push_bind(&e.field)
                            .push_bind(&e.value)
                            .push_bind(&e.message)
                            .push_bind(e.created_at);
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("error_insert", e))?;
                }
            }

            let t_commit = Instant::now();
            self.commit_transaction().await?;
            metrics.record(
                "commit",
                t_commit.elapsed().as_secs_f64(),
                raw_records.len() as u64,
                1,
                0,
                1,
                false,
            );

            Ok(inserted_scope)
        }
        .await;

        if outcome.is_err() {
            self.rollback_transaction_safely().await;
        }
        outcome
    }

    async fn insert_silver_records(
        &mut self,
        dataset: SearchDataset,
        records: &[SearchSilverRecord],
        raw_ids: &HashMap<u64, u64>,
    ) -> Result<u64, EtlError> {
        let mut phys = 0u64;
        let silver_db = self.settings.silver_database.clone();

        for sub in records.chunks(SQL_SUB_BATCH_SIZE) {
            match dataset {
                SearchDataset::Personas => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_personas` \
                         (`documento`, `paterno`, `materno`, `nombres`, `nombre_completo`, \
                          `fecha_nacimiento`, `direccion_origen`, `sexo`, `estado_civil`, `padre`, \
                          `madre`, `source_code`, `batch_id`, `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::Persona(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.paterno)
                                .push_bind(&p.materno)
                                .push_bind(&p.nombres)
                                .push_bind(&p.nombre_completo)
                                .push_bind(p.fecha_nacimiento)
                                .push_bind(&p.direccion_origen)
                                .push_bind(&p.sexo)
                                .push_bind(&p.estado_civil)
                                .push_bind(&p.padre)
                                .push_bind(&p.madre)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::Telefonos => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_telefonos` \
                         (`documento`, `telefono`, `operador`, `operador_raw`, `fecha_data`, \
                          `source_code`, `batch_id`, `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::Telefono(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.telefono)
                                .push_bind(&p.operador)
                                .push_bind(&p.operador_raw)
                                .push_bind(p.fecha_data)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::Correos => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_correos` \
                         (`documento`, `correo`, `correo_original`, `source_code`, `batch_id`, \
                          `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::Correo(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.correo)
                                .push_bind(&p.correo_original)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::Direcciones => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_direcciones` \
                         (`documento`, `direccion`, `departamento`, `provincia`, `distrito`, \
                          `data_procedencia`, `procedencia_anio`, `source_code`, `batch_id`, \
                          `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::Direccion(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.direccion)
                                .push_bind(&p.departamento)
                                .push_bind(&p.provincia)
                                .push_bind(&p.distrito)
                                .push_bind(&p.data_procedencia)
                                .push_bind(p.procedencia_anio)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::Familia => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_familiares` \
                         (`documento`, `documento_familiar`, `paterno_familiar`, `materno_familiar`, \
                          `nombres_familiar`, `nacimiento_familiar`, `tipo_familiar`, `source_code`, \
                          `batch_id`, `source_row_number`, `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::Familia(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.documento_familiar)
                                .push_bind(&p.paterno_familiar)
                                .push_bind(&p.materno_familiar)
                                .push_bind(&p.nombres_familiar)
                                .push_bind(&p.nacimiento_familiar)
                                .push_bind(&p.tipo_familiar)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(p.source_row_number)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::Vehiculos => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_vehiculos` \
                         (`documento`, `nombre_completo_fuente`, `clase`, `anio_compra`, \
                          `anio_fabricacion`, `marca`, `placa`, `placa_original`, \
                          `numero_transferencias`, `source_code`, `batch_id`, `source_raw_id`, \
                          `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::Vehiculo(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.nombre_completo_fuente)
                                .push_bind(&p.clase)
                                .push_bind(p.anio_compra)
                                .push_bind(p.anio_fabricacion)
                                .push_bind(&p.marca)
                                .push_bind(&p.placa)
                                .push_bind(&p.placa_original)
                                .push_bind(p.numero_transferencias)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::Propiedades => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_propiedades` \
                         (`documento`, `partida_registral`, `zona_registral`, `oficina`, \
                          `source_code`, `batch_id`, `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::Propiedad(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.partida_registral)
                                .push_bind(&p.zona_registral)
                                .push_bind(&p.oficina)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::SbsResumen => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_sbs_resumen` \
                         (`documento`, `cod_sbs`, `fecha_reporte_sbs`, `cantidad_empresas`, \
                          `calificacion_normal`, `calificacion_cpp`, `calificacion_deficiente`, \
                          `calificacion_dudoso`, `calificacion_perdida`, `source_code`, `batch_id`, \
                          `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::SbsResumen(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.cod_sbs)
                                .push_bind(&p.fecha_reporte_sbs)
                                .push_bind(p.cantidad_empresas)
                                .push_bind(p.calificacion_normal)
                                .push_bind(p.calificacion_cpp)
                                .push_bind(p.calificacion_deficiente)
                                .push_bind(p.calificacion_dudoso)
                                .push_bind(p.calificacion_perdida)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::SbsDetalle => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_sbs_detalle` \
                         (`fecha_reporte_sbs`, `documento`, `cod_sbs`, `entidad`, `tipo_credito`, \
                          `condicion`, `monto`, `dias_atraso`, `source_code`, `batch_id`, \
                          `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::SbsDetalle(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.fecha_reporte_sbs)
                                .push_bind(&p.documento)
                                .push_bind(&p.cod_sbs)
                                .push_bind(&p.entidad)
                                .push_bind(&p.tipo_credito)
                                .push_bind(&p.condicion)
                                .push_bind(p.monto)
                                .push_bind(p.dias_atraso)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
                SearchDataset::LaboralEssalud => {
                    let mut qb = QueryBuilder::new(format!(
                        "INSERT INTO `{silver_db}`.`search_laboral_essalud` \
                         (`documento`, `periodo`, `ruc`, `nombre_empresa`, `sueldo`, `situacion`, \
                          `source_code`, `batch_id`, `source_raw_id`, `record_hash`, `created_at`) "
                    ));
                    qb.push_values(sub, |mut b, rec| {
                        if let SearchSilverRecord::LaboralEssalud(p) = rec {
                            let raw_id = raw_ids.get(&p.source_row).copied().unwrap_or(0);
                            b.push_bind(&p.documento)
                                .push_bind(&p.periodo)
                                .push_bind(&p.ruc)
                                .push_bind(&p.nombre_empresa)
                                .push_bind(p.sueldo)
                                .push_bind(&p.situacion)
                                .push_bind(&p.source_code)
                                .push_bind(p.batch_id)
                                .push_bind(raw_id)
                                .push_bind(&p.record_hash)
                                .push_bind(p.created_at);
                        }
                    });
                    qb.build()
                        .execute(&mut self.conn)
                        .await
                        .map_err(|e| map_sqlx_err("silver_insert", e))?;
                }
            }
            phys += 1;
        }
        Ok(phys)
    }

    pub async fn finish_search_with_errors(
        &mut self,
        batch_id: i64,
        finished_at: NaiveDateTime,
        stats: &ProcessingStats,
    ) -> Result<(), EtlError> {
        let sql = format!(
            "UPDATE `{}`.`import_batch` \
             SET estado = 'COMPLETADO_CON_ERRORES', fecha_fin = ?, validated_at = ?, \
                 filas_archivo = ?, filas_insertadas = ?, filas_duplicadas = ?, \
                 filas_error = ?, rows_valid = ?, rows_invalid = ?, \
                 rows_published = 0, scope_count = ?, mensaje_error = NULL \
             WHERE batch_id = ? AND estado = 'PROCESANDO'",
            self.settings.control_database
        );
        query(AssertSqlSafe(sql))
            .bind(finished_at)
            .bind(finished_at)
            .bind(stats.file_rows)
            .bind(stats.inserted_rows)
            .bind(stats.duplicate_rows)
            .bind(stats.error_rows)
            .bind(stats.inserted_rows)
            .bind(stats.error_rows)
            .bind(stats.scope_count)
            .bind(batch_id)
            .execute(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("finish_search_with_errors", e))?;
        Ok(())
    }

    pub async fn fail_batch(
        &mut self,
        batch_id: i64,
        finished_at: NaiveDateTime,
        message: &str,
        stats: &ProcessingStats,
    ) -> Result<(), EtlError> {
        let truncated_msg: String = message.chars().take(500).collect();
        let sql = format!(
            "UPDATE `{}`.`import_batch` \
             SET estado = 'ERROR', fecha_fin = ?, filas_archivo = ?, \
                 filas_insertadas = ?, filas_duplicadas = ?, filas_error = ?, \
                 rows_valid = IF(tipo = 'SEARCH', ?, rows_valid), \
                 rows_invalid = IF(tipo = 'SEARCH', ?, rows_invalid), \
                 scope_count = IF(tipo = 'SEARCH', ?, scope_count), \
                 mensaje_error = ? \
             WHERE batch_id = ? AND estado IN ('PENDIENTE', 'PROCESANDO')",
            self.settings.control_database
        );
        query(AssertSqlSafe(sql))
            .bind(finished_at)
            .bind(stats.file_rows)
            .bind(stats.inserted_rows)
            .bind(stats.duplicate_rows)
            .bind(stats.error_rows)
            .bind(stats.inserted_rows)
            .bind(stats.error_rows)
            .bind(stats.scope_count)
            .bind(truncated_msg)
            .bind(batch_id)
            .execute(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("fail_batch", e))?;
        Ok(())
    }

    pub async fn mark_search_recovery_failed(
        &mut self,
        batch_id: i64,
        finished_at: NaiveDateTime,
    ) -> Result<(), EtlError> {
        let sql = format!(
            "UPDATE `{}`.`import_batch` \
             SET estado = 'ERROR', fecha_fin = ?, \
                 mensaje_error = 'No fue posible recuperar la publicación Gold SEARCH. Revisa el log técnico.' \
             WHERE batch_id = ? AND estado = 'PROCESANDO'",
            self.settings.control_database
        );
        query(AssertSqlSafe(sql))
            .bind(finished_at)
            .bind(batch_id)
            .execute(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("mark_search_recovery_failed", e))?;
        Ok(())
    }

    pub async fn preflight_personas_recovery(
        &mut self,
        batch: &BatchRecord,
        metrics: &mut SearchMetrics,
    ) -> Result<ProcessingStats, EtlError> {
        self.preflight_search_recovery(batch, metrics).await
    }

    pub async fn preflight_search_recovery(
        &mut self,
        batch: &BatchRecord,
        metrics: &mut SearchMetrics,
    ) -> Result<ProcessingStats, EtlError> {
        let t0 = Instant::now();
        let dataset_code = batch.dataset_code.as_deref().ok_or_else(|| {
            EtlError::Publication(
                "El batch SEARCH no tiene contexto de recuperación completo.".into(),
            )
        })?;
        let source_code = batch.source_code.as_deref().ok_or_else(|| {
            EtlError::Publication(
                "El batch SEARCH no tiene contexto de recuperación completo.".into(),
            )
        })?;
        let dataset = SearchDataset::from_code(dataset_code)?;
        let permission_col = permission_column_for_search(batch)?;
        let silver_table = dataset.silver_table();

        let row_sql = format!(
            "SELECT estado, filas_archivo, filas_duplicadas, rows_valid, rows_invalid, scope_count \
             FROM `{}`.`import_batch` WHERE batch_id = ? LIMIT 1",
            self.settings.control_database
        );
        let persisted = query(AssertSqlSafe(row_sql))
            .bind(batch.batch_id)
            .fetch_optional(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("preflight", e))?
            .ok_or_else(|| {
                EtlError::Publication("El estado actual del batch no permite recuperación.".into())
            })?;

        let estado = get_string_col(&persisted, "estado");
        if estado != "PROCESANDO" && estado != "ERROR" {
            return Err(EtlError::Publication(
                "El estado actual del batch no permite recuperación.".into(),
            ));
        }

        let rows_invalid = get_u64_col(&persisted, "rows_invalid");
        if rows_invalid != 0 {
            return Err(EtlError::Publication(
                "El batch SEARCH contiene filas inválidas y no es recuperable.".into(),
            ));
        }

        let bronze_count = self
            .count_query(
                format!(
                    "SELECT COUNT(*) AS total FROM `{}`.`search_raw_row` WHERE dataset_code = ? AND source_code = ? AND batch_id = ?",
                    self.settings.bronze_database
                ),
                &[(dataset.code(), Some(source_code), Some(batch.batch_id))],
            )
            .await?;

        let silver_count = self
            .count_by_batch(
                format!(
                    "SELECT COUNT(*) AS total FROM `{}`.`{silver_table}` WHERE batch_id = ?",
                    self.settings.silver_database
                ),
                batch.batch_id,
            )
            .await?;

        let scope_count = self
            .count_by_batch(
                format!(
                    "SELECT COUNT(*) AS total FROM `{}`.`import_scope_document` WHERE batch_id = ?",
                    self.settings.control_database
                ),
                batch.batch_id,
            )
            .await?;

        let src_sql = format!(
            "SELECT dataset_source.source_code, dataset_source.allows_full_replace, \
                    dataset_source.allows_scope_replace, dataset_source.allows_upsert \
             FROM `{0}`.`import_dataset_source` AS dataset_source \
             INNER JOIN `{0}`.`import_source` AS source \
                 ON source.source_code = dataset_source.source_code \
             WHERE dataset_source.dataset_code = ? \
               AND dataset_source.source_code = ? \
               AND dataset_source.is_active = 1 \
               AND source.is_active = 1 \
             LIMIT 1",
            self.settings.control_database
        );
        let source_row = query(AssertSqlSafe(src_sql))
            .bind(dataset.code())
            .bind(source_code)
            .fetch_optional(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("preflight", e))?;

        let expected_file_rows = get_u64_col(&persisted, "filas_archivo");
        let expected_valid_rows = get_u64_col(&persisted, "rows_valid");
        let expected_scope_count = get_u64_col(&persisted, "scope_count");
        let expected_dups = get_u64_col(&persisted, "filas_duplicadas");

        if bronze_count != expected_file_rows {
            return Err(EtlError::Publication(
                "Bronze no coincide con las filas persistidas del batch SEARCH.".into(),
            ));
        }
        if silver_count != expected_valid_rows {
            return Err(EtlError::Publication(
                "Silver no coincide con las filas válidas persistidas del batch SEARCH.".into(),
            ));
        }
        if scope_count != expected_scope_count {
            return Err(EtlError::Publication(
                "El scope no coincide con el batch SEARCH.".into(),
            ));
        }
        let Some(src_row) = source_row else {
            return Err(EtlError::Publication(
                "La fuente SEARCH no está activa ni autorizada.".into(),
            ));
        };
        if get_u64_col(&src_row, permission_col) != 1 {
            return Err(EtlError::Publication(
                "El modo de actualización SEARCH no está autorizado.".into(),
            ));
        }

        metrics.record("preflight", t0.elapsed().as_secs_f64(), 0, 5, 0, 5, false);

        Ok(ProcessingStats {
            file_rows: expected_file_rows,
            inserted_rows: expected_valid_rows,
            error_rows: 0,
            duplicate_rows: expected_dups,
            scope_count: expected_scope_count,
        })
    }

    pub async fn publish_personas_gold(
        &mut self,
        batch: &BatchRecord,
        published_at: NaiveDateTime,
        stats: &ProcessingStats,
        recovery: bool,
        metrics: &mut SearchMetrics,
    ) -> Result<(), EtlError> {
        self.publish_search_gold(batch, published_at, stats, recovery, metrics)
            .await
    }

    pub async fn publish_search_gold(
        &mut self,
        batch: &BatchRecord,
        published_at: NaiveDateTime,
        stats: &ProcessingStats,
        recovery: bool,
        metrics: &mut SearchMetrics,
    ) -> Result<(), EtlError> {
        let dataset_code = batch.dataset_code.as_deref().ok_or_else(|| {
            EtlError::Publication("El publicador SEARCH recibió un batch incompatible.".into())
        })?;
        let source_code = batch.source_code.as_deref().ok_or_else(|| {
            EtlError::Publication("El publicador SEARCH recibió un batch incompatible.".into())
        })?;
        let refresh_mode = batch.refresh_mode.as_deref().ok_or_else(|| {
            EtlError::Publication("Modo de publicación SEARCH no soportado.".into())
        })?;
        let dataset = SearchDataset::from_code(dataset_code)?;
        let _ = permission_column_for_search(batch)?;

        let lock_name = search_publication_lock_name(dataset.code(), source_code);
        let t_lock = Instant::now();
        self.acquire_advisory_lock(&lock_name).await?;
        metrics.record(
            "gold_source_validation",
            t_lock.elapsed().as_secs_f64(),
            0,
            1,
            0,
            1,
            false,
        );

        let publish_res = self
            .publish_search_tx(
                dataset,
                batch,
                source_code,
                refresh_mode,
                published_at,
                stats,
                recovery,
                metrics,
            )
            .await;

        let t_rel = Instant::now();
        let rel_res = self.release_advisory_lock(&lock_name).await;
        metrics.record(
            "gold_source_validation",
            t_rel.elapsed().as_secs_f64(),
            0,
            1,
            0,
            1,
            rel_res.is_err(),
        );

        publish_res
    }

    #[allow(clippy::too_many_arguments)]
    async fn publish_search_tx(
        &mut self,
        dataset: SearchDataset,
        batch: &BatchRecord,
        source_code: &str,
        refresh_mode: &str,
        published_at: NaiveDateTime,
        stats: &ProcessingStats,
        recovery: bool,
        metrics: &mut SearchMetrics,
    ) -> Result<(), EtlError> {
        let silver_table = dataset.silver_table();
        let silver_id = dataset.silver_id_column();
        let gold_table = dataset.gold_table();

        self.begin_transaction().await?;
        let outcome: Result<(), EtlError> = async {
            let t_val = Instant::now();
            self.validate_active_search_source(dataset, batch, false)
                .await?;
            self.ensure_gold_source_compatible(gold_table, source_code)
                .await?;
            metrics.record(
                "gold_source_validation",
                t_val.elapsed().as_secs_f64(),
                0,
                2,
                0,
                2,
                false,
            );

            if refresh_mode == "SCOPE_REPLACE" {
                let t_del = Instant::now();
                let del_sql = format!(
                    "DELETE gold FROM `{}`.`{gold_table}` AS gold \
                     INNER JOIN `{}`.`import_scope_document` AS scope \
                         ON scope.documento = gold.documento \
                     WHERE scope.batch_id = ? AND gold.source_code = ?",
                    self.settings.gold_database, self.settings.control_database
                );
                let del_res = query(AssertSqlSafe(del_sql))
                    .bind(batch.batch_id)
                    .bind(source_code)
                    .execute(&mut self.conn)
                    .await
                    .map_err(|e| map_sqlx_err("gold_delete", e))?;
                metrics.record(
                    "gold_delete",
                    t_del.elapsed().as_secs_f64(),
                    del_res.rows_affected(),
                    1,
                    0,
                    1,
                    false,
                );

                let t_ins = Instant::now();
                self.insert_gold_search(dataset, batch.batch_id, published_at, false)
                    .await?;
                metrics.record(
                    "gold_insert",
                    t_ins.elapsed().as_secs_f64(),
                    stats.inserted_rows,
                    1,
                    0,
                    1,
                    false,
                );
            } else if refresh_mode == "FULL_REPLACE" {
                let t_ins = Instant::now();
                self.insert_gold_search(dataset, batch.batch_id, published_at, true)
                    .await?;
                metrics.record(
                    "gold_insert",
                    t_ins.elapsed().as_secs_f64(),
                    stats.inserted_rows,
                    1,
                    0,
                    1,
                    false,
                );

                let t_del = Instant::now();
                let del_sql = format!(
                    "DELETE FROM `{}`.`{gold_table}` WHERE source_code = ? AND batch_id <> ?",
                    self.settings.gold_database
                );
                let del_res = query(AssertSqlSafe(del_sql))
                    .bind(source_code)
                    .bind(batch.batch_id)
                    .execute(&mut self.conn)
                    .await
                    .map_err(|e| map_sqlx_err("gold_delete", e))?;
                metrics.record(
                    "gold_delete",
                    t_del.elapsed().as_secs_f64(),
                    del_res.rows_affected(),
                    1,
                    0,
                    1,
                    false,
                );
            } else if refresh_mode == "UPSERT" {
                let t_ins = Instant::now();
                self.insert_gold_search(dataset, batch.batch_id, published_at, true)
                    .await?;
                metrics.record(
                    "gold_insert",
                    t_ins.elapsed().as_secs_f64(),
                    stats.inserted_rows,
                    1,
                    0,
                    1,
                    false,
                );
            } else {
                return Err(EtlError::Publication(
                    "Modo de publicación SEARCH no soportado.".into(),
                ));
            }

            // Integrity validation (exact parity with Python)
            let t_int = Instant::now();
            let silver_count = self
                .count_by_batch(
                    format!(
                        "SELECT COUNT(*) AS total FROM `{}`.`{silver_table}` WHERE batch_id = ?",
                        self.settings.silver_database
                    ),
                    batch.batch_id,
                )
                .await?;
            let bronze_count = self
                .count_query(
                    format!(
                        "SELECT COUNT(*) AS total FROM `{}`.`search_raw_row` WHERE dataset_code = ? AND source_code = ? AND batch_id = ?",
                        self.settings.bronze_database
                    ),
                    &[(dataset.code(), Some(source_code), Some(batch.batch_id))],
                )
                .await?;
            let scope_count = self
                .count_by_batch(
                    format!(
                        "SELECT COUNT(*) AS total FROM `{}`.`import_scope_document` WHERE batch_id = ?",
                        self.settings.control_database
                    ),
                    batch.batch_id,
                )
                .await?;

            if stats.error_rows != 0
                || bronze_count != stats.file_rows
                || silver_count != stats.inserted_rows
                || scope_count != stats.scope_count
            {
                return Err(EtlError::Publication(
                    "Silver, scope y contadores del batch SEARCH no coinciden.".into(),
                ));
            }

            let (silver_to_scope_pred, scope_to_silver_pred) =
                if dataset.uses_ascii_scope_predicates() {
                    (
                        "scope.documento = (CONVERT(silver.documento USING utf8mb4) COLLATE utf8mb4_unicode_ci)",
                        "silver.documento = (CONVERT(scope.documento USING ascii) COLLATE ascii_bin)",
                    )
                } else {
                    (
                        "scope.documento = silver.documento",
                        "silver.documento = scope.documento",
                    )
                };

            let silver_without_scope_sql = format!(
                "SELECT 1 AS found FROM `{}`.`{silver_table}` AS silver \
                 LEFT JOIN `{}`.`import_scope_document` AS scope \
                   ON scope.batch_id = silver.batch_id AND {silver_to_scope_pred} \
                 WHERE silver.batch_id = ? AND scope.id IS NULL LIMIT 1",
                self.settings.silver_database, self.settings.control_database
            );
            let silver_without_scope = query(AssertSqlSafe(silver_without_scope_sql))
                .bind(batch.batch_id)
                .fetch_optional(&mut self.conn)
                .await
                .map_err(|e| map_sqlx_err("integrity_validation", e))?
                .is_some();

            let scope_without_silver = if dataset.allows_scope_without_silver() {
                false
            } else {
                // Keep the join on document and batch; MySQL may otherwise scan each batch per document.
                let silver_index_hint = match dataset {
                    SearchDataset::Familia => {
                        " FORCE INDEX (idx_search_familiares_document_batch)"
                    }
                    SearchDataset::Vehiculos => {
                        " FORCE INDEX (idx_search_vehiculos_document_batch)"
                    }
                    SearchDataset::Propiedades => {
                        " FORCE INDEX (idx_search_propiedades_document_batch)"
                    }
                    SearchDataset::SbsResumen => {
                        " FORCE INDEX (idx_sbs_summary_document)"
                    }
                    SearchDataset::SbsDetalle => {
                        " FORCE INDEX (idx_sbs_detail_document_period)"
                    }
                    SearchDataset::LaboralEssalud => {
                        " FORCE INDEX (idx_essalud_document_period)"
                    }
                    _ => "",
                };
                let scope_without_silver_sql = format!(
                    "SELECT 1 AS found FROM `{}`.`import_scope_document` AS scope \
                     LEFT JOIN `{}`.`{silver_table}` AS silver{silver_index_hint} \
                       ON silver.batch_id = scope.batch_id AND {scope_to_silver_pred} \
                     WHERE scope.batch_id = ? AND silver.{silver_id} IS NULL LIMIT 1",
                    self.settings.control_database, self.settings.silver_database
                );
                query(AssertSqlSafe(scope_without_silver_sql))
                    .bind(batch.batch_id)
                    .fetch_optional(&mut self.conn)
                    .await
                    .map_err(|e| map_sqlx_err("integrity_validation", e))?
                    .is_some()
            };

            if silver_without_scope || scope_without_silver {
                return Err(EtlError::Publication(
                    "El scope oficial no corresponde exactamente a Silver SEARCH.".into(),
                ));
            }

            let pub_count_sql = format!(
                "SELECT COUNT(*) AS total FROM `{}`.`{gold_table}` WHERE source_code = ? AND batch_id = ?",
                self.settings.gold_database
            );
            let pub_row = query(AssertSqlSafe(pub_count_sql))
                .bind(source_code)
                .bind(batch.batch_id)
                .fetch_one(&mut self.conn)
                .await
                .map_err(|e| map_sqlx_err("integrity_validation", e))?;
            let published_count = get_u64_col(&pub_row, "total");
            if published_count != silver_count {
                return Err(EtlError::Publication(
                    "La cantidad publicada en Gold no coincide con Silver.".into(),
                ));
            }
            metrics.record(
                "integrity_validation",
                t_int.elapsed().as_secs_f64(),
                stats.file_rows,
                6,
                0,
                6,
                false,
            );

            // Final batch lock FOR UPDATE
            let t_fl = Instant::now();
            let lock_batch_sql = format!(
                "SELECT estado, filas_archivo, rows_valid, rows_invalid, scope_count \
                 FROM `{}`.`import_batch` WHERE batch_id = ? FOR UPDATE",
                self.settings.control_database
            );
            let locked = query(AssertSqlSafe(lock_batch_sql))
                .bind(batch.batch_id)
                .fetch_optional(&mut self.conn)
                .await
                .map_err(|e| map_sqlx_err("batch_final_lock", e))?;
            metrics.record(
                "batch_final_lock",
                t_fl.elapsed().as_secs_f64(),
                0,
                1,
                0,
                1,
                false,
            );

            let Some(locked_row) = locked else {
                return Err(EtlError::Publication(
                    "El batch dejó de estar publicable.".into(),
                ));
            };
            let locked_estado = get_string_col(&locked_row, "estado");
            let state_ok = if recovery {
                locked_estado == "PROCESANDO" || locked_estado == "ERROR"
            } else {
                locked_estado == "PROCESANDO"
            };
            if !state_ok {
                return Err(EtlError::Publication(
                    "El batch dejó de estar publicable.".into(),
                ));
            }
            let persisted_counters = (
                get_u64_col(&locked_row, "filas_archivo"),
                get_u64_col(&locked_row, "rows_valid"),
                get_u64_col(&locked_row, "rows_invalid"),
                get_u64_col(&locked_row, "scope_count"),
            );
            let expected_counters = (
                stats.file_rows,
                stats.inserted_rows,
                stats.error_rows,
                stats.scope_count,
            );
            if persisted_counters != expected_counters {
                return Err(EtlError::Publication(
                    "Los contadores persistidos del batch SEARCH no coinciden.".into(),
                ));
            }

            let t_src2 = Instant::now();
            self.validate_active_search_source(dataset, batch, true)
                .await?;
            metrics.record(
                "gold_source_validation",
                t_src2.elapsed().as_secs_f64(),
                0,
                1,
                0,
                1,
                false,
            );

            let t_fin = Instant::now();
            let state_clause = if recovery {
                "IN ('PROCESANDO', 'ERROR')"
            } else {
                "= 'PROCESANDO'"
            };
            let fin_sql = format!(
                "UPDATE `{}`.`import_batch` \
                 SET estado = 'COMPLETADO', fecha_fin = ?, validated_at = ?, \
                     published_at = ?, filas_archivo = ?, filas_insertadas = ?, \
                     filas_duplicadas = ?, filas_error = ?, rows_valid = ?, \
                     rows_invalid = 0, rows_published = ?, scope_count = ?, \
                     mensaje_error = NULL \
                 WHERE batch_id = ? AND estado {state_clause}",
                self.settings.control_database
            );
            let fin_res = query(AssertSqlSafe(fin_sql))
                .bind(published_at)
                .bind(published_at)
                .bind(published_at)
                .bind(stats.file_rows)
                .bind(stats.inserted_rows)
                .bind(stats.duplicate_rows)
                .bind(stats.error_rows)
                .bind(stats.inserted_rows)
                .bind(published_count)
                .bind(scope_count)
                .bind(batch.batch_id)
                .execute(&mut self.conn)
                .await
                .map_err(|e| map_sqlx_err("batch_finalize", e))?;
            if fin_res.rows_affected() != 1 {
                return Err(EtlError::Publication(
                    "No se pudo confirmar el estado publicado del batch.".into(),
                ));
            }
            metrics.record(
                "batch_finalize",
                t_fin.elapsed().as_secs_f64(),
                0,
                1,
                0,
                1,
                false,
            );

            let t_com = Instant::now();
            self.commit_transaction().await?;
            metrics.record(
                "commit",
                t_com.elapsed().as_secs_f64(),
                published_count,
                1,
                0,
                1,
                false,
            );
            Ok(())
        }
        .await;

        if outcome.is_err() {
            self.rollback_transaction_safely().await;
        }
        outcome
    }

    async fn insert_gold_search(
        &mut self,
        dataset: SearchDataset,
        batch_id: i64,
        published_at: NaiveDateTime,
        upsert: bool,
    ) -> Result<(), EtlError> {
        let g = &self.settings.gold_database;
        let s = &self.settings.silver_database;

        let mut sql = match dataset {
            SearchDataset::Personas => format!(
                "INSERT INTO `{g}`.`search_person_index` \
                    (`documento`, `tipo_documento`, `nombre_completo`, `paterno`, `materno`, \
                     `nombres`, `fecha_nacimiento`, `sexo`, `estado_civil`, `direccion_origen`, \
                     `padre`, `madre`, `source_code`, `batch_id`, `updated_at`) \
                 SELECT documento, 'DNI', nombre_completo, paterno, materno, nombres, \
                        fecha_nacimiento, sexo, estado_civil, direccion_origen, \
                        padre, madre, source_code, batch_id, ? \
                 FROM `{s}`.`search_personas` WHERE batch_id = ?"
            ),
            SearchDataset::Telefonos => format!(
                "INSERT INTO `{g}`.`search_telefonos` \
                    (`documento`, `telefono`, `operador`, `fecha_data`, `source_code`, \
                     `batch_id`, `updated_at`) \
                 SELECT documento, telefono, operador, fecha_data, source_code, batch_id, ? \
                 FROM `{s}`.`search_telefonos` WHERE batch_id = ?"
            ),
            SearchDataset::Familia => format!(
                "INSERT INTO `{g}`.`search_familiares` \
                    (`documento`, `documento_familiar`, `paterno_familiar`, `materno_familiar`, \
                     `nombres_familiar`, `nacimiento_familiar`, `tipo_familiar`, `record_hash`, \
                     `source_code`, `batch_id`, `source_row_number`, `updated_at`) \
                 SELECT documento, documento_familiar, paterno_familiar, materno_familiar, \
                        nombres_familiar, nacimiento_familiar, tipo_familiar, record_hash, \
                        source_code, batch_id, source_row_number, ? \
                 FROM `{s}`.`search_familiares` WHERE batch_id = ?"
            ),
            SearchDataset::Correos => format!(
                "INSERT INTO `{g}`.`search_correos` \
                    (`documento`, `correo`, `correo_original`, `source_code`, `batch_id`, `updated_at`) \
                 SELECT documento, correo, correo_original, source_code, batch_id, ? \
                 FROM `{s}`.`search_correos` WHERE batch_id = ?"
            ),
            SearchDataset::Direcciones => format!(
                "INSERT INTO `{g}`.`search_direcciones` \
                    (`documento`, `direccion`, `departamento`, `provincia`, `distrito`, \
                     `data_procedencia`, `procedencia_anio`, `record_hash`, `source_code`, \
                     `batch_id`, `updated_at`) \
                 SELECT documento, direccion, departamento, provincia, distrito, \
                        data_procedencia, procedencia_anio, record_hash, source_code, \
                        batch_id, ? \
                 FROM `{s}`.`search_direcciones` WHERE batch_id = ?"
            ),
            SearchDataset::Vehiculos => format!(
                "INSERT INTO `{g}`.`search_vehiculos` \
                    (`documento`, `nombre_completo_fuente`, `clase`, `anio_compra`, \
                     `anio_fabricacion`, `marca`, `placa`, `placa_original`, \
                     `numero_transferencias`, `record_hash`, `source_code`, `batch_id`, `updated_at`) \
                 SELECT documento, nombre_completo_fuente, clase, anio_compra, \
                        anio_fabricacion, marca, placa, placa_original, \
                        numero_transferencias, record_hash, source_code, batch_id, ? \
                 FROM `{s}`.`search_vehiculos` WHERE batch_id = ?"
            ),
            SearchDataset::Propiedades => format!(
                "INSERT INTO `{g}`.`search_propiedades` \
                    (`documento`, `partida_registral`, `zona_registral`, `oficina`, \
                     `record_hash`, `source_code`, `batch_id`, `updated_at`) \
                 SELECT documento, partida_registral, zona_registral, oficina, \
                        record_hash, source_code, batch_id, ? \
                 FROM `{s}`.`search_propiedades` WHERE batch_id = ?"
            ),
            SearchDataset::SbsResumen => format!(
                "INSERT INTO `{g}`.`search_sbs_resumen` \
                    (`documento`, `cod_sbs`, `fecha_reporte_sbs`, `cantidad_empresas`, \
                     `calificacion_normal`, `calificacion_cpp`, `calificacion_deficiente`, \
                     `calificacion_dudoso`, `calificacion_perdida`, `source_code`, `batch_id`, `updated_at`) \
                 SELECT documento, cod_sbs, fecha_reporte_sbs, cantidad_empresas, \
                        calificacion_normal, calificacion_cpp, calificacion_deficiente, \
                        calificacion_dudoso, calificacion_perdida, source_code, batch_id, ? \
                 FROM `{s}`.`search_sbs_resumen` WHERE batch_id = ?"
            ),
            SearchDataset::SbsDetalle => format!(
                "INSERT INTO `{g}`.`search_sbs_detalle` \
                    (`fecha_reporte_sbs`, `documento`, `cod_sbs`, `entidad`, `tipo_credito`, \
                     `condicion`, `monto`, `dias_atraso`, `record_hash`, `source_code`, `batch_id`, `updated_at`) \
                 SELECT fecha_reporte_sbs, documento, cod_sbs, entidad, tipo_credito, \
                        condicion, monto, dias_atraso, record_hash, source_code, batch_id, ? \
                 FROM `{s}`.`search_sbs_detalle` WHERE batch_id = ?"
            ),
            SearchDataset::LaboralEssalud => format!(
                "INSERT INTO `{g}`.`search_laboral_essalud` \
                    (`documento`, `periodo`, `ruc`, `nombre_empresa`, `sueldo`, `situacion`, \
                     `record_hash`, `source_code`, `batch_id`, `updated_at`) \
                 SELECT documento, periodo, ruc, nombre_empresa, sueldo, situacion, \
                        record_hash, source_code, batch_id, ? \
                 FROM `{s}`.`search_laboral_essalud` WHERE batch_id = ?"
            ),
        };

        if upsert {
            let update_clause = match dataset {
                SearchDataset::Personas => {
                    " ON DUPLICATE KEY UPDATE \
                        tipo_documento = VALUES(tipo_documento), \
                        nombre_completo = VALUES(nombre_completo), \
                        paterno = VALUES(paterno), \
                        materno = VALUES(materno), \
                        nombres = VALUES(nombres), \
                        fecha_nacimiento = VALUES(fecha_nacimiento), \
                        sexo = VALUES(sexo), \
                        estado_civil = VALUES(estado_civil), \
                        direccion_origen = VALUES(direccion_origen), \
                        padre = VALUES(padre), \
                        madre = VALUES(madre), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::Telefonos => {
                    " ON DUPLICATE KEY UPDATE \
                        operador = VALUES(operador), \
                        fecha_data = VALUES(fecha_data), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::Familia => {
                    " ON DUPLICATE KEY UPDATE \
                        documento = VALUES(documento), \
                        documento_familiar = VALUES(documento_familiar), \
                        paterno_familiar = VALUES(paterno_familiar), \
                        materno_familiar = VALUES(materno_familiar), \
                        nombres_familiar = VALUES(nombres_familiar), \
                        nacimiento_familiar = VALUES(nacimiento_familiar), \
                        tipo_familiar = VALUES(tipo_familiar), \
                        record_hash = VALUES(record_hash), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::Correos => {
                    " ON DUPLICATE KEY UPDATE \
                        correo_original = VALUES(correo_original), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::Direcciones => {
                    " ON DUPLICATE KEY UPDATE \
                        direccion = VALUES(direccion), \
                        departamento = VALUES(departamento), \
                        provincia = VALUES(provincia), \
                        distrito = VALUES(distrito), \
                        data_procedencia = VALUES(data_procedencia), \
                        procedencia_anio = VALUES(procedencia_anio), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::Vehiculos => {
                    " ON DUPLICATE KEY UPDATE \
                        nombre_completo_fuente = VALUES(nombre_completo_fuente), \
                        clase = VALUES(clase), \
                        anio_compra = VALUES(anio_compra), \
                        anio_fabricacion = VALUES(anio_fabricacion), \
                        marca = VALUES(marca), \
                        placa = VALUES(placa), \
                        placa_original = VALUES(placa_original), \
                        numero_transferencias = VALUES(numero_transferencias), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::Propiedades => {
                    " ON DUPLICATE KEY UPDATE \
                        partida_registral = VALUES(partida_registral), \
                        zona_registral = VALUES(zona_registral), \
                        oficina = VALUES(oficina), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::SbsResumen => {
                    " ON DUPLICATE KEY UPDATE \
                        cantidad_empresas = VALUES(cantidad_empresas), \
                        calificacion_normal = VALUES(calificacion_normal), \
                        calificacion_cpp = VALUES(calificacion_cpp), \
                        calificacion_deficiente = VALUES(calificacion_deficiente), \
                        calificacion_dudoso = VALUES(calificacion_dudoso), \
                        calificacion_perdida = VALUES(calificacion_perdida), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::SbsDetalle => {
                    " ON DUPLICATE KEY UPDATE \
                        fecha_reporte_sbs = VALUES(fecha_reporte_sbs), \
                        cod_sbs = VALUES(cod_sbs), \
                        entidad = VALUES(entidad), \
                        tipo_credito = VALUES(tipo_credito), \
                        condicion = VALUES(condicion), \
                        monto = VALUES(monto), \
                        dias_atraso = VALUES(dias_atraso), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
                SearchDataset::LaboralEssalud => {
                    " ON DUPLICATE KEY UPDATE \
                        periodo = VALUES(periodo), \
                        ruc = VALUES(ruc), \
                        nombre_empresa = VALUES(nombre_empresa), \
                        sueldo = VALUES(sueldo), \
                        situacion = VALUES(situacion), \
                        source_code = VALUES(source_code), \
                        batch_id = VALUES(batch_id), \
                        updated_at = VALUES(updated_at)"
                }
            };
            sql.push_str(update_clause);
        }

        query(AssertSqlSafe(sql))
            .bind(published_at)
            .bind(batch_id)
            .execute(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("gold_insert", e))?;
        Ok(())
    }

    async fn validate_active_search_source(
        &mut self,
        dataset: SearchDataset,
        batch: &BatchRecord,
        lock: bool,
    ) -> Result<(), EtlError> {
        let lock_clause = if lock { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT dataset_source.source_code, \
                    dataset_source.allows_full_replace, \
                    dataset_source.allows_scope_replace, \
                    dataset_source.allows_upsert \
             FROM `{0}`.`import_dataset_source` AS dataset_source \
             INNER JOIN `{0}`.`import_source` AS source \
                 ON source.source_code = dataset_source.source_code \
             WHERE dataset_source.dataset_code = ? \
               AND dataset_source.is_active = 1 \
               AND source.is_active = 1{lock_clause}",
            self.settings.control_database
        );
        let rows = query(AssertSqlSafe(sql))
            .bind(dataset.code())
            .fetch_all(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("gold_source_validation", e))?;

        let expected_src = batch.source_code.as_deref().unwrap_or("");
        if rows.len() != 1 || get_string_col(&rows[0], "source_code") != expected_src {
            return Err(EtlError::Publication(
                "SEARCH Gold exige exactamente una fuente activa y autorizada.".into(),
            ));
        }
        let perm_col = permission_column_for_search(batch)?;
        if get_u64_col(&rows[0], perm_col) != 1 {
            return Err(EtlError::Publication(
                "El modo del batch SEARCH dejó de estar autorizado para la fuente.".into(),
            ));
        }
        Ok(())
    }

    async fn ensure_gold_source_compatible(
        &mut self,
        gold_table: &str,
        source_code: &str,
    ) -> Result<(), EtlError> {
        let sql = format!(
            "SELECT 1 AS found FROM `{}`.`{gold_table}` WHERE source_code <> ? LIMIT 1",
            self.settings.gold_database
        );
        let found = query(AssertSqlSafe(sql))
            .bind(source_code)
            .fetch_optional(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("gold_source_validation", e))?;
        if found.is_some() {
            return Err(EtlError::Publication(
                "Gold SEARCH contiene otra fuente; no existe una política de precedencia.".into(),
            ));
        }
        Ok(())
    }

    async fn acquire_advisory_lock(&mut self, lock_name: &str) -> Result<(), EtlError> {
        let row = query("SELECT GET_LOCK(?, ?) AS lock_acquired")
            .bind(lock_name)
            .bind(self.settings.search_publication_lock_timeout)
            .fetch_one(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("gold_source_validation", e))?;
        let acquired = get_u64_col(&row, "lock_acquired");
        if acquired != 1 {
            return Err(EtlError::Publication(
                "Otra publicación SEARCH del mismo dataset y fuente está activa.".into(),
            ));
        }
        Ok(())
    }

    async fn release_advisory_lock(&mut self, lock_name: &str) -> Result<(), EtlError> {
        query("SELECT RELEASE_LOCK(?) AS lock_released")
            .bind(lock_name)
            .execute(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("release_lock", e))?;
        Ok(())
    }

    async fn count_by_batch(&mut self, sql: String, batch_id: i64) -> Result<u64, EtlError> {
        let row = query(AssertSqlSafe(sql))
            .bind(batch_id)
            .fetch_one(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("count", e))?;
        Ok(get_u64_col(&row, "total"))
    }

    async fn count_query(
        &mut self,
        sql: String,
        params: &[(&str, Option<&str>, Option<i64>)],
    ) -> Result<u64, EtlError> {
        let (ds, src, bid) = params[0];
        let row = query(AssertSqlSafe(sql))
            .bind(ds)
            .bind(src.unwrap_or(""))
            .bind(bid.unwrap_or(0))
            .fetch_one(&mut self.conn)
            .await
            .map_err(|e| map_sqlx_err("count", e))?;
        Ok(get_u64_col(&row, "total"))
    }

    async fn begin_transaction(&mut self) -> Result<(), EtlError> {
        self.connection_phase = "begin";
        self.conn
            .execute("START TRANSACTION")
            .await
            .map_err(|e| map_sqlx_err("begin_transaction", e))?;
        self.connection_phase = "execute";
        Ok(())
    }

    async fn commit_transaction(&mut self) -> Result<(), EtlError> {
        self.connection_phase = "commit";
        self.conn
            .execute("COMMIT")
            .await
            .map_err(|e| map_sqlx_err("commit", e))?;
        self.connection_phase = "ready";
        Ok(())
    }

    async fn rollback_transaction_safely(&mut self) {
        self.connection_phase = "rollback";
        let _ = self.conn.execute("ROLLBACK").await;
        self.connection_phase = "ready";
    }

    pub async fn close(self) -> Result<(), EtlError> {
        self.conn
            .close()
            .await
            .map_err(|e| map_sqlx_err("connection_close", e))
    }
}

fn get_string_col(row: &MySqlRow, col: &str) -> String {
    get_opt_string_col(row, col).unwrap_or_default()
}

fn get_opt_string_col(row: &MySqlRow, col: &str) -> Option<String> {
    if let Ok(v) = row.try_get::<Option<String>, _>(col) {
        return v;
    }
    if let Ok(v) = row.try_get::<Option<Vec<u8>>, _>(col) {
        return v.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    }
    None
}

fn get_opt_i64_col(row: &MySqlRow, col: &str) -> Option<i64> {
    if let Ok(v) = row.try_get::<Option<i64>, _>(col) {
        return v;
    }
    if let Ok(v) = row.try_get::<Option<u64>, _>(col) {
        return v.map(|u| u as i64);
    }
    if let Ok(v) = row.try_get::<Option<i32>, _>(col) {
        return v.map(i64::from);
    }
    if let Ok(v) = row.try_get::<Option<u32>, _>(col) {
        return v.map(i64::from);
    }
    if let Ok(v) = row.try_get::<Option<i16>, _>(col) {
        return v.map(i64::from);
    }
    if let Ok(v) = row.try_get::<Option<u16>, _>(col) {
        return v.map(i64::from);
    }
    None
}

fn get_u64_col(row: &MySqlRow, col: &str) -> u64 {
    if let Ok(v) = row.try_get::<Option<i64>, _>(col) {
        return v.unwrap_or(0).max(0) as u64;
    }
    if let Ok(v) = row.try_get::<Option<u64>, _>(col) {
        return v.unwrap_or(0);
    }
    if let Ok(v) = row.try_get::<Option<i32>, _>(col) {
        return v.unwrap_or(0).max(0) as u64;
    }
    if let Ok(v) = row.try_get::<Option<u32>, _>(col) {
        return u64::from(v.unwrap_or(0));
    }
    if let Ok(v) = row.try_get::<Option<i16>, _>(col) {
        return v.unwrap_or(0).max(0) as u64;
    }
    if let Ok(v) = row.try_get::<Option<u16>, _>(col) {
        return u64::from(v.unwrap_or(0));
    }
    if let Ok(v) = row.try_get::<Option<i8>, _>(col) {
        return v.unwrap_or(0).max(0) as u64;
    }
    if let Ok(v) = row.try_get::<Option<u8>, _>(col) {
        return u64::from(v.unwrap_or(0));
    }
    0
}
