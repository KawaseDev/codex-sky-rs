use thiserror::Error;

#[derive(Debug, Error)]
pub enum CuaError {
    #[error("{0}")]
    Validation(String),

    #[error("{0}")]
    Unsupported(String),

    #[error("{0}")]
    Rpc(String),

    #[error("{0}")]
    State(String),

    #[error("{0}")]
    NotFound(String),

    #[error("Sky error: {0}")]
    Sky(#[from] sky_protocol::SkyError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("URL error: {0}")]
    Url(#[from] url::ParseError),

    #[error(transparent)]
    Other(#[from] anyhow::Error),
}
