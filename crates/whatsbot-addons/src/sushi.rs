//! `.sushi`: fotos aleatorias de Sushi el gato. Réplica de `addons/sushi.go`.

use std::path::PathBuf;
use std::time::Duration;

use whatsbot_core::{Addon, Context, Result, paths};

use crate::shared::{RateLimiter, imagen_aleatoria};

const SIN_IMAGENES: &str = "No hay imágenes de Sushi";
const ERROR_IMAGEN: &str = "Ocurrió un error cargando las imágenes 😿";

/// Addon de fotos de Sushi.
pub struct Sushi {
    limite: RateLimiter,
    dir: PathBuf,
}

impl Sushi {
    /// Addon con el directorio real y su límite.
    pub fn new() -> Self {
        Self {
            limite: RateLimiter::new(4, Duration::from_secs(10 * 60)),
            dir: paths::data_path(&["assets", "img_sushi"]),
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

impl Default for Sushi {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Sushi {
    fn commands(&self) -> Vec<String> {
        vec!["sushi".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !self.limite.allow(&ctx.sender_jid().to_string()) {
            return ctx.react("❌");
        }
        let Some(ruta) = imagen_aleatoria(&self.dir) else {
            return ctx.reply(SIN_IMAGENES);
        };
        let data = match std::fs::read(&ruta) {
            Ok(data) => data,
            Err(err) => {
                tracing::error!(error = %err, "sushi: no se pudo leer la imagen");
                return ctx.reply(ERROR_IMAGEN);
            }
        };
        if let Err(err) = ctx.send_image(&data, "Miau!") {
            tracing::error!(error = %err, "sushi: no se pudo enviar la imagen");
            return ctx.reply(ERROR_IMAGEN);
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
    fn sushi_commands() {
        assert_eq!(Sushi::new().commands(), vec!["sushi".to_string()]);
    }

    #[test]
    fn sushi_sin_imagenes() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        Sushi::with(dir.path(), limite())
            .handle(&c.ctx("sushi", &[]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains(SIN_IMAGENES));
    }

    #[test]
    fn sushi_envia_imagen() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("s.png"), b"png").unwrap();
        let c = Arc::new(Capture::default());
        Sushi::with(dir.path(), limite())
            .handle(&c.ctx("sushi", &[]))
            .unwrap();
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].image.as_ref().unwrap().caption.as_deref(),
            Some("Miau!")
        );
    }
}
