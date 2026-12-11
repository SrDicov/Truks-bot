//! `.blue`: ejercicios de integrales aleatorios. Réplica de `addons/blue.go`.

use std::path::PathBuf;
use std::time::Duration;

use whatsbot_core::{Addon, Context, Result, paths};

use crate::shared::{RateLimiter, imagen_aleatoria};

/// Addon de ejercicios de integrales.
pub struct Blue {
    limite: RateLimiter,
    dir: PathBuf,
}

impl Blue {
    /// Addon con el directorio real y su límite.
    pub fn new() -> Self {
        Self {
            limite: RateLimiter::new(4, Duration::from_secs(10 * 60)),
            dir: paths::data_path(&["assets", "blue"]),
        }
    }

    /// Addon con directorio y límite inyectados (tests).
    pub fn with(dir: impl Into<PathBuf>, limite: RateLimiter) -> Self {
        Self {
            limite,
            dir: dir.into(),
        }
    }
}

impl Default for Blue {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Blue {
    fn commands(&self) -> Vec<String> {
        vec!["blue".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !self.limite.allow(&ctx.sender_jid().to_string()) {
            return ctx.react("❌");
        }
        let Some(ruta) = imagen_aleatoria(&self.dir) else {
            return ctx.reply("No hay ejercicios");
        };
        let data = match std::fs::read(&ruta) {
            Ok(data) => data,
            Err(err) => {
                tracing::error!(error = %err, "blue: no se pudo leer la imagen");
                return ctx.react("❌");
            }
        };
        if let Err(err) = ctx.send_image(&data, "Unas integrales?") {
            tracing::error!(error = %err, "blue: no se pudo enviar la imagen");
            return ctx.react("❌");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;

    fn limite() -> RateLimiter {
        RateLimiter::new(4, Duration::from_secs(600))
    }

    #[test]
    fn blue_commands() {
        assert_eq!(Blue::new().commands(), vec!["blue".to_string()]);
    }

    #[test]
    fn blue_sin_imagenes() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        Blue::with(dir.path(), limite())
            .handle(&c.ctx("blue", &[]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("No hay ejercicios"));
    }

    #[test]
    fn blue_envia_imagen() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ejercicio.png"), b"png").unwrap();
        let c = Arc::new(Capture::default());
        Blue::with(dir.path(), limite())
            .handle(&c.ctx("blue", &[]))
            .unwrap();
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].image.as_ref().unwrap().caption.as_deref(),
            Some("Unas integrales?")
        );
    }
}
