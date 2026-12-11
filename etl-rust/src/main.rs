use std::collections::HashMap;
use std::process::ExitCode;

use clap::Parser;
use serde_json::json;

use kpdm_etl::cli::{Cli, Commands};
use kpdm_etl::config::Settings;
use kpdm_etl::database::MySqlDatabase;
use kpdm_etl::errors::EtlError;
use kpdm_etl::metrics::{emit_json_event, process_peak_memory_mb};
use kpdm_etl::pipelines::search::{process_search_batch, validate_search_file};
use kpdm_etl::preview::analyze_search_preview;
use kpdm_etl::profiles::search::SearchDataset;
use kpdm_etl::readers::preview_file;
use kpdm_etl::recovery::recover_search_publish;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let mut ctx = serde_json::Map::new();
            ctx.insert(
                "error_type".into(),
                serde_json::Value::from(err.error_type_name()),
            );
            if let Some(code) = err.db_error_code() {
                ctx.insert("error_code".into(), serde_json::Value::from(code));
            }
            if let Some(retryable) = err.is_retryable() {
                ctx.insert("retryable".into(), serde_json::Value::from(retryable));
            }
            if let Some(driver) = err.db_driver() {
                ctx.insert("db_driver".into(), serde_json::Value::from(driver));
            }
            emit_json_event("ERROR", "etl_command_failed", ctx);
            eprintln!("ERROR [{}]: {}", err.error_type_name(), err);
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), EtlError> {
    match cli.command {
        Commands::Version => {
            let supported: Vec<&str> = SearchDataset::ALL.iter().map(|d| d.code()).collect();
            let payload = json!({
                "schema_version": 1,
                "name": env!("CARGO_PKG_NAME"),
                "version": env!("CARGO_PKG_VERSION"),
                "engine": "rust",
                "supported_datasets": supported,
                "target_os": std::env::consts::OS,
                "target_arch": std::env::consts::ARCH,
            });
            println!("{payload}");
            Ok(())
        }
        Commands::Health { env_file } => {
            let settings = Settings::from_environment(env_file.as_deref())?;
            let mut db = MySqlDatabase::connect(settings.clone()).await?;
            let mysql_version = db.health_check().await?;
            db.close().await?;
            let payload = json!({
                "schema_version": 1,
                "status": "ok",
                "engine": "rust",
                "version": env!("CARGO_PKG_VERSION"),
                "mysql_version": mysql_version,
                "storage_root_exists": settings.storage_root.is_dir(),
                "insert_batch_size": settings.insert_batch_size,
            });
            println!("{payload}");
            Ok(())
        }
        Commands::Preview {
            path,
            extension,
            limit,
        } => {
            let mut output = preview_file(&path, &extension, limit)?;
            output.peak_memory_mb = process_peak_memory_mb();
            let rendered = serde_json::to_string(&output).map_err(|e| {
                EtlError::StructuralFile(format!("Error serializando preview: {e}"))
            })?;
            println!("{rendered}");
            Ok(())
        }
        Commands::AnalyzePreview {
            path,
            extension,
            dataset,
            mapping_json,
            limit,
            error_limit,
            errors_out,
        } => {
            let ds = SearchDataset::from_code(&dataset)?;
            let mapping: HashMap<String, String> = match mapping_json {
                Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
                    .map_err(|e| EtlError::StructuralFile(format!("mapping_json inválido: {e}")))?,
                _ => ds
                    .target_fields()
                    .iter()
                    .zip(ds.expected_headers().iter())
                    .map(|(&t, &h)| (t.to_string(), h.to_string()))
                    .collect(),
            };
            let output = analyze_search_preview(
                &path,
                &extension,
                ds,
                &mapping,
                limit,
                error_limit,
                errors_out.as_deref(),
            )?;
            let rendered = serde_json::to_string(&output).map_err(|e| {
                EtlError::StructuralFile(format!("Error serializando analyze-preview: {e}"))
            })?;
            println!("{rendered}");
            Ok(())
        }
        Commands::Validate {
            path,
            extension,
            dataset,
        } => {
            let ds = SearchDataset::from_code(&dataset)?;
            let output = validate_search_file(&path, &extension, ds)?;
            let rendered = serde_json::to_string(&output).map_err(|e| {
                EtlError::StructuralFile(format!("Error serializando validación: {e}"))
            })?;
            println!("{rendered}");
            Ok(())
        }
        Commands::Process { batch_id, env_file } => {
            let settings = Settings::from_environment(env_file.as_deref())?;
            let mut db = MySqlDatabase::connect(settings.clone()).await?;
            let res = process_search_batch(&mut db, &settings, batch_id).await;
            let _ = db.close().await;
            let result = res?;
            let payload = json!({
                "schema_version": 1,
                "event": "search_batch_completed",
                "batch_id": result.batch_id,
                "status": result.status,
                "filas_archivo": result.stats.file_rows,
                "filas_insertadas": result.stats.inserted_rows,
                "filas_duplicadas": result.stats.duplicate_rows,
                "filas_error": result.stats.error_rows,
                "scope_count": result.stats.scope_count,
            });
            println!("{payload}");
            Ok(())
        }
        Commands::RecoverPublish { batch_id, env_file } => {
            let settings = Settings::from_environment(env_file.as_deref())?;
            let mut db = MySqlDatabase::connect(settings).await?;
            let res = recover_search_publish(&mut db, batch_id).await;
            let _ = db.close().await;
            let result = res?;
            let payload = json!({
                "schema_version": 1,
                "event": "search_recovery_completed",
                "batch_id": result.batch_id,
                "status": result.status,
                "filas_archivo": result.stats.file_rows,
                "filas_insertadas": result.stats.inserted_rows,
                "scope_count": result.stats.scope_count,
            });
            println!("{payload}");
            Ok(())
        }
    }
}
