//! `.prefix` y `.setprefix`: réplica de `addons/prefix.go`.

use std::sync::Arc;

use whatsbot_core::config::{self, Config};
use whatsbot_core::{Addon, Context, Result};

/// Addon de gestión de prefijos.
pub struct Prefix {
    /// Gestor inyectado (tests); si falta se usa el global.
    manager: Option<Arc<config::Manager>>,
}

impl Prefix {
    /// Addon con el gestor global.
    pub fn new() -> Self {
        Self { manager: None }
    }

    /// Addon con un gestor inyectado (tests).
    pub fn with_manager(manager: Arc<config::Manager>) -> Self {
        Self {
            manager: Some(manager),
        }
    }

    fn manager(&self) -> Option<Arc<config::Manager>> {
        self.manager.clone().or_else(config::default_manager)
    }

    fn load(&self) -> Vec<String> {
        if let Some(manager) = self.manager() {
            return manager.prefixes();
        }
        let (cfg, err) = config::load(&prefix_config_path());
        if err.is_some() {
            return prefix_defaults();
        }
        cfg.prefixes
    }

    fn save(&self, list: &[String]) -> Result<()> {
        if let Some(manager) = self.manager() {
            return manager.set_prefixes(list);
        }
        config::save(
            &prefix_config_path(),
            Some(&Config {
                prefixes: list.to_vec(),
            }),
        )
    }
}

