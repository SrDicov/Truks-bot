//! Interpretación de comandos con prefijo, réplica de `ParseCommand` de Go.

/// Resultado de interpretar un texto entrante.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedCommand {
    /// Prefijo usado.
    pub prefix: String,
    /// Comando normalizado.
    pub command: String,
    /// Argumentos.
    pub args: Vec<String>,
    /// Señal de reinicio (`<prefijo>restart`).
    pub restart: bool,
}

/// Normaliza un comando: recorta espacios y pasa a minúsculas.
pub fn normalize_command(cmd: &str) -> String {
    cmd.trim().to_lowercase()
}

/// Palabras que invocan al chat sin prefijo (como token completo).
pub const WAKE_WORDS: [&str; 2] = ["truks", "jarvis"];

/// Si `text` contiene `truks`/`jarvis` como palabra completa (en cualquier
/// posición, sin importar mayúsculas ni puntuación pegada), lo convierte en
/// una invocación a `c` con el resto del texto como argumentos. Si solo está
/// la palabra, `args` queda vacío. `normalize` es minúsculas sin acentos,
/// igual que el resto del router.
pub fn wake_word_command(text: &str) -> Option<ParsedCommand> {
    let token = |t: &str| {
        t.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let fields: Vec<&str> = text.split_whitespace().collect();
    let idx = fields.iter().position(|f| {
        let t = token(f);
        WAKE_WORDS.contains(&t.as_str())
    })?;
    let args: Vec<String> = fields
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != idx)
        .map(|(_, f)| f.to_string())
        .collect();
    Some(ParsedCommand {
        prefix: String::new(),
        command: "c".to_string(),
        args,
        restart: false,
    })
}

