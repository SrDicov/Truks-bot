//! `.fetch`: ejecuta `fastfetch` y lo renderiza como PNG.
//! Réplica de `addons/fetch.go`.

use std::collections::HashMap;
use std::sync::Arc;

use image::Rgba;
use regex::Regex;
use whatsbot_core::{Addon, Context, Result};

use crate::draw::{lienzo, medir_texto, png, texto};

const FONT_SIZE: f32 = 15.0;
const PADDING: usize = 25;
const BG: &str = "#15141b";
const FG: &str = "#edecee";
const LINE_HEIGHT: usize = 18; // floor(15 * 1.2)

const PALETTE: [&str; 16] = [
    "#110f18", "#ff6767", "#61ffca", "#ffca85", "#a277ff", "#f694ff", "#61ffca", "#edecee",
    "#4d4d4d", "#ff6767", "#61ffca", "#ffca85", "#a277ff", "#f694ff", "#61ffca", "#edecee",
];

type RunFn = Arc<dyn Fn() -> String + Send + Sync>;

/// Addon de la tarjeta de sistema.
pub struct Fetch {
    run: RunFn,
}

impl Fetch {
    /// Addon que ejecuta `fastfetch` de verdad.
    pub fn new() -> Self {
        Self {
            run: Arc::new(|| {
                let output = std::process::Command::new("fastfetch")
                    .arg("--pipe")
                    .arg("false")
                    .env("TERM", "xterm-256color")
                    .output();
                match output {
                    Ok(out) => {
                        let mut raw = out.stdout;
                        raw.extend_from_slice(&out.stderr);
                        let mut text = String::from_utf8_lossy(&raw).to_string();
                        if text.len() > 1 << 20 {
                            text = text[..1 << 20].to_string();
                        }
                        text
                    }
                    Err(_) => String::new(),
                }
            }),
        }
    }

    /// Addon con la salida de fastfetch inyectada (tests).
    pub fn with_run(run: impl Fn() -> String + Send + Sync + 'static) -> Self {
        Self { run: Arc::new(run) }
    }

    /// Genera la imagen PNG de la tarjeta.
    pub fn generate_image(&self) -> Result<Vec<u8>> {
        let mut stdout = (self.run)();
        if stdout.trim().is_empty() {
            stdout = "Error ejecutando fastfetch".to_string();
        }
        render(&stdout)
    }
}

