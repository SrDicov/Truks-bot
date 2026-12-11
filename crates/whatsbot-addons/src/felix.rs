//! `.felix`: audio divertido de Felix. Réplica de `addons/felix.go`.

use std::path::PathBuf;
use std::time::Duration;

use whatsbot_core::{Addon, Context, Result, paths};

use crate::shared::RateLimiter;

/// Addon del audio de Felix.
pub struct Felix {
    limite: RateLimiter,
    ruta: PathBuf,
}

impl Felix {
    /// Addon con la ruta real y su límite.
    pub fn new() -> Self {
        Self {
            limite: RateLimiter::new(4, Duration::from_secs(10 * 60)),
            ruta: paths::data_path(&["assets", "audios", "felix.mp3"]),
        }
    }

    /// Addon con ruta y límite inyectados (tests).
    pub fn with(ruta: impl Into<PathBuf>, limite: RateLimiter) -> Self {
        Self {
            limite,
            ruta: ruta.into(),
        }
    }
}

impl Default for Felix {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Felix {
    fn commands(&self) -> Vec<String> {
        vec!["felix".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !self.limite.allow(&ctx.sender_jid().to_string()) {
            return ctx.react("❌");
        }
        let data = match std::fs::read(&self.ruta) {
            Ok(data) => data,
            Err(_) => return ctx.reply("El audio de Felix no está disponible."),
        };
        if let Err(err) = ctx.send_audio(&data, "audio/mp4", false, 0) {
            tracing::error!(error = %err, "felix: no se pudo enviar el audio");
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
    fn felix_commands() {
        assert_eq!(Felix::new().commands(), vec!["felix".to_string()]);
    }

    #[test]
    fn felix_sin_audio() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        Felix::with(dir.path().join("no-existe.mp3"), limite())
            .handle(&c.ctx("felix", &[]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("no está disponible"));
    }

    #[test]
    fn felix_envia_audio() {
        let dir = tempfile::tempdir().unwrap();
        let ruta = dir.path().join("felix.mp3");
        std::fs::write(&ruta, b"mp3").unwrap();
        let c = Arc::new(Capture::default());
        Felix::with(&ruta, limite())
            .handle(&c.ctx("felix", &[]))
            .unwrap();
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].audio.as_ref().unwrap().mimetype.as_deref(),
            Some("audio/mp4")
        );
    }
}
