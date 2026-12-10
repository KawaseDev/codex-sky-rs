use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Exact macOS `SkyComputerUseError` server error codes (`-10000` .. `-10020`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(i32)]
pub enum ServerErrorCode {
    SenderProcessNotAuthenticated = -10000,
    CouldNotGetRequestData = -10001,
    CouldNotGetRequestTypeName = -10002,
    CouldNotResolveRequestType = -10003,
    UnhandledEvent = -10004,
    UnknownError = -10005,
    AppNotAllowed = -10006,
    RunningApplicationNotFound = -10007,
    AccessibilityError = -10008,
    PermissionsNotGranted = -10009,
    InvalidApp = -10010,
    NoActiveSession = -10011,
    UserStoppedSession = -10012,
    IncompatibleClientVersion = -10013,
    PermissionsPending = -10014,
    BlockedUrl = -10015,
    UserIntervened = -10016,
    CouldNotGetSenderPid = -10017,
    AmbiguousApp = -10018,
    CouldNotGetBootstrapPort = -10019,
    ScreenLocked = -10020,
}

impl ServerErrorCode {
    pub fn from_i32(code: i32) -> Option<Self> {
        match code {
            -10000 => Some(Self::SenderProcessNotAuthenticated),
            -10001 => Some(Self::CouldNotGetRequestData),
            -10002 => Some(Self::CouldNotGetRequestTypeName),
            -10003 => Some(Self::CouldNotResolveRequestType),
            -10004 => Some(Self::UnhandledEvent),
            -10005 => Some(Self::UnknownError),
            -10006 => Some(Self::AppNotAllowed),
            -10007 => Some(Self::RunningApplicationNotFound),
            -10008 => Some(Self::AccessibilityError),
            -10009 => Some(Self::PermissionsNotGranted),
            -10010 => Some(Self::InvalidApp),
            -10011 => Some(Self::NoActiveSession),
            -10012 => Some(Self::UserStoppedSession),
            -10013 => Some(Self::IncompatibleClientVersion),
            -10014 => Some(Self::PermissionsPending),
            -10015 => Some(Self::BlockedUrl),
            -10016 => Some(Self::UserIntervened),
            -10017 => Some(Self::CouldNotGetSenderPid),
            -10018 => Some(Self::AmbiguousApp),
            -10019 => Some(Self::CouldNotGetBootstrapPort),
            -10020 => Some(Self::ScreenLocked),
            _ => None,
        }
    }
}

#[derive(Debug, Error)]
pub enum SkyError {
    #[error("{0}")]
    Validation(String),

    #[error("SkyComputerUseError({code:?}, {error_name}): {message}")]
    ComputerUse {
        code: Option<ServerErrorCode>,
        error_name: String,
        message: String,
        request_type: Option<String>,
    },

    #[error("SkyComputerUseTransportError: {message}")]
    Transport {
        message: String,
        restart: bool,
    },

    #[error("Sky protocol error: {0}")]
    Protocol(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}
