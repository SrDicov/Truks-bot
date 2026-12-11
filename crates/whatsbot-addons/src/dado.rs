//! `.dado [N]` y `.moneda`: réplica de `addons/dado.go`.

use std::sync::Arc;

use whatsbot_core::{Addon, Context, Result};

/// Generador aleatorio inyectable (equivale a `randIntN`).
pub type RngFn = Arc<dyn Fn(usize) -> usize + Send + Sync>;

/// Addon de dados y moneda.
pub struct Dado {
    rng: RngFn,
}

impl Dado {
    /// Addon con aleatoriedad real.
    pub fn new() -> Self {
        Self {
            rng: Arc::new(|n| {
                use rand::Rng;
                if n == 0 {
                    0
                } else {
                    rand::rng().random_range(0..n)
                }
            }),
        }
    }

    /// Addon con aleatoriedad inyectada (tests deterministas).
    pub fn with_rng(rng: impl Fn(usize) -> usize + Send + Sync + 'static) -> Self {
        Self { rng: Arc::new(rng) }
    }
}

impl Default for Dado {
    fn default() -> Self {
        Self::new()
    }
}

/// Caras del d6 en una celda braille de 6 puntos.
fn dado_braille(cara: usize) -> Option<&'static str> {
    Some(match cara {
        1 => "⠐",
        2 => "⠌",
        3 => "⠣",
        4 => "⠭",
        5 => "⠯",
        6 => "⠿",
        _ => return None,
    })
}

impl Addon for Dado {
    fn commands(&self) -> Vec<String> {
        vec!["dado".into(), "moneda".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if ctx.command == "moneda" {
            let cara = (self.rng)(2) == 0;
            let resultado = if cara { "CARA" } else { "CRUZ" };
            return ctx.reply(&format!("🪙 *{resultado}*"));
        }

        let mut caras = 6usize;
        if let Some(arg) = ctx.args.first() {
            if !arg.is_empty() {
                match arg.parse::<i64>() {
                    Ok(n) if (2..=1000).contains(&n) => caras = n as usize,
                    _ => {
                        ctx.react("⚠️")?;
                        return ctx.reply("🎲 Indica caras entre 2 y 1000. Ej: `.dado 20`");
                    }
                }
            }
        }

        let resultado = 1 + (self.rng)(caras);
        let salida = match dado_braille(resultado).filter(|_| caras == 6) {
            Some(braille) => format!("{resultado} {braille} 🎲"),
            None => format!("{resultado} 🎲"),
        };
        ctx.reply(&salida)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use whatsbot_core::Message;

    #[derive(Default)]
    struct Capture {
        texts: Mutex<Vec<String>>,
        reactions: Mutex<Vec<String>>,
    }

    impl Capture {
        fn new_ctx(self: &Arc<Self>, command: &str, args: &[&str]) -> Context {
            let textos = self.clone();
            let reacciones = self.clone();
            Context {
                command: command.into(),
                args: args.iter().map(|s| s.to_string()).collect(),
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

    #[test]
    fn moneda_cara_y_cruz() {
        let cara = Arc::new(Capture::default());
        Dado::with_rng(|_| 0)
            .handle(&cara.new_ctx("moneda", &[]))
            .unwrap();
        let textos = cara.texts();
        assert_eq!(textos.len(), 1);
        assert!(textos[0].contains("CARA"), "textos={textos:?}");

        let cruz = Arc::new(Capture::default());
        Dado::with_rng(|_| 1)
            .handle(&cruz.new_ctx("moneda", &[]))
            .unwrap();
        let textos = cruz.texts();
        assert_eq!(textos.len(), 1);
        assert!(textos[0].contains("CRUZ"), "textos={textos:?}");
    }

    #[test]
    fn dado_por_defecto_seis_caras() {
        let pedidas = Arc::new(Mutex::new(0usize));
        let c = Arc::new(Capture::default());
        let pedidas_rng = pedidas.clone();
        Dado::with_rng(move |n| {
            *pedidas_rng.lock().unwrap() = n;
            n - 1
        })
        .handle(&c.new_ctx("dado", &[]))
        .unwrap();

        assert_eq!(*pedidas.lock().unwrap(), 6);
        assert_eq!(c.texts(), vec!["6 ⠿ 🎲".to_string()]);
        assert!(c.reactions().is_empty());
    }

    #[test]
    fn dado_braille_caras() {
        let esperado = [(1, "⠐"), (2, "⠌"), (3, "⠣"), (4, "⠭"), (5, "⠯"), (6, "⠿")];
        for (cara, braille) in esperado {
            let c = Arc::new(Capture::default());
            Dado::with_rng(move |_| cara - 1)
                .handle(&c.new_ctx("dado", &[]))
                .unwrap();
            assert_eq!(c.texts(), vec![format!("{cara} {braille} 🎲")]);
        }
    }

    #[test]
    fn dado_caras_personalizadas() {
        let pedidas = Arc::new(Mutex::new(0usize));
        let c = Arc::new(Capture::default());
        let pedidas_rng = pedidas.clone();
        Dado::with_rng(move |n| {
            *pedidas_rng.lock().unwrap() = n;
            0
        })
        .handle(&c.new_ctx("dado", &["20"]))
        .unwrap();

        assert_eq!(*pedidas.lock().unwrap(), 20);
        assert_eq!(c.texts(), vec!["1 🎲".to_string()]);
    }

    #[test]
    fn dado_rango_valido() {
        for n in [2, 1000] {
            let c = Arc::new(Capture::default());
            Dado::with_rng(|_| 0)
                .handle(&c.new_ctx("dado", &[&n.to_string()]))
                .unwrap();
            assert_eq!(c.texts(), vec!["1 🎲".to_string()], "n={n}");
        }
    }

    #[test]
    fn dado_argumentos_invalidos() {
        for arg in ["0", "1", "1001", "abc", "-5", "2.5"] {
            let c = Arc::new(Capture::default());
            Dado::with_rng(|_| 0)
                .handle(&c.new_ctx("dado", &[arg]))
                .unwrap();
            assert_eq!(c.reactions(), vec!["⚠️".to_string()], "arg={arg}");
            let textos = c.texts();
            assert_eq!(textos.len(), 1, "arg={arg}");
            assert!(
                textos[0].contains("entre 2 y 1000"),
                "arg={arg} textos={textos:?}"
            );
        }
    }

    #[test]
    fn dado_propaga_error_de_envio() {
        let ctx = Context {
            command: "dado".into(),
            send_hook: Some(Arc::new(|_: &Message| {
                Err(whatsbot_core::CoreError::Message("sin conexión".into()))
            })),
            ..Default::default()
        };
        let err = Dado::with_rng(|_| 0).handle(&ctx).unwrap_err();
        assert!(err.to_string().contains("sin conexión"));
    }

    #[test]
    fn dado_commands() {
        let got = Dado::new().commands();
        assert_eq!(got, vec!["dado".to_string(), "moneda".to_string()]);
    }
}
