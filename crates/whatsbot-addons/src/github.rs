//! `.git` / `.github` / `.repo`: enlace del repositorio. Réplica de `addons/github.go`.

use whatsbot_core::{Addon, Context, Message, Result};

const GITHUB_REPO_URL: &str = "https://github.com/k4wai1/WhatsBotOnMySelf";

/// Addon del enlace del repositorio.
pub struct Github;

impl Addon for Github {
    fn commands(&self) -> Vec<String> {
        vec!["git".into(), "github".into(), "repo".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if let Err(err) = ctx.react("🚀") {
            tracing::error!(error = %err, "github: no se pudo reaccionar");
            let _ = ctx.react("❌");
            return Ok(());
        }

        let text = format!("🤖 *WhatsBotOnMySelf*\n\n🔗 {GITHUB_REPO_URL}");
        if let Err(err) = ctx.send_quoted(&Message::text(text), ctx.message.as_deref()) {
            tracing::error!(error = %err, "github: no se pudo enviar el enlace");
            let _ = ctx.react("❌");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;

    #[test]
    fn github_commands() {
        assert_eq!(
            Github.commands(),
            vec!["git".to_string(), "github".to_string(), "repo".to_string()]
        );
    }

    #[test]
    fn github_handle() {
        let c = Arc::new(Capture::default());
        Github.handle(&c.ctx("github", &[])).unwrap();
        assert_eq!(c.reactions(), vec!["🚀".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("WhatsBotOnMySelf"));
        assert!(texts[0].contains(GITHUB_REPO_URL));
    }
}
