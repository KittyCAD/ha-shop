#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("record not found")]
    NotFound,
    #[error("record changed, refresh and retry")]
    Revision,
    #[error("a current If-Match revision is required")]
    Precondition,
    #[error("file or local catalog storage limit exceeded")]
    Capacity,
    #[error("local file storage unavailable")]
    Storage(#[from] std::io::Error),
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("invalid stored data")]
    Encoding(#[from] serde_json::Error),
    #[error("database migration failed")]
    Migration(#[from] sqlx::migrate::MigrateError),
}

impl From<Error> for dropshot::HttpError {
    fn from(error: Error) -> Self {
        use dropshot::ClientErrorStatusCode as Status;
        let (status, code) = match error {
            Error::Invalid(_) => (Status::BAD_REQUEST, "invalid_input"),
            Error::Conflict(_) => (Status::CONFLICT, "conflict"),
            Error::NotFound => (Status::NOT_FOUND, "not_found"),
            Error::Revision => (Status::PRECONDITION_FAILED, "revision_conflict"),
            Error::Precondition => (Status::PRECONDITION_REQUIRED, "revision_required"),
            Error::Capacity => (Status::PAYLOAD_TOO_LARGE, "asset_limit"),
            _ => return Self::for_internal_error(error.to_string()),
        };
        Self::for_client_error(Some(code.into()), status, error.to_string())
    }
}
