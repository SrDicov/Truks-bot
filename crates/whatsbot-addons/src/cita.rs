//! `.cita`: tarjeta de cita con la foto del usuario. Réplica de `addons/cita.go`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use image::{Rgba, RgbaImage};
use reqwest::blocking::Client;
use whatsbot_core::{Addon, Context, CoreError, Result, paths};

use crate::draw::{lienzo, medir_texto, png, texto};

/// Base de la API de avatares por defecto.
const UI_AVATAR_BASE: &str = "https://ui-avatars.com";
/// Base del CDN de twemoji.
const TWEMOJI_BASE: &str = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@latest/assets/72x72";

type AvatarFn = Arc<dyn Fn(&Context, &str, &str) -> Result<Vec<u8>> + Send + Sync>;
type EmojiFn = Arc<dyn Fn(&str) -> Result<RgbaImage> + Send + Sync>;
type RngFn = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Segmento de texto: normal o emoji.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Segmento {
    /// Texto del segmento.
    pub text: String,
    /// Es un emoji.
    pub is_emoji: bool,
    /// Código Twemoji.
    pub code: String,
}

fn is_regional(r: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&r)
}

fn is_emoji_base(r: char) -> bool {
    let c = r as u32;
    matches!(c,
        0x1F000..=0x1FAFF
        | 0x2600..=0x27BF
        | 0x2300..=0x23FF
        | 0x2B00..=0x2BFF
        | 0x2190..=0x21FF
        | 0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2120 | 0x2122 | 0x2139
        | 0x3030 | 0x303D | 0x3297 | 0x3299)
}

fn is_keycap_base(runes: &[char], i: usize) -> bool {
    let Some(r) = runes.get(i) else {
        return false;
    };
    let base = *r == '#' || *r == '*' || r.is_ascii_digit();
    if !base {
        return false;
    }
    (i + 1 < runes.len() && runes[i + 1] == '\u{20E3}')
        || (i + 2 < runes.len() && runes[i + 1] == '\u{FE0F}' && runes[i + 2] == '\u{20E3}')
}

fn emoji_at(runes: &[char], i: usize) -> usize {
    let r = runes[i];
    if is_regional(r) {
        return if i + 1 < runes.len() && is_regional(runes[i + 1]) {
            2
        } else {
            1
        };
    }
    if !is_emoji_base(r) && !is_keycap_base(runes, i) {
        return 0;
    }
    if is_keycap_base(runes, i) {
        let mut n = 1;
        if i + n < runes.len() && runes[i + n] == '\u{FE0F}' {
            n += 1;
        }
        if i + n < runes.len() && runes[i + n] == '\u{20E3}' {
            n += 1;
        }
        return n;
    }
    let mut n = 1;
    while i + n < runes.len() {
        let next = runes[i + n];
        if next == '\u{FE0F}' || next == '\u{20E3}' || ('\u{1F3FB}'..='\u{1F3FF}').contains(&next) {
            n += 1;
        } else if next == '\u{200D}'
            && i + n + 1 < runes.len()
            && (is_emoji_base(runes[i + n + 1]) || is_keycap_base(runes, i + n + 1))
        {
            n += 2;
        } else {
            return n;
        }
    }
    n
}

/// Código Twemoji de una secuencia (sin `fe0f` salvo con ZWJ).
pub fn emoji_code(seq: &[char]) -> String {
    let has_zwj = seq.contains(&'\u{200D}');
    let mut out: Vec<String> = Vec::new();
    for r in seq {
        if *r == '\u{FE0F}' && !has_zwj {
            continue;
        }
        let c = *r as u32;
        if c <= 0xFFFF {
            out.push(format!("{c:04x}"));
        } else {
            out.push(format!("{c:x}"));
        }
    }
    out.join("-")
}

/// Divide un texto en segmentos alternos de texto y emoji.
pub fn segmentos(text: &str) -> Vec<Segmento> {
    let runes: Vec<char> = text.chars().collect();
    let mut out: Vec<Segmento> = Vec::with_capacity(runes.len());
    let mut text_buf: Vec<char> = Vec::new();
    let flush = |out: &mut Vec<Segmento>, text_buf: &mut Vec<char>| {
        if !text_buf.is_empty() {
            out.push(Segmento {
                text: text_buf.iter().collect(),
                ..Default::default()
            });
            text_buf.clear();
        }
    };
    let mut i = 0;
    while i < runes.len() {
        let n = emoji_at(&runes, i);
        if n > 0 {
            flush(&mut out, &mut text_buf);
            out.push(Segmento {
                text: String::new(),
                is_emoji: true,
                code: emoji_code(&runes[i..i + n]),
            });
            i += n;
            continue;
        }
        text_buf.push(runes[i]);
        i += 1;
    }
    flush(&mut out, &mut text_buf);
    out
}

