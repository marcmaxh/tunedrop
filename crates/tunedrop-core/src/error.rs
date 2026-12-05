use crate::message::Message;

/// An error with a plain-language message for the user and technical
/// detail for the log / "Save report for Marc".
#[derive(Debug, Clone, thiserror::Error)]
#[error("{} ({detail})", message.key)]
pub struct CoreError {
    pub message: Message,
    pub detail: String,
}

impl CoreError {
    pub fn new(key: &str, detail: impl Into<String>) -> Self {
        Self { message: Message::new(key), detail: detail.into() }
    }

    pub fn is_cancelled(&self) -> bool {
        self.message.key == "error.cancelled"
    }

    pub fn cancelled() -> Self {
        Self::new("error.cancelled", "cancelled by user")
    }
}

pub type Result<T, E = CoreError> = std::result::Result<T, E>;