impl Default for Fetch {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Fetch {
    fn commands(&self) -> Vec<String> {
        vec!["fetch".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if let Err(err) = ctx.react("⏳") {
            tracing::error!(error = %err, "fetch: no se pudo reaccionar");
            let _ = ctx.react("❌");
            return Ok(());
        }
        let img = match self.generate_image() {
            Ok(img) => img,
            Err(err) => {
                tracing::error!(error = %err, "fetch: no se pudo generar la imagen");
                let _ = ctx.react("❌");
                return Ok(());
            }
        };
        if let Err(err) = ctx.send_image(&img, "🖥️") {
            tracing::error!(error = %err, "fetch: no se pudo enviar la imagen");
            let _ = ctx.react("❌");
            return Ok(());
        }
        if let Err(err) = ctx.react("✅") {
            tracing::error!(error = %err, "fetch: no se pudo confirmar");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ansi(String),
    Newline,
    Cr,
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cell {
    char: char,
    color: String,
}

fn tokenize(input: &str) -> Vec<Token> {
    let osc = Regex::new(r"\x1b\][^\x07\x1b]*(\x07|\x1b\\)").expect("regex OSC válida");
    let token_re = Regex::new(r"(\x1b\[[0-9;?]*[a-zA-Z])|(\n)|(\r)|([^\x1b\r\n]+)")
        .expect("regex de tokens válida");
    let cleaned = osc.replace_all(input, "");
    let mut out = Vec::new();
    for caps in token_re.captures_iter(&cleaned) {
        if let Some(m) = caps.get(1) {
            out.push(Token::Ansi(m.as_str().to_string()));
        } else if caps.get(2).is_some() {
            out.push(Token::Newline);
        } else if caps.get(3).is_some() {
            out.push(Token::Cr);
        } else if let Some(m) = caps.get(4) {
            out.push(Token::Text(m.as_str().to_string()));
        }
    }
    out
}

fn palette_at(i: usize) -> String {
    if i >= PALETTE.len() {
        return "#61ffca".to_string();
    }
    PALETTE[i].to_string()
}

fn param_or(params_str: &str, default: i64) -> i64 {
    if params_str.is_empty() {
        return default;
    }
    params_str.parse().unwrap_or(default)
}

fn layout(stdout: &str) -> (HashMap<usize, HashMap<usize, Cell>>, usize, usize) {
    let tokens = tokenize(stdout);
    let ansi_re = Regex::new(r"\x1b\[([0-9;?]*)([a-zA-Z])").expect("regex ANSI válida");

    let mut grid: HashMap<usize, HashMap<usize, Cell>> = HashMap::new();
    let (mut cx, mut cy) = (0usize, 0usize);
    let (mut max_cx, mut max_cy) = (0usize, 0usize);
    let mut current_fg = FG.to_string();
    let mut bold = false;
    let (mut saved_cx, mut saved_cy) = (0usize, 0usize);

    for token in tokens {
        match token {
            Token::Newline => {
                cy += 1;
                cx = 0;
                max_cy = max_cy.max(cy);
            }
            Token::Cr => cx = 0,
            Token::Text(text) => {
                let row = grid.entry(cy).or_default();
                for r in text.chars() {
                    row.insert(
                        cx,
                        Cell {
                            char: r,
                            color: current_fg.clone(),
                        },
                    );
                    cx += 1;
                    max_cx = max_cx.max(cx);
                }
            }
            Token::Ansi(code) => {
                let Some(caps) = ansi_re.captures(&code) else {
                    continue;
                };
                let params_str = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                let cmd = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                let mut params: Vec<i64> = vec![0];
                if !params_str.is_empty() {
                    params = params_str
                        .split(';')
                        .map(|p| p.parse().unwrap_or(0))
                        .collect();
                }

                match cmd {
                    "m" => {
                        let mut i = 0;
                        while i < params.len() {
                            let c = params[i];
                            match c {
                                0 => {
                                    current_fg = FG.to_string();
                                    bold = false;
                                }
                                1 => bold = true,
                                22 => bold = false,
                                30..=37 => {
                                    let mut idx = (c - 30) as usize;
                                    if bold {
                                        idx += 8;
                                    }
                                    current_fg = palette_at(idx);
                                }
                                90..=97 => current_fg = palette_at((c - 90 + 8) as usize),
                                38 if i + 1 < params.len() && params[i + 1] == 5 => {
                                    current_fg = if i + 2 < params.len() {
                                        palette_at(params[i + 2] as usize)
                                    } else {
                                        "#61ffca".to_string()
                                    };
                                    i += 2;
                                }
                                38 if i + 1 < params.len() && params[i + 1] == 2 => {
                                    if i + 4 < params.len() {
                                        current_fg = format!(
                                            "rgb({},{},{})",
                                            params[i + 2],
                                            params[i + 3],
                                            params[i + 4]
                                        );
                                    }
                                    i += 4;
                                }
                                _ => {}
                            }
                            i += 1;
                        }
                    }
                    "A" => cy = cy.saturating_sub(param_or(params_str, 1).max(0) as usize),
                    "B" => {
                        cy += param_or(params_str, 1).max(0) as usize;
                        max_cy = max_cy.max(cy);
                    }
                    "C" => {
                        cx += param_or(params_str, 1).max(0) as usize;
                        max_cx = max_cx.max(cx);
                    }
                    "D" => cx = cx.saturating_sub(param_or(params_str, 1).max(0) as usize),
                    "H" | "f" => {
                        let row = if params.first().copied().unwrap_or(0) > 0 {
                            params[0]
                        } else {
                            1
                        };
                        let col = if params.get(1).copied().unwrap_or(0) > 0 {
                            params[1]
                        } else {
                            1
                        };
                        cy = (row - 1).max(0) as usize;
                        cx = (col - 1).max(0) as usize;
                        max_cy = max_cy.max(cy);
                        max_cx = max_cx.max(cx);
                    }
                    "s" => {
                        saved_cx = cx;
                        saved_cy = cy;
                    }
                    "u" => {
                        cx = saved_cx;
                        cy = saved_cy;
                    }
                    "K" => {
                        let n: i64 = if params_str.is_empty() {
                            0
                        } else {
                            params_str.parse().unwrap_or(0)
                        };
                        let row = grid.entry(cy).or_default();
                        match n {
                            0 => {
                                for x in cx..=max_cx {
                                    row.remove(&x);
                                }
                            }
                            1 => {
                                for x in 0..=cx {
                                    row.remove(&x);
                                }
                            }
                            2 => {
                                grid.insert(cy, HashMap::new());
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    while max_cy > 0 {
        let empty = match grid.get(&max_cy) {
            None => true,
            Some(row) => row.values().all(|cell| cell.char == '\0'),
        };
        if !empty {
            break;
        }
        max_cy -= 1;
    }

    (grid, max_cx, max_cy)
}

fn parse_color(s: &str, fallback: Rgba<u8>) -> Rgba<u8> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            if let Ok(n) = u32::from_str_radix(hex, 16) {
                return Rgba([(n >> 16) as u8, (n >> 8) as u8, n as u8, 255]);
            }
        }
    }
    if let Some(rest) = s.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let parts: Vec<&str> = rest.split(',').collect();
        if parts.len() >= 3 {
            let r: u8 = parts[0].trim().parse().unwrap_or(0);
            let g: u8 = parts[1].trim().parse().unwrap_or(0);
            let b: u8 = parts[2].trim().parse().unwrap_or(0);
            return Rgba([r, g, b, 255]);
        }
    }
    fallback
}

/// Renderiza la salida ANSI de fastfetch como PNG.
pub fn render(stdout: &str) -> Result<Vec<u8>> {
    let (grid, max_cx, max_cy) = layout(stdout);

    let char_width = medir_texto("M", FONT_SIZE) as f64;
    let width = ((max_cx + 1) as f64 * char_width + (PADDING * 2) as f64).ceil() as u32;
    let height = ((max_cy + 1) as f64 * LINE_HEIGHT as f64 + (PADDING * 2) as f64).ceil() as u32;
    let (width, height) = (width.max(1), height.max(1));

    let mut img = lienzo(width, height, parse_color(BG, Rgba([21, 20, 27, 255])));
    let ascent = (FONT_SIZE as f64 * 0.8).round() as usize;

    for y in 0..=max_cy {
        let Some(row) = grid.get(&y) else {
            continue;
        };
        if row.is_empty() {
            continue;
        }
        let mut x = 0usize;
        while x <= max_cx {
            let Some(cell) = row.get(&x) else {
                x += 1;
                continue;
            };
            let start_x = x;
            let run_color = cell.color.clone();
            let mut run = String::new();
            while x <= max_cx {
                match row.get(&x) {
                    Some(c) if c.color == run_color && c.char != '\0' => {
                        run.push(c.char);
                        x += 1;
                    }
                    _ => break,
                }
            }
            if run.is_empty() {
                continue;
            }
            let dot_x = PADDING as i32 + (start_x as f64 * char_width).round() as i32;
            let dot_y = PADDING as i32 + (y * LINE_HEIGHT) as i32 + ascent as i32;
            texto(
                &mut img,
                &run,
                dot_x,
                dot_y,
                FONT_SIZE,
                parse_color(&run_color, Rgba([237, 236, 238, 255])),
            );
        }
    }

    Ok(png(&img))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::Capture;

    #[test]
    fn fetch_commands() {
        assert_eq!(Fetch::new().commands(), vec!["fetch".to_string()]);
    }

    #[test]
    fn fetch_con_fastfetch_roto_renderiza_igual() {
        let c = Arc::new(Capture::default());
        Fetch::with_run(String::new)
            .handle(&c.ctx("fetch", &[]))
            .unwrap();
        assert_eq!(c.messages().len(), 1);
        assert!(c.messages()[0].image.is_some());
    }

    #[test]
    fn fetch_genera_imagen() {
        let c = Arc::new(Capture::default());
        Fetch::with_run(|| {
            "\x1b[32muser\x1b[0m@host\n\x1b[34mOS\x1b[0m: Linux\nUptime: 2 hours\n".to_string()
        })
        .handle(&c.ctx("fetch", &[]))
        .unwrap();

        assert_eq!(c.messages().len(), 1);
        let image = c.messages()[0].image.clone().unwrap();
        assert_eq!(image.caption.as_deref(), Some("🖥️"));
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn fetch_tokenize_y_sin_ansi() {
        let tokens = tokenize("\x1b[31mhola\x1b[0m\nmundo");
        assert!(!tokens.is_empty());
        let texto: String = tokens
            .iter()
            .filter_map(|t| match t {
                Token::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(texto.contains("hola"), "tokenizado={texto:?}");
        assert!(texto.contains("mundo"), "tokenizado={texto:?}");
    }

    #[test]
    fn layout_procesa_controles_ansi() {
        let stdout = "\x1b[1;31mhola\x1b[0m\x1b[2Aarriba\x1b[3B\x1b[2Cx\x1b[4D\x1b[H\x1b[2;3f\x1b[s\x1b[u\x1b[K\x1b[38;5;196mrojo\x1b[38;2;10;20;30mrgb\x1b[22mfin\n";
        let (grid, max_cx, max_cy) = layout(stdout);
        assert!(max_cx > 0);
        assert!(max_cy >= 1);
        let fila = grid.get(&0).unwrap();
        assert!(
            fila.values().any(|c| c.char == 'h'),
            "sin texto en la fila 0"
        );

        // OSC (título de ventana) se elimina.
        let (grid, _, _) = layout("\x1b]0;titulo\x07visible");
        assert!(grid.get(&0).unwrap().values().any(|c| c.char == 'v'));

        // El render no revienta con controles y produce PNG.
        let png = render(stdout).unwrap();
        assert!(!png.is_empty());
    }

    #[test]
    fn fetch_parse_color() {
        assert_eq!(
            parse_color("#ff0000", Rgba([0, 0, 0, 0])),
            Rgba([255, 0, 0, 255])
        );
        assert_eq!(
            parse_color("rgb(1,2,3)", Rgba([0, 0, 0, 0])),
            Rgba([1, 2, 3, 255])
        );
        assert_eq!(
            parse_color("nope", Rgba([9, 9, 9, 255])),
            Rgba([9, 9, 9, 255])
        );
    }
}
