//! `.pantera`: mensajes glitch (Zalgo) o censurados. Réplica de `addons/pantera.go`.

use std::sync::Arc;

use whatsbot_core::{Addon, Context, Result};

type RngFn = Arc<dyn Fn(usize) -> usize + Send + Sync>;

const BROMAS: [&str; 12] = [
    "Hackeando la base de datos central... Por favor espere.",
    "Descargando más memoria RAM en tu dispositivo...",
    "El servidor Debian del bot ha tomado conciencia propia. Huye.",
    "Iniciando secuencia de autodestrucción en 3... 2... 1...",
    "Tu historial de búsqueda ha sido comprometido.",
    "Formateando disco duro remoto... 99% completado.",
    "Detectando anomalía en la matrix... Reiniciando simulación.",
    "Despertando a los antiguos dioses del código fuente...",
    "si les esto eres gay",
    "dios nos abandono, por eso jesus se fue de este mundo",
    "linux lo mas duro del sistema",
    "estos mesajes no los devra ver nadie, que haces aqui?, no es un lugar para alguien de ese mundo",
];

const GLITCH: [char; 33] = [
    '\u{030d}', '\u{030e}', '\u{0304}', '\u{0305}', '\u{033f}', '\u{0311}', '\u{0306}', '\u{0310}',
    '\u{0352}', '\u{0357}', '\u{0351}', '\u{0301}', '\u{0340}', '\u{0300}', '\u{0341}', '\u{030f}',
    '\u{0312}', '\u{0313}', '\u{0314}', '\u{030c}', '\u{030a}', '\u{0328}', '\u{0316}', '\u{0317}',
    '\u{0318}', '\u{0319}', '\u{031c}', '\u{031d}', '\u{0336}', '\u{0334}', '\u{0335}', '\u{0337}',
    '\u{0338}',
];

const LONGITUDES: [usize; 9] = [3, 4, 2, 5, 7, 3, 2, 6, 4];

/// Addon de mensajes glitch.
pub struct Pantera {
    rng: RngFn,
}

impl Pantera {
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

    /// Addon con aleatoriedad inyectada (tests).
    pub fn with_rng(rng: impl Fn(usize) -> usize + Send + Sync + 'static) -> Self {
        Self { rng: Arc::new(rng) }
    }

    /// 4–13 marcas por carácter no espacio.
    fn zalgo(&self, texto: &str) -> String {
        let mut out = String::new();
        for r in texto.chars() {
            out.push(r);
            if r == ' ' {
                continue;
            }
            let nivel = (self.rng)(10) + 4;
            for _ in 0..nivel {
                out.push(GLITCH[(self.rng)(GLITCH.len())]);
            }
        }
        out
    }

    fn censurado(&self) -> String {
        let cantidad = (self.rng)(8) + 4;
        let partes: Vec<String> = (0..cantidad)
            .map(|_| "█".repeat(LONGITUDES[(self.rng)(LONGITUDES.len())]))
            .collect();
        partes.join(" ")
    }

    fn respuesta(&self, estilo: usize) -> String {
        if estilo == 0 {
            return format!("{} {}", self.censurado(), self.censurado());
        }
        let frase = BROMAS[(self.rng)(BROMAS.len())];
        if estilo == 1 {
            return self.zalgo(frase);
        }
        format!(
            "{}{}\n{}",
            self.zalgo("ERROR 404: "),
            self.censurado(),
            self.zalgo(frase)
        )
    }
}

impl Default for Pantera {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Pantera {
    fn commands(&self) -> Vec<String> {
        vec!["pantera".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        ctx.reply(&self.respuesta((self.rng)(3)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;

    fn determinista() -> Pantera {
        Pantera::with_rng(|_| 0)
    }

    #[test]
    fn pantera_commands() {
        assert_eq!(Pantera::new().commands(), vec!["pantera".to_string()]);
    }

    #[test]
    fn pantera_censurado() {
        let got = determinista().censurado();
        for r in got.chars() {
            assert!(r == '█' || r == ' ', "carácter inesperado {r:?} en {got:?}");
        }
        assert!(got.contains('█'));
    }

    #[test]
    fn pantera_zalgo() {
        let base = "ERROR";
        let got = determinista().zalgo(base);
        assert!(got.chars().count() > base.chars().count(), "zalgo={got:?}");
        assert!(got.starts_with('E'));
    }

    #[test]
    fn pantera_respuesta() {
        let pantera = determinista();

        let censurada = pantera.respuesta(0);
        assert!(
            !censurada.chars().any(|c| c.is_ascii_lowercase()),
            "estilo 0={censurada:?}"
        );

        let glitch = pantera.respuesta(1);
        assert!(glitch.starts_with('H'), "estilo 1={glitch:?}");
        assert!(glitch.chars().count() >= 20);

        let mezcla = pantera.respuesta(2);
        assert!(mezcla.starts_with('E'), "estilo 2={mezcla:?}");
        assert!(mezcla.contains('█'));
        assert!(mezcla.contains('\n'));
    }

    #[test]
    fn pantera_handle() {
        let c = Arc::new(Capture::default());
        determinista().handle(&c.ctx("pantera", &[])).unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(!texts[0].is_empty());
    }
}