/// Equivalente de `encodeURIComponent` de JavaScript.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for r in s.chars() {
        if r.is_ascii_alphanumeric() || "-_.!~*'()".contains(r) {
            out.push(r);
        } else {
            for b in r.to_string().bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// Interpreta `v/h/c` y devuelve el texto limpio.
pub fn parse_args(args: &[String]) -> (bool, bool, bool, Vec<String>) {
    let (mut vertical, mut horizontal, mut is_color) = (false, false, false);
    let mut clean = Vec::new();
    for arg in args {
        match arg.to_lowercase().as_str() {
            "v" | "vertical" => vertical = true,
            "h" | "horizontal" => horizontal = true,
            "c" | "color" => is_color = true,
            _ => clean.push(arg.clone()),
        }
    }
    (vertical, horizontal, is_color, clean)
}

/// Extrae el primer texto entre comillas (`"` o `'`).
pub fn extract_quote(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for i in 0..bytes.len() {
        let c = bytes[i];
        if c != b'"' && c != b'\'' {
            continue;
        }
        let rest = &text[i + 1..];
        return rest.find(c as char).map(|j| rest[..j].to_string());
    }
    None
}

/// Tamaño de fuente óptimo para un bloque.
pub fn optimal_font_size(text: &str, width: i32, height: i32, max_font_size: i32) -> i32 {
    let text_length = text.encode_utf16().count().max(1) as f64;
    let box_area = width as f64 * height as f64;
    let target_area = box_area * 0.70;
    let calculated = (target_area / (text_length * 0.55)).sqrt().floor() as i32;
    calculated.clamp(8, max_font_size)
}

/// Addon `.cita`.
pub struct Cita {
    avatar: AvatarFn,
    fetch_emoji: EmojiFn,
    rng: RngFn,
}

impl Cita {
    /// Addon con valores reales.
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("cliente HTTP válido");
        let http_avatar = http.clone();
        let http_emoji = http.clone();
        let hopecore_dir = paths::data_path(&["assets", "hopecore"]);
        let twemoji_dir = paths::data_path(&["cache", "twemoji"]);

        Self {
            avatar: {
                let hopecore_dir = hopecore_dir.clone();
                Arc::new(move |ctx, pure_jid, user_name| {
                    if let Some(transport) = &ctx.transport {
                        if let Ok(jid) = Jid::parse(pure_jid) {
                            if let Ok(Some(data)) = transport.profile_picture(&jid) {
                                if !data.is_empty() {
                                    return Ok(data);
                                }
                            }
                        }
                    }
                    if let Ok(data) = random_hopecore(&hopecore_dir) {
                        if !data.is_empty() {
                            return Ok(data);
                        }
                    }
                    fetch_ui_avatar(&http_avatar, user_name, UI_AVATAR_BASE)
                })
            },
            fetch_emoji: {
                let cache: Arc<Mutex<HashMap<String, RgbaImage>>> =
                    Arc::new(Mutex::new(HashMap::new()));
                let twemoji_dir = twemoji_dir.clone();
                Arc::new(move |code: &str| {
                    fetch_twemoji(&http_emoji, &twemoji_dir, &cache, code, TWEMOJI_BASE)
                })
            },
            rng: Arc::new(rand::random::<f64>),
        }
    }

    /// Addon con avatar y aleatoriedad inyectados (tests).
    pub fn with_deps(
        avatar: impl Fn(&Context, &str, &str) -> Result<Vec<u8>> + Send + Sync + 'static,
        rng: impl Fn() -> f64 + Send + Sync + 'static,
    ) -> Self {
        let mut cita = Self::new();
        cita.avatar = Arc::new(avatar);
        cita.rng = Arc::new(rng);
        cita
    }

    /// Sustituye la obtención de emojis (tests).
    pub fn with_emoji(
        mut self,
        fetch: impl Fn(&str) -> Result<RgbaImage> + Send + Sync + 'static,
    ) -> Self {
        self.fetch_emoji = Arc::new(fetch);
        self
    }

    pub(crate) fn medir_mixto(&self, text: &str, size: f32) -> i32 {
        let mut width = 0.0;
        for seg in segmentos(text) {
            if seg.is_emoji {
                width += size + 2.0;
            } else {
                width += medir_texto(&seg.text, size);
            }
        }
        width as i32
    }

    #[allow(clippy::too_many_arguments)] // espejo de citaDrawMixedPass
    pub(crate) fn dibujar_mixto(
        &self,
        dst: &mut RgbaImage,
        text: &str,
        x: i32,
        baseline: i32,
        size: f32,
        color: Rgba<u8>,
        with_emoji: bool,
    ) -> i32 {
        let mut x = x;
        for seg in segmentos(text) {
            if seg.is_emoji {
                if with_emoji {
                    if let Ok(emoji) = (self.fetch_emoji)(&seg.code) {
                        let scaled = image::imageops::resize(
                            &emoji,
                            size as u32,
                            size as u32,
                            image::imageops::FilterType::Lanczos3,
                        );
                        let y = baseline - (size * 0.85) as i32;
                        blit_over(dst, &scaled, x, y);
                    }
                }
                x += size as i32 + 2;
                continue;
            }
            texto(dst, &seg.text, x, baseline, size, color);
            x += medir_texto(&seg.text, size) as i32;
        }
        x
    }

    /// Genera la tarjeta final.
    #[allow(clippy::too_many_arguments)] // espejo de citaCompose
    pub fn compose(
        &self,
        quote_text: &str,
        user_name: &str,
        phone_number: &str,
        avatar: &[u8],
        vertical: bool,
        is_color: bool,
    ) -> Result<Vec<u8>> {
        let avatar = image::load_from_memory(avatar)
            .map_err(|err| CoreError::Message(err.to_string()))?
            .to_rgba8();
        let avatar = if is_color { avatar } else { grayscale(&avatar) };
        let words = self.make_words(quote_text);
        if vertical {
            self.compose_vertical(&avatar, &words, user_name, phone_number)
        } else {
            self.compose_horizontal(&avatar, &words, user_name, phone_number)
        }
    }

    fn make_words(&self, quote_text: &str) -> Vec<(String, bool)> {
        format!("“{quote_text}”")
            .split_whitespace()
            .map(|w| (w.to_string(), (self.rng)() < 0.25))
            .collect()
    }

    fn compose_vertical(
        &self,
        avatar: &RgbaImage,
        words: &[(String, bool)],
        user_name: &str,
        phone_number: &str,
    ) -> Result<Vec<u8>> {
        const WIDTH: u32 = 720;
        const HEIGHT: u32 = 960;
        let mut canvas = lienzo(WIDTH, HEIGHT, Rgba([0, 0, 0, 255]));

        let avatar_layer = fill_center(avatar, 720, 720);
        blit_over(&mut canvas, &avatar_layer, 0, 0);
        for y in 576..720i32 {
            let alpha = ((y - 576) as f64 / 144.0 * 255.0).round() as u8;
            blend_row(&mut canvas, 0, y, 720, Rgba([0, 0, 0, alpha]));
        }
        for y in 720..HEIGHT as i32 {
            blend_row(&mut canvas, 0, y, WIDTH as i32, Rgba([0, 0, 0, 255]));
        }

        let joined = words
            .iter()
            .map(|w| w.0.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let font_size = optimal_font_size(&joined, 640, 330, 60);
        self.draw_block(&mut canvas, words, font_size as f32, 40, 520, 640, 330);
        self.draw_user_name(&mut canvas, user_name, phone_number, 0, 880, 720);
        Ok(png(&canvas))
    }

    fn compose_horizontal(
        &self,
        avatar: &RgbaImage,
        words: &[(String, bool)],
        user_name: &str,
        phone_number: &str,
    ) -> Result<Vec<u8>> {
        const WIDTH: u32 = 1280;
        const HEIGHT: u32 = 720;
        let mut canvas = lienzo(WIDTH, HEIGHT, Rgba([0, 0, 0, 255]));

        let mut avatar_layer = fill_center(avatar, 620, 620);
        round_corners(&mut avatar_layer, 31);
        for x in 496..620i32 {
            let alpha = ((x - 496) as f64 / 124.0 * 255.0).round() as u8;
            for y in 0..620u32 {
                let dst = *avatar_layer.get_pixel(x as u32, y);
                avatar_layer.put_pixel(x as u32, y, blend(dst, Rgba([0, 0, 0, alpha])));
            }
        }
        blit_over(&mut canvas, &avatar_layer, 50, 50);

        let joined = words
            .iter()
            .map(|w| w.0.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let font_size = optimal_font_size(&joined, 630, 440, 60);
        self.draw_block(&mut canvas, words, font_size as f32, 600, 100, 630, 440);
        self.draw_user_name(&mut canvas, user_name, phone_number, 600, 560, 630);
        Ok(png(&canvas))
    }

    #[allow(clippy::too_many_arguments)] // espejo de citaDrawBlock
    fn draw_block(
        &self,
        dst: &mut RgbaImage,
        words: &[(String, bool)],
        font_size: f32,
        left: i32,
        top: i32,
        width: i32,
        height: i32,
    ) {
        if words.is_empty() {
            return;
        }
        let line_height = (font_size * 1.25).round() as i32;

        let mut lines: Vec<Vec<(String, i32)>> = Vec::new();
        let mut current: Vec<(String, i32)> = Vec::new();
        let mut current_width = 0;
        for (text, _bold) in words {
            let w = self.medir_mixto(text, font_size) + 8;
            if !current.is_empty() && current_width + w - 8 > width {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            current.push((text.clone(), w));
            current_width += w;
        }
        if !current.is_empty() {
            lines.push(current);
        }

        let total_height = lines.len() as i32 * line_height;
        let start_y = top + (height - total_height) / 2;
        let blanco = Rgba([255, 255, 255, 255]);
        let sombra = Rgba([0, 0, 0, 230]);

        for (i, line) in lines.iter().enumerate() {
            let line_width: i32 = line.iter().map(|w| w.1).sum();
            let mut x = left + (width - line_width) / 2;
            let baseline = start_y + i as i32 * line_height + font_size as i32;
            for (text, w) in line {
                self.dibujar_mixto(dst, text, x + 2, baseline + 2, font_size, sombra, false);
                self.dibujar_mixto(dst, text, x, baseline, font_size, blanco, true);
                x += w;
            }
        }
    }

    fn draw_user_name(
        &self,
        dst: &mut RgbaImage,
        user_name: &str,
        phone_number: &str,
        left: i32,
        top: i32,
        width: i32,
    ) {
        let name_width = self.medir_mixto(user_name, 28.0);
        let x = left + (width - name_width) / 2;
        self.dibujar_mixto(
            dst,
            user_name,
            x + 1,
            top + 29,
            28.0,
            Rgba([0, 0, 0, 204]),
            false,
        );
        self.dibujar_mixto(
            dst,
            user_name,
            x,
            top + 28,
            28.0,
            Rgba([238, 238, 238, 255]),
            true,
        );

        let phone_width = medir_texto(phone_number, 20.0) as i32;
        let x = left + (width - phone_width) / 2;
        texto(
            dst,
            phone_number,
            x,
            top + 52,
            20.0,
            Rgba([255, 255, 255, 153]),
        );
    }
}

impl Cita {
    fn fail(ctx: &Context, err: &CoreError) -> Result<()> {
        eprintln!("❌ [cita]: {err}");
        ctx.react("❌")
    }
}

impl Default for Cita {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Cita {
    fn commands(&self) -> Vec<String> {
        vec!["cita".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        ctx.react("⏳")?;

        let (mut vertical, mut horizontal, is_color, clean_args) = parse_args(&ctx.args);
        if !vertical && !horizontal {
            if (self.rng)() > 0.5 {
                vertical = true;
            } else {
                horizontal = true;
            }
        }
        let _ = horizontal;

        let mut quote_text = clean_args.join(" ").replace('\n', " ");
        let quote_text_trim = quote_text.trim().to_string();
        quote_text = quote_text_trim;
        quote_text = extract_quote(&quote_text).unwrap_or(quote_text);

        let chat_jid = ctx.chat_jid();
        let mut target_id = default_target(ctx);
        if let Some(ci) = ctx.context_info() {
            if !ci.mentioned_jid.is_empty() {
                target_id = ci.mentioned_jid[0].clone();
            } else if ci.quoted_message.is_some() {
                if !ci.participant.is_empty() {
                    target_id = ci.participant.clone();
                } else if chat_jid.server == whatsbot_core::jid::GROUP_SERVER {
                    target_id = ctx.sender_jid().to_string();
                } else {
                    target_id = chat_jid.to_string();
                }
                if quote_text.is_empty() {
                    if let Some(quoted) = ctx.quoted_message() {
                        quote_text = quoted.extract_text().replace('\n', " ").trim().to_string();
                    }
                }
            }
        }

        if quote_text.is_empty() {
            return ctx.reply("❌ Escribe un texto para citar o responde a un mensaje.");
        }
        if quote_text.encode_utf16().count() > 560 {
            quote_text = format!("{}...", cut_utf16(&quote_text, 557));
        }

        let (pure_jid, user_name, phone_number) = resolve_user(ctx, &target_id);
        let avatar = (self.avatar)(ctx, &pure_jid, &user_name).unwrap_or_default();

        let final_img = match self.compose(
            &quote_text,
            &user_name,
            &phone_number,
            &avatar,
            vertical,
            is_color,
        ) {
            Ok(img) => img,
            Err(err) => return Self::fail(ctx, &err),
        };
        if let Err(err) = ctx.send_image(&final_img, "📸 *Cita generada*") {
            return Self::fail(ctx, &err);
        }
        ctx.react("✅")
    }
}

fn default_target(ctx: &Context) -> String {
    let chat = ctx.chat_jid();
    if chat.server == whatsbot_core::jid::GROUP_SERVER {
        return ctx.sender_jid().to_string();
    }
    ctx.transport
        .as_ref()
        .and_then(|t| t.self_jid())
        .map(|jid| jid.to_string())
        .unwrap_or_else(|| chat.to_string())
}

fn cut_utf16(s: &str, units: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let len = c.len_utf16();
        if used + len > units {
            break;
        }
        out.push(c);
        used += len;
    }
    out
}

fn contact_name(
    store: Option<&whatsbot_core::store::Store>,
    pure_jid: &str,
    fallback: &str,
) -> String {
    let Some(store) = store else {
        return fallback.to_string();
    };
    if let Some(contact) = store.get(pure_jid) {
        for key in ["verifiedName", "name", "notify"] {
            if let Some(v) = contact.get(key).and_then(|v| v.as_str()) {
                if !v.is_empty() {
                    return v.to_string();
                }
            }
        }
    }
    fallback.to_string()
}

fn resolve_lid_contact(
    contact: &whatsbot_core::store::Contact,
    key: &str,
) -> Option<(String, String, String)> {
    let mut real_number = contact
        .get("pn")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if real_number.is_empty() && key.ends_with("@s.whatsapp.net") {
        real_number = key.split('@').next().unwrap_or("").to_string();
    }
    if real_number.is_empty() {
        return None;
    }
    let pure = format!("{real_number}@s.whatsapp.net");
    let mut name = real_number.clone();
    for k in ["verifiedName", "name", "notify"] {
        if let Some(v) = contact.get(k).and_then(|v| v.as_str()) {
            if !v.is_empty() {
                name = v.to_string();
                break;
            }
        }
    }
    Some((pure, name, real_number))
}

fn contact_matches(contact: &whatsbot_core::store::Contact, target_id: &str) -> bool {
    contact.get("lid").and_then(|v| v.as_str()) == Some(target_id)
        || contact.get("id").and_then(|v| v.as_str()) == Some(target_id)
}

/// Resuelve un JID a (JID puro, nombre, teléfono).
pub fn resolve_user(ctx: &Context, target_id_raw: &str) -> (String, String, String) {
    let mut target_id = target_id_raw.to_string();
    let pure_jid: String;
    let mut user_name = "~".to_string();
    let phone: String;

    if target_id.contains("@lid") {
        if let Some(self_jid) = ctx.transport.as_ref().and_then(|t| t.self_jid()) {
            if target_id == self_jid.to_string() {
                pure_jid = format!("{}@s.whatsapp.net", self_jid.user);
                phone = self_jid.user.clone();
                let push = ctx
                    .message
                    .as_ref()
                    .map(|m| m.info.push_name.clone())
                    .unwrap_or_default();
                user_name = if push.is_empty() { "Bot".into() } else { push };
                return (pure_jid, user_name, phone);
            }
        }

        if ctx.chat_jid().server == whatsbot_core::jid::GROUP_SERVER && ctx.transport.is_some() {
            if let Ok(meta) = ctx.group_info() {
                for p in &meta.participants {
                    if (p.lid.to_string() == target_id || p.jid.to_string() == target_id)
                        && p.jid.server == whatsbot_core::jid::DEFAULT_USER_SERVER
                    {
                        let pure = p.jid.to_string();
                        let num = p.jid.user.clone();
                        return (
                            pure.clone(),
                            contact_name(ctx.store.as_deref(), &pure, &num),
                            num,
                        );
                    }
                }
            }
        }

        if let Some(store) = &ctx.store {
            if let Some(contact) = store.get(&target_id) {
                if let Some((pure, name, num)) = resolve_lid_contact(&contact, &target_id) {
                    return (pure, name, num);
                }
            }
            for (key, contact) in store.snapshot() {
                if contact_matches(&contact, &target_id) {
                    if let Some((pure, name, num)) = resolve_lid_contact(&contact, &key) {
                        return (pure, name, num);
                    }
                    break;
                }
            }
        }

        pure_jid = target_id.clone();
        phone = target_id.split('@').next().unwrap_or("").to_string();
        user_name = "Usuario Oculto".to_string();
    } else {
        pure_jid = target_id.clone();
        phone = target_id.split('@').next().unwrap_or("").to_string();
    }

    if !pure_jid.is_empty()
        && let Some(store) = &ctx.store
    {
        let contact = store.get(&pure_jid).or_else(|| store.get(&target_id));
        if let Some(contact) = contact {
            for key in ["verifiedName", "name", "notify"] {
                if let Some(v) = contact.get(key).and_then(|v| v.as_str()) {
                    if !v.is_empty() {
                        user_name = v.to_string();
                        break;
                    }
                }
            }
        }
    }

    if user_name == "~" && phone == "desconocido" {
        user_name = "~Anónimo~".to_string();
    } else if user_name == "~" {
        user_name = phone.clone();
    }
    target_id.clear();
    (pure_jid, user_name, phone)
}

fn random_hopecore(dir: &std::path::Path) -> Result<Vec<u8>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| {
            let lower = name.to_lowercase();
            lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png")
        })
        .collect();
    if names.is_empty() {
        return Err(CoreError::Message("sin imágenes hopecore".into()));
    }
    names.sort();
    let idx = {
        use rand::Rng;
        rand::rng().random_range(0..names.len())
    };
    Ok(std::fs::read(dir.join(&names[idx]))?)
}

fn fetch_ui_avatar(http: &Client, user_name: &str, base: &str) -> Result<Vec<u8>> {
    let url = format!(
        "{base}/api/?name={}&background=random&color=fff&size=512",
        encode_uri_component(user_name)
    );
    let response = http
        .get(url)
        .send()
        .map_err(|err| CoreError::Message(err.to_string()))?;
    if !response.status().is_success() {
        return Err(CoreError::Message(format!(
            "avatar HTTP {}",
            response.status()
        )));
    }
    let bytes = response
        .bytes()
        .map_err(|err| CoreError::Message(err.to_string()))?;
    Ok(bytes.to_vec())
}

fn fetch_twemoji(
    http: &Client,
    cache_dir: &std::path::Path,
    cache: &Arc<Mutex<HashMap<String, RgbaImage>>>,
    code: &str,
    base: &str,
) -> Result<RgbaImage> {
    if code.is_empty() {
        return Err(CoreError::Message("código twemoji vacío".into()));
    }
    if let Some(img) = cache.lock().unwrap().get(code) {
        return Ok(img.clone());
    }
    let path = cache_dir.join(format!("{code}.png"));
    if let Ok(raw) = std::fs::read(&path) {
        if let Ok(img) = image::load_from_memory(&raw) {
            let img = img.to_rgba8();
            cache.lock().unwrap().insert(code.to_string(), img.clone());
            return Ok(img);
        }
    }
    let url = format!("{base}/{code}.png");
    let response = http
        .get(url)
        .send()
        .map_err(|err| CoreError::Message(err.to_string()))?;
    if !response.status().is_success() {
        return Err(CoreError::Message(format!(
            "twemoji {code}: HTTP {}",
            response.status()
        )));
    }
    let raw = response
        .bytes()
        .map_err(|err| CoreError::Message(err.to_string()))?;
    let img = image::load_from_memory(&raw)
        .map_err(|err| CoreError::Message(err.to_string()))?
        .to_rgba8();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, &raw);
    cache.lock().unwrap().insert(code.to_string(), img.clone());
    Ok(img)
}

fn fill_center(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let side = src.width().min(src.height());
    let x = (src.width() - side) / 2;
    let y = (src.height() - side) / 2;
    let cropped = image::imageops::crop_imm(src, x, y, side, side).to_image();
    image::imageops::resize(&cropped, w, h, image::imageops::FilterType::Lanczos3)
}

fn blit_over(dst: &mut RgbaImage, src: &RgbaImage, x: i32, y: i32) {
    for sy in 0..src.height() as i32 {
        for sx in 0..src.width() as i32 {
            let (tx, ty) = (x + sx, y + sy);
            if tx < 0 || ty < 0 || tx >= dst.width() as i32 || ty >= dst.height() as i32 {
                continue;
            }
            let src_px = *src.get_pixel(sx as u32, sy as u32);
            if src_px[3] == 0 {
                continue;
            }
            let dst_px = *dst.get_pixel(tx as u32, ty as u32);
            dst.put_pixel(tx as u32, ty as u32, blend(dst_px, src_px));
        }
    }
}

fn blend(dst: Rgba<u8>, src: Rgba<u8>) -> Rgba<u8> {
    let a = src[3] as f32 / 255.0;
    Rgba([
        (src[0] as f32 * a + dst[0] as f32 * (1.0 - a)) as u8,
        (src[1] as f32 * a + dst[1] as f32 * (1.0 - a)) as u8,
        (src[2] as f32 * a + dst[2] as f32 * (1.0 - a)) as u8,
        255,
    ])
}

fn blend_row(img: &mut RgbaImage, x: i32, y: i32, width: i32, c: Rgba<u8>) {
    for i in x..x + width {
        if i < 0 || y < 0 || i >= img.width() as i32 || y >= img.height() as i32 {
            continue;
        }
        let dst = *img.get_pixel(i as u32, y as u32);
        img.put_pixel(i as u32, y as u32, blend(dst, c));
    }
}

fn grayscale(src: &RgbaImage) -> RgbaImage {
    let mut out = src.clone();
    for pixel in out.pixels_mut() {
        let lum =
            (0.299 * pixel[0] as f64 + 0.587 * pixel[1] as f64 + 0.114 * pixel[2] as f64) as u8;
        *pixel = Rgba([lum, lum, lum, pixel[3]]);
    }
    out
}

fn round_corners(img: &mut RgbaImage, radius: i32) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    for y in 0..h {
        for x in 0..w {
            let inside = if x < radius && y < radius {
                dist(x - radius, y - radius) <= radius as f64
            } else if x >= w - radius && y < radius {
                dist(x - (w - radius - 1), y - radius) <= radius as f64
            } else if x < radius && y >= h - radius {
                dist(x - radius, y - (h - radius - 1)) <= radius as f64
            } else if x >= w - radius && y >= h - radius {
                dist(x - (w - radius - 1), y - (h - radius - 1)) <= radius as f64
            } else {
                true
            };
            if !inside {
                img.put_pixel(x as u32, y as u32, Rgba([0, 0, 0, 0]));
            }
        }
    }
}

