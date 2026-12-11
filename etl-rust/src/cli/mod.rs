use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "kpdm-etl",
    version,
    about = "KP-Data-Manager V2 native Rust ETL engine"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Muestra la versión y metadata de compilación del motor Rust.
    Version,

    /// Verifica configuración de entorno y conectividad MySQL 8.0.
    Health {
        #[arg(long)]
        env_file: Option<PathBuf>,
    },

    /// Genera un preview streaming (early-stop) de un archivo CSV o XLSX.
    Preview {
        #[arg(long)]
        path: PathBuf,
        #[arg(long)]
        extension: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },

    /// Valida estructural y funcionalmente un archivo local sin escribir en MySQL.
    Validate {
        #[arg(long)]
        path: PathBuf,
        #[arg(long)]
        extension: String,
        #[arg(long, default_value = "PERSONAS")]
        dataset: String,
    },

    /// Procesa un batch SEARCH PERSONAS completo (Bronze -> Silver -> Gold).
    Process {
        #[arg(long)]
        batch_id: i64,
        #[arg(long)]
        env_file: Option<PathBuf>,
    },

    /// Recupera la publicación Gold (publish-only) de un batch SEARCH PERSONAS.
    RecoverPublish {
        #[arg(long)]
        batch_id: i64,
        #[arg(long)]
        env_file: Option<PathBuf>,
    },
}
