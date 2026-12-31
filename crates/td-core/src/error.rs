use thiserror::Error;

#[derive(Debug, Error)]
pub enum TdError {
    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Already exists: {0}")]
    AlreadyExists(String),

    #[error("Is a directory: {0}")]
    IsDirectory(String),

    #[error("Not a directory: {0}")]
    NotDirectory(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Invalid path or argument: {0}")]
    InvalidInput(String),

    #[error("Transfer cancelled")]
    Cancelled,

    #[error("Telegram rate limit (FloodWait): retry after {seconds}s")]
    FloodWait { seconds: u64 },

    #[error("Encryption error: {0}")]
    Crypto(String),

    #[error("Authentication required: {0}")]
    AuthRequired(String),

    #[error("Mount error: {0}")]
    Mount(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Storage error: {0}")]
    Storage(String),
}

impl TdError {
    /// Maps domain errors to appropriate HTTP/WebDAV status codes.
    pub fn http_status(&self) -> http::StatusCode {
        match self {
            TdError::NotFound(_) => http::StatusCode::NOT_FOUND,
            TdError::AlreadyExists(_) => http::StatusCode::PRECONDITION_FAILED,
            TdError::IsDirectory(_) => http::StatusCode::METHOD_NOT_ALLOWED,
            TdError::NotDirectory(_) => http::StatusCode::CONFLICT,
            TdError::PermissionDenied(_) => http::StatusCode::FORBIDDEN,
            TdError::InvalidInput(_) => http::StatusCode::BAD_REQUEST,
            TdError::Cancelled => http::StatusCode::from_u16(499).unwrap_or(http::StatusCode::REQUEST_TIMEOUT),
            TdError::FloodWait { .. } => http::StatusCode::TOO_MANY_REQUESTS,
            TdError::AuthRequired(_) => http::StatusCode::UNAUTHORIZED,
            _ => http::StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

pub type TdResult<T> = Result<T, TdError>;