fn dist(dx: i32, dy: i32) -> f64 {
    ((dx * dx + dy * dy) as f64).sqrt()
}

use whatsbot_core::Jid;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    fn avatar_png() -> Vec<u8> {
        let mut img = RgbaImage::new(64, 64);
        img.put_pixel(0, 0, Rgba([0, 255, 0, 255]));
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    fn ctx_cita(c: &Arc<Capture>) -> Context {
        let mut ctx = c.ctx("cita", &["hola", "mundo"]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                sender: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: whatsbot_core::Message::text("cita hola mundo"),
        }));
        ctx
    }

    #[test]
    fn bordes_de_cita() {
        assert!(extract_quote("sin comillas").is_none());
        assert_eq!(extract_quote("'abc' xyz"), Some("abc".to_string()));
        assert_eq!(extract_quote("\"abierta"), None);
        assert_eq!(
            optimal_font_size("texto", 100, 100, 60),
            optimal_font_size("texto", 100, 100, 60)
        );
        assert_eq!(optimal_font_size("x", 5, 5, 60), 8, "mínimo 8");
        assert_eq!(encode_uri_component("a b/ñ"), "a%20b%2F%C3%B1");
        assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
        assert_eq!(cut_utf16("😺ab", 2), "😺");
        assert_eq!(cut_utf16("😺ab", 1), "");
    }

    #[test]
    fn resolve_user_con_store_lid() {
        use whatsbot_core::store::{Contact, Store};
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(dir.path().join("cache.json")));
        let mut fields = Contact::new();
        fields.insert("pn".into(), serde_json::json!("584111"));
        fields.insert("notify".into(), serde_json::json!("Ana"));
        store.upsert("999@lid", fields);

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("cita", &[]);
        ctx.store = Some(store);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));

        let (pure, name, phone) = resolve_user(&ctx, "999@lid");
        assert_eq!(pure, "584111@s.whatsapp.net");
        assert_eq!(phone, "584111");
        assert_eq!(name, "Ana");

        // En grupo el objetivo por defecto es el remitente.
        assert_eq!(default_target(&ctx), "1@s.whatsapp.net");
    }

    #[test]
    fn cita_vertical_en_gris() {
        let avatar = avatar_png();
        let cita = Cita::with_deps(move |_, _, _| Ok(avatar.clone()), || 0.9);
        let data = cita
            .compose("Hola mundo", "Ana", "584", &avatar_png(), true, false)
            .unwrap();
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (720, 960));
    }

    #[test]
    fn cita_avatar_invalido_reacciona_error() {
        // Avatar que no es una imagen: compose falla y el addon reacciona ❌.
        let cita = Cita::with_deps(|_, _, _| Ok(b"no es una imagen".to_vec()), || 0.9);
        let c = Arc::new(Capture::default());
        cita.handle(&ctx_cita(&c)).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❌".to_string()]);
        assert!(c.messages().is_empty());
    }

    #[test]
    fn bordes_de_emojis_y_geometria() {
        // Comilla al final del texto.
        assert_eq!(extract_quote("abc 'xyz'"), Some("xyz".into()));
        // El tamaño óptimo no pasa del máximo pedido.
        assert_eq!(optimal_font_size("a", 4000, 4000, 60), 60);
        // Recorte UTF-16 en frontera exacta.
        assert_eq!(cut_utf16("ab😺", 3), "ab");
        assert_eq!(cut_utf16("ab😺", 4), "ab😺");
        // Secuencia emoji vacía.
        assert_eq!(emoji_code(&[]), "");
        // Indicador regional suelto.
        let runes: Vec<char> = "🇺".chars().collect();
        assert_eq!(emoji_at(&runes, 0), 1);
        // Keycap sin U+FE0F.
        let runes: Vec<char> = "1⃣".chars().collect();
        assert!(emoji_at(&runes, 0) >= 2);
        // Texto normal no es emoji.
        let runes: Vec<char> = "a".chars().collect();
        assert_eq!(emoji_at(&runes, 0), 0);
        // Keycap con U+FE0F y U+20E3.
        let runes: Vec<char> = "1️⃣".chars().collect();
        assert_eq!(emoji_at(&runes, 0), 3);
        // Índice fuera de rango.
        assert!(!is_keycap_base(&[], 0));
    }

    #[test]
    fn cita_commands() {
        assert_eq!(Cita::new().commands(), vec!["cita".to_string()]);
    }

    #[test]
    fn cita_parse_args() {
        let args: Vec<String> = ["v", "hola", "c", "mundo"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (v, h, color, clean) = parse_args(&args);
        assert!(v && !h);
        assert!(color);
        assert_eq!(clean, vec!["hola".to_string(), "mundo".to_string()]);

        let args: Vec<String> = ["horizontal", "texto"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (v, h, _, _) = parse_args(&args);
        assert!(!v && h);

        let args: Vec<String> = ["texto"].iter().map(|s| s.to_string()).collect();
        let (v, h, _, _) = parse_args(&args);
        assert!(!v && !h);
    }

    #[test]
    fn cita_sin_texto() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("cita", &[]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: whatsbot_core::Message::text("cita"),
        }));
        Cita::new().handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string()]);
    }

    #[test]
    fn cita_genera_imagen() {
        let avatar = avatar_png();
        let cita = Cita::with_deps(move |_, _, _| Ok(avatar.clone()), || 0.9);
        let c = Arc::new(Capture::default());
        let ctx = ctx_cita(&c);
        cita.handle(&ctx).unwrap();
        let messages = c.messages();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].image.is_some(), "esperaba una imagen");
        let reactions = c.reactions();
        assert_eq!(reactions.last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn cita_codigos_twemoji() {
        let casos = [
            ("❌", "274c"),
            ("⚠️", "26a0"),
            ("👨‍👩‍👧", "1f468-200d-1f469-200d-1f467"),
            ("👍🏽", "1f44d-1f3fd"),
            ("🇺🇸", "1f1fa-1f1f8"),
            ("1️⃣", "0031-20e3"),
        ];
        for (texto, code) in casos {
            let segs = segmentos(texto);
            assert_eq!(segs.len(), 1, "{texto:?} → {segs:?}");
            assert!(segs[0].is_emoji, "{texto:?}");
            assert_eq!(segs[0].code, code, "{texto:?}");
        }
    }

    #[test]
    fn cita_segmenta_texto_mixto() {
        let segs = segmentos("❌ YouTube ⚠️");
        assert_eq!(segs.len(), 3, "{segs:?}");
        assert!(segs[0].is_emoji && segs[0].code == "274c");
        assert!(!segs[1].is_emoji && segs[1].text == " YouTube ");
        assert!(!segs[1].text.contains('\u{FE0F}'));
        assert!(segs[2].is_emoji && segs[2].code == "26a0");
    }

    #[test]
    fn cita_banderas_consecutivas() {
        let segs = segmentos("🇺🇸🇯🇵");
        assert_eq!(segs.len(), 2, "{segs:?}");
        assert_eq!(segs[0].code, "1f1fa-1f1f8");
        assert_eq!(segs[1].code, "1f1ef-1f1f5");
    }

    #[test]
    fn cita_genera_imagen_con_emojis() {
        let avatar = avatar_png();
        let emoji = RgbaImage::from_pixel(72, 72, Rgba([255, 0, 0, 255]));
        let llamadas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let registro = llamadas.clone();
        let cita = Cita::with_deps(move |_, _, _| Ok(avatar.clone()), || 0.9).with_emoji(
            move |code: &str| {
                registro.lock().unwrap().push(code.to_string());
                Ok(emoji.clone())
            },
        );

        let final_img = cita
            .compose(
                "❌ YouTube ⚠️",
                "Luis 👨‍👩‍👧",
                "58412345678",
                &avatar_png(),
                false,
                true,
            )
            .unwrap();
        let llamadas = llamadas.lock().unwrap();
        for code in ["274c", "26a0", "1f468-200d-1f469-200d-1f467"] {
            assert!(
                llamadas.iter().any(|c| c == code),
                "no se pidió {code:?}: {llamadas:?}"
            );
        }

        let img = image::load_from_memory(&final_img).unwrap().to_rgba8();
        let rojos = img
            .pixels()
            .filter(|p| p[3] > 0 && p[0] > 0xC0 && p[1] < 0x40 && p[2] < 0x40)
            .count();
        assert!(rojos > 0, "el canvas no contiene píxeles del emoji (rojo)");
    }

    #[test]
    fn cita_default_y_orientacion() {
        assert_eq!(Cita::default().commands(), vec!["cita".to_string()]);
        let avatar = avatar_png();
        // rng bajo → horizontal.
        let cita = Cita::with_deps(move |_, _, _| Ok(avatar.clone()), || 0.1);
        let data = cita
            .compose("Hola", "Ana", "584", &avatar_png(), false, true)
            .unwrap();
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (1280, 720));
    }

    #[test]
    fn cita_dibujo_bordes() {
        let cita = Cita::with_deps(|_, _, _| Ok(avatar_png()), || 0.9);
        let mut canvas = lienzo(10, 10, Rgba([0, 0, 0, 255]));
        // Bloque sin palabras: no dibuja.
        cita.draw_block(&mut canvas, &[], 20.0, 0, 0, 10, 10);
        // Blit y blend fuera de límites: se recortan.
        let src = RgbaImage::from_pixel(4, 4, Rgba([255, 255, 255, 255]));
        blit_over(&mut canvas, &src, -2, -2);
        blend_row(&mut canvas, -3, 5, 4, Rgba([255, 0, 0, 128]));
        blend_row(&mut canvas, 0, 50, 4, Rgba([255, 0, 0, 128]));
        // Texto largo: fuerza saltos de línea en el bloque.
        let largo = "palabra ".repeat(120);
        let data = cita
            .compose(&largo, "Ana", "584", &avatar_png(), true, true)
            .unwrap();
        assert!(!data.is_empty());
    }

    #[test]
    fn cita_contact_name_y_lid() {
        use whatsbot_core::store::{Contact, Store};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("cache.json"));
        assert_eq!(contact_name(None, "1@s.whatsapp.net", "fb"), "fb");
        assert_eq!(contact_name(Some(&store), "1@s.whatsapp.net", "fb"), "fb");

        let mut fields = Contact::new();
        fields.insert("notify".into(), serde_json::json!("Notify"));
        store.upsert("1@s.whatsapp.net", fields);
        assert_eq!(
            contact_name(Some(&store), "1@s.whatsapp.net", "fb"),
            "Notify"
        );

        let mut fields = Contact::new();
        fields.insert("verifiedName".into(), serde_json::json!("Verificado"));
        store.upsert("2@s.whatsapp.net", fields);
        assert_eq!(
            contact_name(Some(&store), "2@s.whatsapp.net", "fb"),
            "Verificado"
        );

        // resolve_lid_contact: sin pn usa la clave de usuario.
        let mut fields = Contact::new();
        fields.insert("name".into(), serde_json::json!("Ana"));
        assert_eq!(
            resolve_lid_contact(&fields, "584111@s.whatsapp.net"),
            Some((
                "584111@s.whatsapp.net".into(),
                "Ana".into(),
                "584111".into()
            ))
        );
        // Sin pn ni clave de usuario → None.
        assert_eq!(resolve_lid_contact(&fields, "999@lid"), None);
        // Con pn explícito.
        let mut fields = Contact::new();
        fields.insert("pn".into(), serde_json::json!("584222"));
        assert_eq!(
            resolve_lid_contact(&fields, "999@lid"),
            Some((
                "584222@s.whatsapp.net".into(),
                "584222".into(),
                "584222".into()
            ))
        );

        // contact_matches por lid y por id.
        let mut fields = Contact::new();
        fields.insert("lid".into(), serde_json::json!("1@lid"));
        assert!(contact_matches(&fields, "1@lid"));
        let mut fields = Contact::new();
        fields.insert("id".into(), serde_json::json!("2@s.whatsapp.net"));
        assert!(contact_matches(&fields, "2@s.whatsapp.net"));
        assert!(!contact_matches(&Contact::new(), "3@lid"));
    }

    #[test]
    fn cita_resolve_user_ramas() {
        use whatsbot_core::store::{Contact, Store};
        use whatsbot_core::transport::{GroupInfo, GroupParticipant};
        use whatsbot_core::{Jid, Message};

        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("cita", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                push_name: "Push".into(),
                ..Default::default()
            },
            ..Default::default()
        }));

        // Lid desconocido sin store ni transporte.
        let (pure, name, phone) = resolve_user(&ctx, "999@lid");
        assert_eq!(pure, "999@lid");
        assert_eq!(name, "Usuario Oculto");
        assert_eq!(phone, "999");

        // Yo mismo como lid (el self jid llega como lid).
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport::new(Some(
            Jid::new("584000000000", whatsbot_core::jid::LID_SERVER),
        ))));
        let (pure, name, _) = resolve_user(&ctx, "584000000000@lid");
        assert_eq!(pure, "584000000000@s.whatsapp.net");
        assert_eq!(name, "Push");

        // Coincidencia en participantes del grupo.
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport {
            grupo: GroupInfo {
                participants: vec![GroupParticipant {
                    jid: Jid::new("584111", whatsbot_core::jid::DEFAULT_USER_SERVER),
                    lid: Jid::new("111", whatsbot_core::jid::LID_SERVER),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..crate::testutil::RecordingTransport::new(None)
        }));
        let (pure, name, phone) = resolve_user(&ctx, "111@lid");
        assert_eq!(pure, "584111@s.whatsapp.net");
        assert_eq!(name, "584111");
        assert_eq!(phone, "584111");

        // Store directo y por snapshot.
        let store = Arc::new(Store::new(dir.path().join("cache.json")));
        let mut fields = Contact::new();
        fields.insert("pn".into(), serde_json::json!("584333"));
        fields.insert("verifiedName".into(), serde_json::json!("Tres"));
        store.upsert("333@lid", fields);
        ctx.store = Some(store.clone());
        let (pure, name, phone) = resolve_user(&ctx, "333@lid");
        assert_eq!(pure, "584333@s.whatsapp.net");
        assert_eq!(name, "Tres");
        assert_eq!(phone, "584333");

        let mut fields = Contact::new();
        fields.insert("lid".into(), serde_json::json!("444@lid"));
        fields.insert("pn".into(), serde_json::json!("584444"));
        store.upsert("contacto-444", fields);
        let (pure, _, _) = resolve_user(&ctx, "444@lid");
        assert_eq!(pure, "584444@s.whatsapp.net");

        // Contacto que coincide por lid pero sin pn: se abandona el snapshot.
        let mut fields = Contact::new();
        fields.insert("lid".into(), serde_json::json!("555@lid"));
        store.upsert("contacto-555", fields);
        let (pure, _, _) = resolve_user(&ctx, "555@lid");
        assert_eq!(pure, "555@lid");

        // Sin lid: nombre del store.
        let mut fields = Contact::new();
        fields.insert("name".into(), serde_json::json!("Cuatro"));
        store.upsert("584555@s.whatsapp.net", fields);
        let (_, name, phone) = resolve_user(&ctx, "584555@s.whatsapp.net");
        assert_eq!(name, "Cuatro");
        assert_eq!(phone, "584555");

        // "desconocido" → anónimo.
        let (_, name, _) = resolve_user(&ctx, "desconocido");
        assert_eq!(name, "~Anónimo~");

        // Sin store ni transporte → el teléfono como nombre.
        let mut simple = c.ctx("cita", &[]);
        simple.message = ctx.message.clone();
        let (_, name, _) = resolve_user(&simple, "584666@s.whatsapp.net");
        assert_eq!(name, "584666");
        let _ = Message::default();
    }

    #[test]
    fn cita_random_hopecore() {
        let dir = tempfile::tempdir().unwrap();
        assert!(random_hopecore(dir.path()).is_err());
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        assert!(random_hopecore(dir.path()).is_err());
        std::fs::write(dir.path().join("b.png"), b"png").unwrap();
        assert_eq!(random_hopecore(dir.path()).unwrap(), b"png");
    }

    #[test]
    fn cita_avatar_del_transporte() {
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("cita", &[]);
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport {
            foto: Some(b"foto".to_vec()),
            ..crate::testutil::RecordingTransport::new(None)
        }));
        let cita = Cita::new();
        assert_eq!(
            (cita.avatar)(&ctx, "584@s.whatsapp.net", "Ana").unwrap(),
            b"foto"
        );
    }

    #[test]
    fn cita_handle_horizontal_y_cita_sin_texto() {
        use whatsbot_core::message::{ContextInfo, ExtendedTextMessage};
        use whatsbot_core::{Jid, Message};

        let avatar = avatar_png();
        // rng bajo → orientación horizontal.
        let cita = Cita::with_deps(move |_, _, _| Ok(avatar.clone()), || 0.1);
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("cita", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("cita".into()),
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(Message::text("texto citado"))),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        cita.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
    }

    #[test]
    fn cita_default_target_privado() {
        use whatsbot_core::{Jid, message::ReceivedMessage};

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("cita", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("584555", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        assert_eq!(default_target(&ctx), "584555@s.whatsapp.net");
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport::new(Some(
            Jid::new("584000000000", whatsbot_core::jid::DEFAULT_USER_SERVER),
        ))));
        assert_eq!(default_target(&ctx), "584000000000@s.whatsapp.net");
    }

    #[test]
    fn cita_handle_ramas_de_contexto() {
        use whatsbot_core::message::{ContextInfo, ExtendedTextMessage};
        use whatsbot_core::{Jid, Message};

        let avatar = avatar_png();
        let cita = Cita::with_deps(move |_, _, _| Ok(avatar.clone()), || 0.9);
        let c = Arc::new(Capture::default());

        let con_contexto = |info: MessageInfo, ci: ContextInfo| -> Context {
            let mut ctx = c.ctx("cita", &[]);
            ctx.message = Some(Arc::new(ReceivedMessage {
                info,
                message: Message {
                    extended_text: Some(ExtendedTextMessage {
                        text: Some("cita".into()),
                        context_info: Some(ci),
                    }),
                    ..Default::default()
                },
            }));
            ctx
        };

        // Mención explícita.
        cita.handle(&con_contexto(
            MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ContextInfo {
                mentioned_jid: vec!["584222@s.whatsapp.net".into()],
                ..Default::default()
            },
        ))
        .unwrap();

        // Cita con participante: sin texto propio usa el texto citado.
        cita.handle(&con_contexto(
            MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ContextInfo {
                participant: "584333@s.whatsapp.net".into(),
                quoted_message: Some(Box::new(Message::text("texto citado"))),
                ..Default::default()
            },
        ))
        .unwrap();

        // Cita en grupo sin participante → remitente.
        cita.handle(&con_contexto(
            MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("584444", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ContextInfo {
                quoted_message: Some(Box::new(Message::text("citado"))),
                ..Default::default()
            },
        ))
        .unwrap();

        // Cita en privado sin participante → chat.
        cita.handle(&con_contexto(
            MessageInfo {
                chat: Jid::new("584555", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ContextInfo {
                quoted_message: Some(Box::new(Message::text("citado"))),
                ..Default::default()
            },
        ))
        .unwrap();

        // Texto larguísimo: se recorta a 560 unidades UTF-16.
        let largo = "x".repeat(600);
        let mut ctx = c.ctx("cita", &[&largo]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            ..Default::default()
        }));
        cita.handle(&ctx).unwrap();

        // Error al enviar la imagen.
        let mut ctx = c.ctx("cita", &["hola"]);
        ctx.send_hook = Some(Arc::new(|_| {
            Err(whatsbot_core::CoreError::Message("sin red".into()))
        }));
        cita.handle(&ctx).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn cita_twemoji_cache_en_disco_y_memoria() {
        let dir = tempfile::tempdir().unwrap();
        let cache: Arc<Mutex<HashMap<String, RgbaImage>>> = Arc::new(Mutex::new(HashMap::new()));
        let http = Client::builder().build().unwrap();

        // Código vacío: error sin red.
        assert!(fetch_twemoji(&http, dir.path(), &cache, "", "http://127.0.0.1:1").is_err());

        // Caché en disco: PNG válido escrito de antemano.
        let img = RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img.clone())
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(dir.path().join("274c.png"), &png).unwrap();
        assert_eq!(
            fetch_twemoji(&http, dir.path(), &cache, "274c", "http://127.0.0.1:1").unwrap(),
            img
        );
        // Segunda vez: sale de la caché en memoria.
        assert_eq!(
            fetch_twemoji(&http, dir.path(), &cache, "274c", "http://127.0.0.1:1").unwrap(),
            img
        );
    }

    #[test]
    fn cita_twemoji_descarga_real() {
        let dir = tempfile::tempdir().unwrap();
        let cache: Arc<Mutex<HashMap<String, RgbaImage>>> = Arc::new(Mutex::new(HashMap::new()));
        let http = Client::builder().build().unwrap();
        let img = RgbaImage::from_pixel(2, 2, Rgba([9, 9, 9, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img.clone())
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        // Descarga correcta y guardado en disco.
        let body = png.clone();
        let (url, handle) = crate::testserver::serve_many(1, move |_| {
            crate::testserver::Response::ok("image/png", body.clone())
        });
        assert_eq!(
            fetch_twemoji(&http, dir.path(), &cache, "274c", &url).unwrap(),
            img
        );
        handle.join().unwrap();
        assert!(dir.path().join("274c.png").exists());

        // Error de conexión.
        assert!(fetch_twemoji(&http, dir.path(), &cache, "26a0", "http://127.0.0.1:1").is_err());

        // Error HTTP.
        let (url, handle) = crate::testserver::serve_many(1, |_| crate::testserver::Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        assert!(fetch_twemoji(&http, dir.path(), &cache, "26a0", &url).is_err());
        handle.join().unwrap();

        // Respuesta que no es una imagen.
        let (url, handle) = crate::testserver::serve_many(1, |_| {
            crate::testserver::Response::ok("image/png", b"no imagen".to_vec())
        });
        assert!(fetch_twemoji(&http, dir.path(), &cache, "1f44d", &url).is_err());
        handle.join().unwrap();
    }

    #[test]
    fn cita_ui_avatar_descarga() {
        let http = Client::builder().build().unwrap();

        let (url, handle) = crate::testserver::serve_many(1, |request| {
            assert!(request.contains("name=Ana"), "request={request:?}");
            crate::testserver::Response::ok("image/png", b"avatar".to_vec())
        });
        assert_eq!(fetch_ui_avatar(&http, "Ana", &url).unwrap(), b"avatar");
        handle.join().unwrap();

        // Error HTTP.
        let (url, handle) = crate::testserver::serve_many(1, |_| crate::testserver::Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        assert!(fetch_ui_avatar(&http, "Ana", &url).is_err());
        handle.join().unwrap();

        // Conexión rechazada.
        assert!(fetch_ui_avatar(&http, "Ana", "http://127.0.0.1:1").is_err());
    }
}
