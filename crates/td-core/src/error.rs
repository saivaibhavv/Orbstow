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

    #[error("Telegram asked us to slow down. Retrying in {seconds}s")]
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

    #[error("The Telegram channel was deleted or is no longer accessible ({0})")]
    ChannelMissing(String),

    #[error("Parent folder does not exist: {0}")]
    ParentMissing(String),

    #[error("Telegram is unreachable: {0}")]
    Offline(String),

    /// Telegram dropped the uploaded blocks before they became a message. Start the part again.
    #[error("Telegram discarded the partial upload")]
    UploadExpired,

    #[error("Telegram does not allow this account to create more channels right now")]
    ChannelLimit,

    /// The disk of this PC returned other data than was written.
    #[error("The copy of this file on this PC is damaged. Save the file again.")]
    LocalCopyDamaged,

    #[error("Not enough free disk space to accept this file")]
    DiskFull,
}

impl TdError {
    /// The error as shown in the window: a sentence without technical prefixes or full paths.
    pub fn user_message(&self) -> String {
        let name = |p: &str| match p.strip_prefix('/') {
            Some(rest) => format!("“{}”", rest.rsplit('/').next().unwrap_or(rest)),
            None => p.to_string(),
        };
        match self {
            TdError::NotFound(p) if p.starts_with('/') => format!("{} no longer exists", name(p)),
            TdError::ParentMissing(p) => format!("The folder {} no longer exists", name(p)),
            TdError::AlreadyExists(p) => format!("{} already exists here", name(p)),
            TdError::IsDirectory(p) => format!("{} is a folder", name(p)),
            TdError::NotDirectory(p) => format!("{} is not a folder", name(p)),
            TdError::NotFound(s)
            | TdError::PermissionDenied(s)
            | TdError::InvalidInput(s)
            | TdError::Crypto(s)
            | TdError::AuthRequired(s)
            | TdError::Mount(s)
            | TdError::Storage(s) => s.clone(),
            TdError::Offline(_) => "Telegram cannot be reached right now. Check your internet connection.".into(),
            TdError::ChannelMissing(_) => "This folder's channel was deleted on Telegram".into(),
            TdError::FloodWait { seconds } => {
                let (n, unit) = match seconds {
                    0..=119 => (*seconds, "seconds"),
                    120..=7199 => (seconds.div_ceil(60), "minutes"),
                    _ => (seconds.div_ceil(3600), "hours"),
                };
                format!("Telegram asks to wait {n} {unit}")
            }
            e => e.to_string(),
        }
    }

    /// Short name of the kind of error, for code that reacts to it.
    pub fn code(&self) -> &'static str {
        match self {
            TdError::NotFound(_) | TdError::ParentMissing(_) => "not-found",
            TdError::AlreadyExists(_) => "exists",
            TdError::PermissionDenied(_) => "refused",
            TdError::InvalidInput(_) | TdError::IsDirectory(_) | TdError::NotDirectory(_) => "invalid",
            TdError::AuthRequired(_) => "auth",
            TdError::Offline(_) => "offline",
            TdError::FloodWait { .. } => "wait",
            _ => "failed",
        }
    }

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
            // 409 tells WebDAV clients to create the parent first.
            TdError::ParentMissing(_) => http::StatusCode::CONFLICT,
            TdError::Offline(_) | TdError::AuthRequired(_) => http::StatusCode::SERVICE_UNAVAILABLE,
            TdError::DiskFull => http::StatusCode::INSUFFICIENT_STORAGE,
            _ => http::StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

pub type TdResult<T> = Result<T, TdError>;
