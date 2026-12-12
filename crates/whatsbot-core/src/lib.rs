//! Núcleo del bot: contrato de addons, router, contexto, store y configuración.
//!
//! Es el port a Rust de `internal/core`, `internal/config` e `internal/store`
//! del proyecto Go original, con el mismo comportamiento observable.

pub mod config;
pub mod context;
pub mod error;
pub mod jid;
pub mod log;
pub mod message;
pub mod parse;
pub mod paths;
pub mod router;
pub mod store;
pub mod transport;

pub use context::Context;
pub use error::{CoreError, Result};
pub use jid::Jid;
pub use message::{ContextInfo, Message, ReceivedMessage};
pub use parse::{ParsedCommand, WAKE_WORDS, normalize_command, parse_command, wake_word_command};
pub use router::{Addon, BackgroundFn, Router};
pub use store::{Store, pure_pn};

/// Toma un `Mutex` tolerando el envenenamiento: un pánico previo del hilo que
/// lo tenía no debe dejar el addon muerto para siempre.
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Toma un `RwLock` en lectura tolerando el envenenamiento.
pub fn read<T>(l: &std::sync::RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

/// Toma un `RwLock` en escritura tolerando el envenenamiento.
pub fn write<T>(l: &std::sync::RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

/// Igual que `url.QueryEscape`.
pub fn url_encode(raw: &str) -> String {
    url::form_urlencoded::byte_serialize(raw.as_bytes()).collect()
}
