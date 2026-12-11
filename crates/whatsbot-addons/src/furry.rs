//! `.furry`: imágenes aleatorias. Réplica de `addons/furry.go`.

use std::path::PathBuf;
use std::time::Duration;

use whatsbot_core::{Addon, Context, Result, paths};

use crate::shared::{RateLimiter, imagen_aleatoria};

/// Addon de imágenes furry.
pub struct Furry {
    limite: RateLimiter,
    dir: PathBuf,
}

impl Furry {
    /// Addon con el directorio real y su límite.
    pub fn new() -> Self {
        Self {
            limite: RateLimiter::new(4, Duration::from_secs(10 * 60)),
            dir: paths::data_path(&["assets", "furry"]),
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

impl Default for Furry {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Furry {
    fn commands(&self) -> Vec<String> {
        vec!["furry".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !self.limite.allow(&ctx.sender_jid().to_string()) {
            return ctx.react("❌");
        }
        let Some(ruta) = imagen_aleatoria(&self.dir) else {
            return ctx.reply("No hay imágenes");
        };
        let data = match std::fs::read(&ruta) {
            Ok(data) => data,
            Err(err) => {
                tracing::error!(error = %err, "furry: no se pudo leer la imagen");
                return ctx.react("❌");
            }
        };
        if let Err(err) = ctx.send_image(&data, "Que tal unos furros?") {
            tracing::error!(error = %err, "furry: no se pudo enviar la imagen");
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
    fn furry_commands() {
        assert_eq!(Furry::new().commands(), vec!["furry".to_string()]);
    }

    #[test]
    fn furry_sin_imagenes() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        Furry::with(dir.path(), limite())
            .handle(&c.ctx("furry", &[]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("No hay imágenes"));
    }

    #[test]
    fn furry_envia_imagen() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("f.jpg"), b"jpg").unwrap();
        let c = Arc::new(Capture::default());
        Furry::with(dir.path(), limite())
            .handle(&c.ctx("furry", &[]))
            .unwrap();
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].image.as_ref().unwrap().caption.as_deref(),
            Some("Que tal unos furros?")
        );
    }
}
