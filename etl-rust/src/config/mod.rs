use std::env;
use std::path::{Path, PathBuf};

use crate::errors::EtlError;

const FORBIDDEN_DB_USERS: &[&str] = &["root", "jesus_admin", "kp_data_manager_app"];

#[derive(Debug, Clone)]
pub struct Settings {
    pub db_host: String,
    pub db_port: u16,
    pub db_username: String,
    pub db_password: String,
    pub db_connect_timeout: u64,
    pub db_read_timeout: u64,
    pub db_write_timeout: u64,
    pub search_publication_lock_timeout: u64,
    pub control_database: String,
    pub bronze_database: String,
    pub silver_database: String,
    pub gold_database: String,
    pub storage_root: PathBuf,
    pub insert_batch_size: usize,
    pub progress_update_every: usize,
    pub allow_zero_amount: bool,
    pub error_value_max_length: usize,
    pub log_level: String,
}

impl Settings {
    pub fn from_environment(env_file: Option<&Path>) -> Result<Self, EtlError> {
        if let Some(path) = env_file {
            let _ = dotenvy::from_path(path);
        } else {
            let _ = dotenvy::dotenv();
        }

        let username = env::var("ETL_DB_USERNAME")
            .unwrap_or_default()
            .trim()
            .to_string();
        if username.is_empty() {
            return Err(EtlError::Configuration(
                "ETL_DB_USERNAME es obligatorio.".to_string(),
            ));
        }
        let lower_user = username.to_ascii_lowercase();
        if FORBIDDEN_DB_USERS.contains(&lower_user.as_str()) {
            return Err(EtlError::Configuration(
                "ETL_DB_USERNAME debe ser un usuario ETL independiente.".to_string(),
            ));
        }

        let db_host = env::var("ETL_DB_HOST")
            .unwrap_or_else(|_| "127.0.0.1".to_string())
            .trim()
            .to_string();
        let db_port_u64 = positive_u64("ETL_DB_PORT", 3306)?;
        let db_port = u16::try_from(db_port_u64).map_err(|_| {
            EtlError::Configuration("ETL_DB_PORT fuera de rango válido.".to_string())
        })?;

        let storage_root_raw = env::var("ETL_IMPORT_STORAGE_ROOT").unwrap_or_else(|_| {
            env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("storage")
                .join("app")
                .join("private")
                .join("imports")
                .to_string_lossy()
                .into_owned()
        });
        let storage_root_path = PathBuf::from(storage_root_raw);
        let base_dir = env_file
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let storage_root = if storage_root_path.is_absolute() {
            storage_root_path
        } else {
            base_dir.join(storage_root_path)
        };

        Ok(Self {
            db_host,
            db_port,
            db_username: username,
            db_password: env::var("ETL_DB_PASSWORD").unwrap_or_default(),
            db_connect_timeout: positive_u64("ETL_DB_CONNECT_TIMEOUT", 15)?,
            db_read_timeout: positive_u64("ETL_DB_READ_TIMEOUT", 600)?,
            db_write_timeout: positive_u64("ETL_DB_WRITE_TIMEOUT", 600)?,
            search_publication_lock_timeout: positive_u64(
                "ETL_SEARCH_PUBLICATION_LOCK_TIMEOUT",
                10,
            )?,
            control_database: database_identifier("ETL_CONTROL_DATABASE", "kp_control")?,
            bronze_database: database_identifier("ETL_BRONZE_DATABASE", "kp_bronze")?,
            silver_database: database_identifier("ETL_SILVER_DATABASE", "kp_silver")?,
            gold_database: database_identifier("ETL_GOLD_DATABASE", "kp_gold")?,
            storage_root,
            insert_batch_size: positive_usize("ETL_INSERT_BATCH_SIZE", 5000)?,
            progress_update_every: positive_usize("ETL_PROGRESS_UPDATE_EVERY", 5000)?,
            allow_zero_amount: boolean_env("ETL_ALLOW_ZERO_AMOUNT", true)?,
            error_value_max_length: positive_usize("ETL_ERROR_VALUE_MAX_LENGTH", 500)?,
            log_level: env::var("ETL_LOG_LEVEL")
                .unwrap_or_else(|_| "INFO".to_string())
                .to_ascii_uppercase(),
        })
    }
}

fn positive_u64(name: &str, default: u64) -> Result<u64, EtlError> {
    match env::var(name) {
        Ok(raw) => {
            let value = raw.trim().parse::<u64>().map_err(|_| {
                EtlError::Configuration(format!("{name} debe ser un entero positivo."))
            })?;
            if value < 1 {
                return Err(EtlError::Configuration(format!(
                    "{name} debe ser un entero positivo."
                )));
            }
            Ok(value)
        }
        Err(_) => Ok(default),
    }
}

fn positive_usize(name: &str, default: usize) -> Result<usize, EtlError> {
    let value = positive_u64(name, default as u64)?;
    usize::try_from(value)
        .map_err(|_| EtlError::Configuration(format!("{name} excede el tamaño máximo.")))
}

fn boolean_env(name: &str, default: bool) -> Result<bool, EtlError> {
    match env::var(name) {
        Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            _ => Err(EtlError::Configuration(format!(
                "{name} debe ser true o false."
            ))),
        },
        Err(_) => Ok(default),
    }
}

pub fn database_identifier(name: &str, default: &str) -> Result<String, EtlError> {
    let value = env::var(name)
        .unwrap_or_else(|_| default.to_string())
        .trim()
        .to_string();
    if value.is_empty()
        || !value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err(EtlError::Configuration(format!(
            "{name} contiene un identificador MySQL inválido."
        )));
    }
    Ok(value)
}
