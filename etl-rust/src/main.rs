use std::process::ExitCode;

use clap::Parser;
use serde_json::{Map, Value};

use kpdm_etl::cli::{Cli, Commands};
use kpdm_etl::config::Settings;
use kpdm_etl::database::MySqlDatabase;
use kpdm_etl::errors::EtlError;
use kpdm_etl::metrics::emit_json_event;
use kpdm_etl::pipelines::personas::{process_personas_batch, validate_personas_file};
use kpdm_etl::readers::preview_file;
use kpdm_etl::recovery::recover_personas_publish;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Commands::Version => {
            let mut ctx = Map::new();
            ctx.insert("engine".into(), Value::from("rust"));
            ctx.insert("version".into(), Value::from(env!("CARGO_PKG_VERSION")));
            ctx.insert("schema_version".into(), Value::from(1));
            emit_json_event("INFO", "version", ctx);
            ExitCode::SUCCESS
        }

        Commands::Health { env_file } => match run_health(env_file.as_deref()).await {
            Ok(mysql_version) => {
                let mut ctx = Map::new();
                ctx.insert("status".into(), Value::from("ok"));
                ctx.insert("engine".into(), Value::from("rust"));
                ctx.insert("mysql_version".into(), Value::from(mysql_version));
                emit_json_event("INFO", "health_ok", ctx);
                ExitCode::SUCCESS
            }
            Err(err) => {
                emit_error_event(None, "health", &err);
                ExitCode::FAILURE
            }
        },

        Commands::Preview {
            path,
            extension,
            limit,
        } => match preview_file(&path, &extension, limit) {
            Ok(output) => {
                if let Ok(json) = serde_json::to_string(&output) {
                    println!("{json}");
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                emit_error_event(None, "preview", &err);
                ExitCode::FAILURE
            }
        },

        Commands::Validate {
            path,
            extension,
            dataset,
        } => {
            if !dataset.eq_ignore_ascii_case("PERSONAS") {
                let err = EtlError::StructuralFile(format!(
                    "Dataset no soportado por kpdm-etl validate: {dataset}"
                ));
                emit_error_event(None, "validate", &err);
                return ExitCode::FAILURE;
            }
            match validate_personas_file(&path, &extension) {
                Ok(output) => {
                    if let Ok(json) = serde_json::to_string(&output) {
                        println!("{json}");
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    emit_error_event(None, "validate", &err);
                    ExitCode::FAILURE
                }
            }
        }

        Commands::Process { batch_id, env_file } => {
            if batch_id < 1 {
                let err = EtlError::Configuration("batch-id debe ser mayor que cero".to_string());
                emit_error_event(Some(batch_id), "worker", &err);
                return ExitCode::FAILURE;
            }
            run_process(batch_id, env_file.as_deref(), false).await
        }

        Commands::RecoverPublish { batch_id, env_file } => {
            if batch_id < 1 {
                let err = EtlError::Configuration("batch-id debe ser mayor que cero".to_string());
                emit_error_event(Some(batch_id), "recovery_preflight", &err);
                return ExitCode::FAILURE;
            }
            run_process(batch_id, env_file.as_deref(), true).await
        }
    }
}

async fn run_health(env_file: Option<&std::path::Path>) -> Result<String, EtlError> {
    let settings = Settings::from_environment(env_file)?;
    let mut db = MySqlDatabase::connect(settings).await?;
    let version = db.health_check().await?;
    db.close().await?;
    Ok(version)
}

async fn run_process(
    batch_id: i64,
    env_file: Option<&std::path::Path>,
    publish_only: bool,
) -> ExitCode {
    let mut stage = if publish_only {
        "recovery_connection"
    } else {
        "worker"
    };

    let settings = match Settings::from_environment(env_file) {
        Ok(s) => s,
        Err(err) => {
            emit_error_event(Some(batch_id), stage, &err);
            return ExitCode::FAILURE;
        }
    };

    let mut db = match MySqlDatabase::connect(settings.clone()).await {
        Ok(db) => db,
        Err(err) => {
            emit_error_event(Some(batch_id), stage, &err);
            return ExitCode::FAILURE;
        }
    };

    if publish_only {
        stage = "recovery_preflight";
    }

    let result = if publish_only {
        recover_personas_publish(&mut db, batch_id).await
    } else {
        process_personas_batch(&mut db, &settings, batch_id).await
    };

    let mut exit_code = match result {
        Ok(res) => {
            let mut ctx = Map::new();
            ctx.insert("batch_id".into(), Value::from(res.batch_id));
            ctx.insert("estado".into(), Value::from(res.status));
            ctx.insert("filas_procesadas".into(), Value::from(res.stats.file_rows));
            ctx.insert(
                "filas_insertadas".into(),
                Value::from(res.stats.inserted_rows),
            );
            ctx.insert("filas_error".into(), Value::from(res.stats.error_rows));
            emit_json_event("INFO", "worker_completed", ctx);
            ExitCode::SUCCESS
        }
        Err(err) => {
            let err_stage = match &err {
                EtlError::SearchRecovery { stage: s, .. } => s.as_str(),
                _ => stage,
            };
            emit_error_event(Some(batch_id), err_stage, &err);
            ExitCode::FAILURE
        }
    };

    if let Err(close_err) = db.close().await {
        let mut ctx = Map::new();
        ctx.insert("batch_id".into(), Value::from(batch_id));
        ctx.insert(
            "stage".into(),
            Value::from(if publish_only {
                "recovery_connection_close"
            } else {
                "connection_close"
            }),
        );
        ctx.insert(
            "error_type".into(),
            Value::from(close_err.error_type_name()),
        );
        ctx.insert("db_driver".into(), Value::from("sqlx_mysql"));
        emit_json_event("ERROR", "worker_connection_cleanup_failed", ctx);
        exit_code = ExitCode::FAILURE;
    }

    exit_code
}

fn emit_error_event(batch_id: Option<i64>, stage: &str, err: &EtlError) {
    let event_name = if err.is_rejected() {
        "worker_rejected"
    } else {
        "worker_crashed"
    };
    let mut ctx = Map::new();
    if let Some(id) = batch_id {
        ctx.insert("batch_id".into(), Value::from(id));
    }
    ctx.insert("stage".into(), Value::from(stage));
    ctx.insert("error_type".into(), Value::from(err.error_type_name()));
    ctx.insert(
        "error_code".into(),
        match err.db_error_code() {
            Some(c) => Value::from(c),
            None => Value::Null,
        },
    );
    ctx.insert(
        "db_driver".into(),
        match err.db_driver() {
            Some(d) => Value::from(d),
            None => Value::Null,
        },
    );
    ctx.insert("connection_phase".into(), Value::Null);
    ctx.insert(
        "retryable".into(),
        match err.is_retryable() {
            Some(r) => Value::from(r),
            None => Value::Null,
        },
    );
    emit_json_event("ERROR", event_name, ctx);
}
