//! Error común del núcleo.

/// Error del núcleo del bot.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    /// No hay addon registrado para el comando.
    #[error("comando desconocido")]
    UnknownCommand,
    /// Error de negocio con mensaje libre.
    #[error("{0}")]
    Message(String),
    /// Fallo de entrada/salida.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Fallo de serialización/deserialización JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Alias de resultado del núcleo.
pub type Result<T> = std::result::Result<T, CoreError>;