/// Interpreta el texto con las reglas del bot original:
/// - `<prefijo>restart` (con cualquier prefijo) marca reinicio;
/// - el prefijo se busca con `starts_with` sobre el texto **sin** recortar;
/// - los argumentos se separan por espacios tras recortar el resto.
pub fn parse_command(text: &str, prefixes: &[String]) -> Option<ParsedCommand> {
    if text.is_empty() {
        return None;
    }

    let trimmed = text.trim();
    for prefix in prefixes {
        if prefix.is_empty() {
            continue;
        }
        if trimmed == format!("{prefix}restart") {
            return Some(ParsedCommand {
                prefix: prefix.clone(),
                restart: true,
                ..Default::default()
            });
        }
    }

    let used_prefix = prefixes
        .iter()
        .find(|prefix| !prefix.is_empty() && text.starts_with(prefix.as_str()))?;

    let rest = text[used_prefix.len()..].trim();
    if rest.is_empty() {
        return None;
    }
    let mut fields = rest.split_whitespace();
    let command = normalize_command(fields.next()?);

    Some(ParsedCommand {
        prefix: used_prefix.clone(),
        command,
        args: fields.map(str::to_string).collect(),
        restart: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefixes() -> Vec<String> {
        vec![",".into(), "!".into(), "/".into()]
    }

    #[test]
    fn parse_command_tabla() {
        type Caso = (
            &'static str,
            &'static str,
            bool,
            &'static str,
            &'static str,
            Vec<&'static str>,
            bool,
        );
        let casos: Vec<Caso> = vec![
            (
                "coma con args",
                ",dado 20",
                true,
                ",",
                "dado",
                vec!["20"],
                false,
            ),
            ("exclamacion", "!moneda", true, "!", "moneda", vec![], false),
            (
                "barra mayúsculas",
                "/DADO",
                true,
                "/",
                "dado",
                vec![],
                false,
            ),
            (
                "args múltiples",
                ",dado 20 extra",
                true,
                ",",
                "dado",
                vec!["20", "extra"],
                false,
            ),
            (
                "espacios internos",
                ",dado    8",
                true,
                ",",
                "dado",
                vec!["8"],
                false,
            ),
            ("restart coma", ",restart", true, ",", "", vec![], true),
            (
                "restart exclamación con espacios",
                "  !restart  ",
                true,
                "!",
                "",
                vec![],
                true,
            ),
            ("sin prefijo", "dado 20", false, "", "", vec![], false),
            ("vacío", "", false, "", "", vec![], false),
            ("solo prefijo", ",", false, "", "", vec![], false),
            (
                "espacio antes del prefijo (como index.js)",
                " ,dado",
                false,
                "",
                "",
                vec![],
                false,
            ),
        ];

        for (nombre, texto, ok, prefijo, comando, args, restart) in casos {
            let got = parse_command(texto, &prefixes());
            assert_eq!(got.is_some(), ok, "caso {nombre}: parsed={got:?}");
            if let Some(parsed) = got {
                assert_eq!(parsed.prefix, prefijo, "caso {nombre}");
                assert_eq!(parsed.command, comando, "caso {nombre}");
                assert_eq!(parsed.restart, restart, "caso {nombre}");
                let esperados: Vec<String> = args.iter().map(|s| s.to_string()).collect();
                assert_eq!(parsed.args, esperados, "caso {nombre}");
            }
        }
    }

    /// Diferencial: el mismo corpus ejecutado contra la implementación Go.
    #[test]
    fn parse_command_diferencial_contra_go() {
        let fixture = include_str!("../tests/fixtures/parse_go.txt");
        let prefixes = vec![",".to_string(), "!".to_string(), "/".to_string()];
        let mut comprobados = 0;
        for line in fixture.lines() {
            let go: serde_json::Value = serde_json::from_str(line).expect("línea JSON de Go");
            let texto = go["texto"].as_str().unwrap_or("");
            let parsed = parse_command(texto, &prefixes);
            // Go: con comando válido, fields[1:] es un slice vacío pero no nil
            // (JSON []); solo el caso no reconocido deja Args nil (JSON null).
            let (ok, prefix, command, args, restart) = match parsed {
                Some(p) => (
                    true,
                    p.prefix,
                    p.command,
                    if p.restart {
                        // Go: la rama de restart deja Args nil (JSON null).
                        serde_json::Value::Null
                    } else {
                        serde_json::json!(p.args)
                    },
                    p.restart,
                ),
                None => (
                    false,
                    String::new(),
                    String::new(),
                    serde_json::Value::Null,
                    false,
                ),
            };
            let rust = serde_json::json!({
                "texto": texto,
                "ok": ok,
                "prefix": prefix,
                "command": command,
                "args": args,
                "restart": restart,
            });
            assert_eq!(rust, go, "divergencia en {texto:?}");
            comprobados += 1;
        }
        assert_eq!(comprobados, 17, "corpus incompleto");
    }

    #[test]
    fn parse_command_prefijos_personalizados() {
        let parsed = parse_command("#dado", &["#".to_string()]).unwrap();
        assert_eq!(parsed.prefix, "#");
        assert_eq!(parsed.command, "dado");
        assert!(parse_command(",dado", &["#".to_string()]).is_none());
    }

    #[test]
    fn wake_word_extrae_resto() {
        for (texto, args) in [
            ("truks hola", vec!["hola"]),
            ("hola TRUKS, ¿qué tal?", vec!["hola", "¿qué", "tal?"]),
            ("Jarvis", vec![]),
            ("  jarvis  ", vec![]),
            ("oye, jarvis: revisa esto", vec!["oye,", "revisa", "esto"]),
        ] {
            let parsed = wake_word_command(texto).unwrap_or_else(|| panic!("debía disparar: {texto:?}"));
            assert_eq!(parsed.command, "c", "{texto:?}");
            assert_eq!(parsed.args, args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{texto:?}");
        }
        assert!(wake_word_command("truksa hola").is_none());
        assert!(wake_word_command("hola mundo").is_none());
        assert!(wake_word_command("").is_none());
    }

    #[test]
    fn normalize_command_recorta_y_minusculas() {
        assert_eq!(normalize_command("  DADO "), "dado");
        assert_eq!(normalize_command(""), "");
    }
}
