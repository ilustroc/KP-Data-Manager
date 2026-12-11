use thiserror::Error;

#[derive(Debug, Error)]
pub enum EtlError {
    #[error("{0}")]
    Configuration(String),

    #[error("{0}")]
    BatchNotFound(String),

    #[error("{0}")]
    BatchState(String),

    #[error("{0}")]
    FileSecurity(String),

    #[error("{0}")]
    StructuralFile(String),

    #[error("{0}")]
    FieldNormalization(String),

    #[error("{message}")]
    Database {
        stage: String,
        message: String,
        error_code: Option<u32>,
        retryable: bool,
    },

    #[error("{0}")]
    Publication(String),

    #[error("Recovery failed at stage {stage}: {message}")]
    SearchRecovery {
        stage: String,
        error_type: String,
        message: String,
        error_code: Option<u32>,
        retryable: Option<bool>,
    },
}

impl EtlError {
    pub fn error_type_name(&self) -> &'static str {
        match self {
            Self::Configuration(_) => "ConfigurationError",
            Self::BatchNotFound(_) => "BatchNotFoundError",
            Self::BatchState(_) => "BatchStateError",
            Self::FileSecurity(_) => "FileSecurityError",
            Self::StructuralFile(_) => "StructuralFileError",
            Self::FieldNormalization(_) => "FieldNormalizationError",
            Self::Database { .. } => "DatabaseError",
            Self::Publication(_) => "PublicationError",
            Self::SearchRecovery { .. } => "SearchRecoveryError",
        }
    }

    pub fn is_rejected(&self) -> bool {
        matches!(
            self,
            Self::Configuration(_)
                | Self::BatchNotFound(_)
                | Self::BatchState(_)
                | Self::FileSecurity(_)
                | Self::StructuralFile(_)
                | Self::FieldNormalization(_)
        )
    }

    pub fn db_error_code(&self) -> Option<u32> {
        match self {
            Self::Database { error_code, .. } | Self::SearchRecovery { error_code, .. } => {
                *error_code
            }
            _ => None,
        }
    }

    pub fn is_retryable(&self) -> Option<bool> {
        match self {
            Self::Database { retryable, .. } => Some(*retryable),
            Self::SearchRecovery { retryable, .. } => *retryable,
            _ => None,
        }
    }

    pub fn db_driver(&self) -> Option<&'static str> {
        match self {
            Self::Database { .. } => Some("sqlx_mysql"),
            Self::SearchRecovery {
                error_code: Some(_),
                ..
            } => Some("sqlx_mysql"),
            _ => None,
        }
    }
}
