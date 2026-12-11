//! Registro de logs inyectable, equivalente a `slog.Logger`.

use std::sync::Arc;

/// Función de log: recibe una línea ya formateada.
pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

/// Logger por defecto: emite por `tracing` a nivel error.
pub fn default_logger() -> LogFn {
    Arc::new(|line| tracing::error!("{line}"))
}

/// Logger que descarta todo (útil en tests).
pub fn silent_logger() -> LogFn {
    Arc::new(|_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loggers_basicos() {
        let silencioso = silent_logger();
        silencioso("no debe imprimirse");
        let por_defecto = default_logger();
        por_defecto("mensaje de prueba del logger");
    }
}
