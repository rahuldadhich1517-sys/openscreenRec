use thiserror::Error;

#[derive(Error, Debug)]
pub enum AppError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("Win32 error ({code:#x}): {message}")]
    Win32 { code: u32, message: String },

    #[error("Invalid state transition from {from:?} via {action:?}")]
    InvalidStateTransition {
        from: String,
        action: String,
    },

    #[error("Display error: {0}")]
    Display(String),

    #[error("Capture error: {0}")]
    Capture(String),

    #[error("Encoder error: {0}")]
    Encoder(String),

    #[error("Hotkey error: {0}")]
    Hotkey(String),

    #[error("Audio error: {0}")]
    Audio(String),

    #[error("Invalid geometry: {0}")]
    Geometry(String),

    #[error("Security violation: {0}")]
    SecurityViolation(String),

    #[error("Library error: {0}")]
    Library(String),
}

pub type AppResult<T> = Result<T, AppError>;