impl Default for Prefix {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Prefix {
    fn commands(&self) -> Vec<String> {
        vec!["prefix".into(), "setprefix".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let is_owner = ctx
            .message
            .as_ref()
            .map(|msg| msg.info.is_from_me)
            .unwrap_or(false);
        if !is_owner {
            return ctx.react("🚫");
        }

        let mut prefixes = self.load();
        let sub = ctx.args.first().map(String::as_str).unwrap_or("");
        let arg = ctx.args.get(1).map(String::as_str).unwrap_or("");

        if sub.is_empty() {
            let text = format!(
                "📌 *Prefixes activos:*\n{}\n\nTotal: {}",
                prefix_pretty(&prefixes, "  "),
                prefixes.len()
            );
            return ctx.send_text(&text);
        }

        match sub {
            "add" => {
                if arg.is_empty() || arg.chars().count() > 3 {
                    return ctx.react("❓");
                }
                if prefixes.iter().any(|item| item == arg) {
                    return ctx.send_text(&format!("⚠️ `{arg}` ya existe."));
                }
                prefixes.push(arg.to_string());
                self.save(&prefixes)?;
                ctx.send_text(&format!("✅ `{arg}` añadido."))
            }
            "remove" | "rm" => {
                if arg.is_empty() {
                    return ctx.react("❓");
                }
                let Some(index) = prefixes.iter().position(|item| item == arg) else {
                    return ctx.send_text(&format!("❓ `{arg}` no está en la lista."));
                };
                if prefixes.len() <= 1 {
                    return ctx.send_text("⚠️ Debe haber al menos 1 prefix.");
                }
                prefixes.remove(index);
                self.save(&prefixes)?;
                ctx.send_text(&format!("🗑️ `{arg}` eliminado."))
            }
            "default" => {
                let defaults = prefix_defaults();
                self.save(&defaults)?;
                ctx.send_text(&format!(
                    "🔄 Prefixes restaurados: {}",
                    prefix_pretty(&defaults, " ")
                ))
            }
            _ => ctx.send_text(
                "📌 *Comandos de prefix*\n\
                 ─────────────\n\
                 `prefix`              → ver lista actual\n\
                 `prefix add <p>`      → añadir prefix\n\
                 `prefix remove <p>`   → eliminar prefix\n\
                 `prefix rm <p>`       → eliminar prefix (alias)\n\
                 `prefix default`      → restaurar valores por defecto",
            ),
        }
    }
}

fn prefix_config_path() -> std::path::PathBuf {
    whatsbot_core::paths::data_path(&["assets", "config.json"])
}

/// La instancia de rupa (con `rupa.js`) usa `.`; el bot principal usa los
/// defaults de config.
fn prefix_defaults() -> Vec<String> {
    if prefix_config_path()
        .parent()
        .and_then(|assets| assets.parent())
        .map(|root| root.join("rupa.js").exists())
        .unwrap_or(false)
    {
        return vec![".".into()];
    }
    config::default_prefixes()
}

fn prefix_pretty(list: &[String], sep: &str) -> String {
    list.iter()
        .map(|p| format!("`{p}`"))
        .collect::<Vec<_>>()
        .join(sep)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::*;
    use whatsbot_core::config::Manager;
    use whatsbot_core::message::{Message, MessageInfo, ReceivedMessage};

    static GLOBAL: Mutex<()> = Mutex::new(());

    #[derive(Default)]
    struct Capture {
        texts: Mutex<Vec<String>>,
        reactions: Mutex<Vec<String>>,
    }

    impl Capture {
        fn ctx(self: &Arc<Self>, command: &str, args: &[&str], from_me: bool) -> Context {
            let textos = self.clone();
            let reacciones = self.clone();
            Context {
                command: command.into(),
                args: args.iter().map(|s| s.to_string()).collect(),
                message: Some(Arc::new(ReceivedMessage {
                    info: MessageInfo {
                        is_from_me: from_me,
                        ..Default::default()
                    },
                    ..Default::default()
                })),
                send_hook: Some(Arc::new(move |msg: &Message| {
                    textos.texts.lock().unwrap().push(msg.extract_text());
                    Ok(())
                })),
                react_hook: Some(Arc::new(move |emoji: &str| {
                    reacciones.reactions.lock().unwrap().push(emoji.to_string());
                    Ok(())
                })),
                ..Default::default()
            }
        }

        fn texts(&self) -> Vec<String> {
            whatsbot_core::lock(&self.texts).clone()
        }

        fn reactions(&self) -> Vec<String> {
            whatsbot_core::lock(&self.reactions).clone()
        }
    }

    fn setup() -> (
        MutexGuard<'static, ()>,
        Arc<Manager>,
        std::path::PathBuf,
        tempfile::TempDir,
    ) {
        let guard = GLOBAL.lock().unwrap_or_else(|err| err.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let (manager, err) = Manager::new(&path);
        assert!(err.is_none());
        let manager = Arc::new(manager);
        config::set_default(Some(manager.clone()));
        (guard, manager, path, dir)
    }

    fn read_prefixes(path: &std::path::Path) -> Vec<String> {
        let cfg: Config = whatsbot_core::paths::read_json(path).unwrap();
        cfg.prefixes
    }

    #[test]
    fn prefix_commands() {
        assert_eq!(
            Prefix::new().commands(),
            vec!["prefix".to_string(), "setprefix".to_string()]
        );
    }

    #[test]
    fn prefix_solo_host() {
        let _g = setup();
        let c = Arc::new(Capture::default());
        Prefix::new().handle(&c.ctx("prefix", &[], false)).unwrap();
        assert_eq!(c.reactions(), vec!["🚫".to_string()]);
        assert!(c.texts().is_empty());
    }

    #[test]
    fn prefix_lista() {
        let _g = setup();
        let c = Arc::new(Capture::default());
        Prefix::new().handle(&c.ctx("prefix", &[], true)).unwrap();
        let textos = c.texts();
        assert_eq!(textos.len(), 1);
        for fragment in ["📌 *Prefixes activos:*", "`,`  `!`  `/`", "Total: 3"] {
            assert!(
                textos[0].contains(fragment),
                "falta {fragment:?} en {:?}",
                textos[0]
            );
        }
    }

    #[test]
    fn prefix_add() {
        let (_g, _manager, path, _dir) = setup();
        let c = Arc::new(Capture::default());
        Prefix::new()
            .handle(&c.ctx("prefix", &["add", "$"], true))
            .unwrap();
        assert_eq!(c.texts(), vec!["✅ `$` añadido.".to_string()]);
        let got = read_prefixes(&path);
        assert_eq!(got.len(), 4);
        assert_eq!(got[3], "$");

        let dup = Arc::new(Capture::default());
        Prefix::new()
            .handle(&dup.ctx("prefix", &["add", ","], true))
            .unwrap();
        assert_eq!(dup.texts(), vec!["⚠️ `,` ya existe.".to_string()]);

        let long = Arc::new(Capture::default());
        Prefix::new()
            .handle(&long.ctx("prefix", &["add", "abcd"], true))
            .unwrap();
        assert_eq!(long.reactions(), vec!["❓".to_string()]);
    }

    #[test]
    fn prefix_remove() {
        let (_g, _manager, path, _dir) = setup();
        let c = Arc::new(Capture::default());
        Prefix::new()
            .handle(&c.ctx("prefix", &["rm", "!"], true))
            .unwrap();
        assert_eq!(c.texts(), vec!["🗑️ `!` eliminado.".to_string()]);
        assert_eq!(read_prefixes(&path), vec![",".to_string(), "/".to_string()]);

        let missing = Arc::new(Capture::default());
        Prefix::new()
            .handle(&missing.ctx("prefix", &["remove", "?"], true))
            .unwrap();
        assert_eq!(
            missing.texts(),
            vec!["❓ `?` no está en la lista.".to_string()]
        );

        Prefix::new()
            .handle(&Arc::new(Capture::default()).ctx("prefix", &["remove", ","], true))
            .unwrap();
        let last = Arc::new(Capture::default());
        Prefix::new()
            .handle(&last.ctx("prefix", &["remove", "/"], true))
            .unwrap();
        assert_eq!(
            last.texts(),
            vec!["⚠️ Debe haber al menos 1 prefix.".to_string()]
        );
    }

    #[test]
    fn prefix_default() {
        let (_g, manager, path, _dir) = setup();
        manager.set_prefixes(&["x".to_string()]).unwrap();

        let c = Arc::new(Capture::default());
        Prefix::new()
            .handle(&c.ctx("prefix", &["default"], true))
            .unwrap();
        assert_eq!(
            c.texts(),
            vec!["🔄 Prefixes restaurados: `,` `!` `/`".to_string()]
        );
        assert_eq!(read_prefixes(&path).len(), 3);
    }

    #[test]
    fn prefix_ayuda() {
        let _g = setup();
        let c = Arc::new(Capture::default());
        Prefix::new()
            .handle(&c.ctx("prefix", &["otra-cosa"], true))
            .unwrap();
        assert!(c.texts()[0].contains("📌 *Comandos de prefix*"));
    }
}
