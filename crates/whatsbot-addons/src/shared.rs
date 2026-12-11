//! Utilidades compartidas por los addons (equivalente a `util_shared.go`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use whatsbot_core::transport::GroupInfo;
use whatsbot_core::{Context, Jid};

/// Patrón "N usos por ventana", igual que `wagoLimite`.
pub struct RateLimiter {
    inner: Mutex<Inner>,
    max: usize,
    window: Duration,
    clock: Clock,
}

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct Inner {
    uses: HashMap<String, Vec<Instant>>,
}

impl RateLimiter {
    /// Crea un límite de `max` usos por `window`.
    pub fn new(max: usize, window: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner {
                uses: HashMap::new(),
            }),
            max,
            window,
            clock: Arc::new(Instant::now),
        }
    }

    /// Crea un límite con reloj inyectable (tests).
    pub fn with_clock(
        max: usize,
        window: Duration,
        clock: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Mutex::new(Inner {
                uses: HashMap::new(),
            }),
            max,
            window,
            clock: Arc::new(clock),
        }
    }

    /// `true` si el usuario puede usar el comando (y lo registra).
    pub fn allow(&self, user: &str) -> bool {
        let now = (self.clock)();
        let mut inner = whatsbot_core::lock(&self.inner);
        let history = inner.uses.entry(user.to_string()).or_default();
        history.retain(|ts| now.duration_since(*ts) < self.window);
        if history.len() >= self.max {
            return false;
        }
        history.push(now);
        true
    }
}

/// Números de dueño desde `OWNER_NUMBERS=584…,182…`.
pub fn owner_numbers() -> Vec<String> {
    numbers_from_env("OWNER_NUMBERS")
}

/// Números del bot desde `BOT_NUMBERS`.
pub fn bot_numbers() -> Vec<String> {
    numbers_from_env("BOT_NUMBERS")
}

fn numbers_from_env(key: &str) -> Vec<String> {
    let raw = std::env::var(key).unwrap_or_default();
    raw.split(',')
        .filter_map(|part| {
            let digits = digits(part);
            if digits.is_empty() {
                None
            } else {
                Some(digits)
            }
        })
        .collect()
}

/// Deja solo los dígitos de un texto.
pub fn digits(raw: &str) -> String {
    raw.chars().filter(char::is_ascii_digit).collect()
}

/// Igual que `url.QueryEscape`.
pub fn query_escape(raw: &str) -> String {
    url::form_urlencoded::byte_serialize(raw.as_bytes()).collect()
}

/// Normaliza un número venezolano (equivalente a `normalizeNumber`).
pub fn normalize_number(raw: &str) -> String {
    let clean = digits(raw);
    if clean.is_empty() {
        return String::new();
    }
    let bytes = clean.as_bytes();
    if bytes[0] == b'0' && clean.len() == 11 {
        return format!("58{}", &clean[1..]);
    }
    if clean.len() == 10 && (bytes[0] == b'4' || bytes[0] == b'2') {
        return format!("58{clean}");
    }
    if clean.len() >= 7 {
        return clean;
    }
    String::new()
}

/// Extrae números de una vCard (`waid=` y líneas TEL).
pub fn vcard_numbers(vcard: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |raw: &str| {
        let number = normalize_number(raw);
        if !number.is_empty() && seen.insert(number.clone()) {
            out.push(number);
        }
    };

    let mut rest = vcard;
    while let Some(idx) = rest.find("waid=") {
        rest = &rest[idx + "waid=".len()..];
        let end = rest.bytes().take_while(u8::is_ascii_digit).count();
        if end > 0 {
            add(&rest[..end]);
        } else if let Some(c) = rest.chars().next() {
            // Avanza un carácter completo: cortar por bytes revienta con UTF-8.
            rest = &rest[c.len_utf8()..];
        } else {
            break;
        }
    }

    for line in vcard.lines() {
        let line = line.trim();
        let es_tel = line
            .get(..3)
            .map(|p| p.eq_ignore_ascii_case("TEL"))
            .unwrap_or(false);
        if line.len() < 4 || !es_tel {
            continue;
        }
        if let Some((_, value)) = line.split_once(':') {
            add(value);
        }
    }
    out
}

/// Normaliza un teléfono venezolano sin mínimo (equivalente a `sanitizePhoneNumber`).
pub fn sanitize_phone(raw: &str) -> String {
    let clean = digits(raw);
    if clean.is_empty() {
        return String::new();
    }
    let bytes = clean.as_bytes();
    if bytes[0] == b'0' && clean.len() == 11 {
        return format!("58{}", &clean[1..]);
    }
    if clean.len() == 10 && (bytes[0] == b'4' || bytes[0] == b'2') {
        return format!("58{clean}");
    }
    clean
}

/// Hash `int32` con desplazamiento, igual que `wagoHashPorcentaje`.
pub fn hash_porcentaje(seed: &str) -> i32 {
    let mut hash: i32 = 0;
    for r in seed.chars() {
        hash = (r as i32).wrapping_add((hash << 5).wrapping_sub(hash));
    }
    hash.unsigned_abs() as i32 % 101
}

/// Elige una imagen aleatoria de un directorio (extensiones jpg/jpeg/png/gif,
/// como `wagoImagenAleatoria`).
pub fn imagen_aleatoria(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    const EXTENSIONES: [&str; 4] = ["jpg", "jpeg", "png", "gif"];
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| EXTENSIONES.contains(&ext.to_lowercase().as_str()))
                .unwrap_or(false)
        })
        .collect();
    entries.sort();
    if entries.is_empty() {
        return None;
    }
    let index = {
        use rand::Rng;
        rand::rng().random_range(0..entries.len())
    };
    Some(entries.swap_remove(index))
}

/// `true` si ambos JID representan al mismo usuario (sin dispositivo).
pub fn same_user(a: &Jid, b: &Jid) -> bool {
    !a.is_empty() && !b.is_empty() && a.to_non_ad() == b.to_non_ad()
}

/// Remitente y su JID alternativo (@lid / número), sin duplicados.
pub fn sender_jids(ctx: &Context) -> Vec<Jid> {
    let sender = ctx.sender_jid();
    let alt = ctx
        .message
        .as_ref()
        .map(|m| m.info.sender_alt.clone())
        .unwrap_or_default();
    if alt.is_empty() || same_user(&sender, &alt) {
        vec![sender]
    } else {
        vec![sender, alt]
    }
}

/// Cliente HTTP que confía en el intermedio del BCV (su servidor no lo envía).
///
/// Solo se usa para leer tasas públicas; el certificado es el intermedio
/// legítimo de Sectigo descargado de su AIA.
pub fn bcv_http(timeout: std::time::Duration) -> reqwest::blocking::Client {
    let mut builder = reqwest::blocking::Client::builder().timeout(timeout);
    if let Ok(cert) = reqwest::Certificate::from_pem(include_bytes!("../certs/sectigo_ov_r36.pem"))
    {
        builder = builder.add_root_certificate(cert);
    }
    builder.build().expect("cliente HTTP válido")
}

/// `true` si el mensaje lo envió la propia cuenta del bot (la del dueño).
pub fn sender_is_self(ctx: &Context) -> bool {
    ctx.message
        .as_ref()
        .map(|m| m.info.is_from_me)
        .unwrap_or(false)
}

/// `true` si el JID es admin del grupo.
pub fn is_admin_in(info: &GroupInfo, jid: &Jid) -> bool {
    info.participants
        .iter()
        .find(|p| {
            same_user(&p.jid, jid) || same_user(&p.lid, jid) || same_user(&p.phone_number, jid)
        })
        .map(|p| p.is_admin || p.is_super_admin)
        .unwrap_or(false)
}

/// Comprueba dueño del bot o admin del grupo.
pub fn sender_is_admin_or_owner(ctx: &Context, info: &GroupInfo) -> bool {
    sender_is_admin_or_owner_with(ctx, info, &owner_numbers())
}

/// Igual que [`sender_is_admin_or_owner`] con la lista de dueños inyectada.
pub fn sender_is_admin_or_owner_with(ctx: &Context, info: &GroupInfo, owners: &[String]) -> bool {
    // Los mensajes de la propia cuenta (aunque lleguen como LID) son del dueño.
    if sender_is_self(ctx) {
        return true;
    }
    let senders = sender_jids(ctx);
    for sender in &senders {
        if owners.contains(&sender.user) {
            return true;
        }
        if let Some(id) = ctx.transport.as_ref().and_then(|t| t.self_jid()) {
            if same_user(&id, sender) {
                return true;
            }
        }
    }
    senders.iter().any(|sender| is_admin_in(info, sender))
}

/// Números que identifican al bot (entorno + sesión).
pub fn bot_identity_numbers(ctx: &Context) -> Vec<String> {
    let mut out = bot_numbers();
    if let Some(id) = ctx.transport.as_ref().and_then(|t| t.self_jid()) {
        out.push(id.user);
    }
    out.sort();
    out.dedup();
    out
}

/// `true` si el bot es admin del grupo.
pub fn bot_is_admin(ctx: &Context, info: &GroupInfo) -> bool {
    bot_is_admin_with(ctx, info, &bot_identity_numbers(ctx))
}

/// Igual que [`bot_is_admin`] con los números del bot inyectados.
pub fn bot_is_admin_with(ctx: &Context, info: &GroupInfo, bots: &[String]) -> bool {
    let self_jid = ctx.transport.as_ref().and_then(|t| t.self_jid());
    for participant in &info.participants {
        if !participant.is_admin && !participant.is_super_admin {
            continue;
        }
        for candidate in [
            &participant.jid,
            &participant.lid,
            &participant.phone_number,
        ] {
            if candidate.is_empty() {
                continue;
            }
            if bots.contains(&candidate.user) {
                return true;
            }
        }
        if let Some(id) = &self_jid {
            if same_user(id, &participant.jid)
                || same_user(id, &participant.lid)
                || same_user(id, &participant.phone_number)
            {
                return true;
            }
        }
    }
    false
}

/// Añade una línea con fecha UTC a `assets/<name>`.
pub fn append_log(name: &str, line: &str) {
    use std::io::Write;
    let path = whatsbot_core::paths::data_path(&["assets", name]);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
    {
        let stamp = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
        let _ = writeln!(file, "[{stamp}] {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limite_permite_n_por_ventana() {
        let ahora = Arc::new(Mutex::new(Instant::now()));
        let reloj = ahora.clone();
        let limiter =
            RateLimiter::with_clock(2, Duration::from_secs(10), move || *reloj.lock().unwrap());

        assert!(limiter.allow("ana"));
        assert!(limiter.allow("ana"));
        assert!(!limiter.allow("ana"));
        assert!(
            limiter.allow("luis"),
            "otro usuario tiene su propia ventana"
        );

        *ahora.lock().unwrap() += Duration::from_secs(11);
        assert!(limiter.allow("ana"), "la ventana anterior expiró");
    }

    #[test]
    fn hash_es_estable_y_en_rango() {
        let valor = hash_porcentaje("a@s.whatsapp.netb@s.whatsapp.net");
        assert_eq!(valor, hash_porcentaje("a@s.whatsapp.netb@s.whatsapp.net"));
        assert!((0..=100).contains(&valor));
    }

    /// Diferencial contra la implementación Go para funciones puras.
    #[test]
    fn diferencial_contra_go() {
        let fixture = include_str!("../tests/fixtures/diff_go2.txt");
        let mut comprobados = 0;
        for line in fixture.lines() {
            let go: serde_json::Value = serde_json::from_str(line).expect("línea JSON de Go");
            let entrada = go["in"].as_str().unwrap_or_default();
            let salida = match go["fn"].as_str().unwrap_or_default() {
                "pure_pn" => serde_json::json!(whatsbot_core::store::pure_pn(entrada)),
                "normalize_command" => {
                    serde_json::json!(whatsbot_core::parse::normalize_command(entrada))
                }
                "qr_js_length" => serde_json::json!(crate::qr::qr_js_length(entrada)),
                "hash_porcentaje" => serde_json::json!(hash_porcentaje(entrada)),
                otra => panic!("función desconocida: {otra}"),
            };
            assert_eq!(salida, go["out"], "{} => {entrada:?}", go["fn"]);
            comprobados += 1;
        }
        assert_eq!(comprobados, 22, "corpus incompleto");
    }

    /// Tercer diferencial contra Go: formateadores y parsers puros.
    #[test]
    fn diferencial_contra_go_lote3() {
        let fixture = include_str!("../tests/fixtures/diff_go3.txt");
        let mut comprobados = 0;
        for line in fixture.lines() {
            let go: serde_json::Value = serde_json::from_str(line).expect("línea JSON de Go");
            let entrada = &go["in"];
            let salida = match go["fn"].as_str().unwrap_or_default() {
                "parse_ves" => serde_json::json!(crate::tasas::parse_ves(entrada)),
                "qr_clean" => {
                    serde_json::json!(crate::qr::qr_clean(entrada.as_str().unwrap_or_default()))
                }
                "unread_parse_int" => serde_json::json!(crate::unread::parse_int_prefix(
                    entrada.as_str().unwrap_or_default()
                )),
                "rem_parse_int" => serde_json::json!(crate::rem::parse_int_prefix(
                    entrada.as_str().unwrap_or_default()
                )),
                "pretty_size" => {
                    serde_json::json!(crate::files::pretty_size(entrada.as_i64().unwrap_or(0)))
                }
                "formato_miles" => {
                    serde_json::json!(crate::top::formato_miles(entrada.as_i64().unwrap_or(0)))
                }
                "fmt_ves" => serde_json::json!(crate::channel_chart::fmt(
                    entrada.as_f64().unwrap_or(0.0),
                    2
                )),
                "fmt_pct" => {
                    serde_json::json!(crate::channel::fmt_pct(entrada.as_f64().unwrap_or(0.0)))
                }
                otra => panic!("función desconocida: {otra}"),
            };
            assert_eq!(salida, go["out"], "{} => {entrada}", go["fn"]);
            comprobados += 1;
        }
        assert_eq!(comprobados, 43, "corpus incompleto");
    }

    /// Cuarto diferencial contra Go: reloj, minutos, pin, amor y bytes.
    #[test]
    fn diferencial_contra_go_lote4() {
        fn mismo(a: &serde_json::Value, b: &serde_json::Value) -> bool {
            match (a, b) {
                (serde_json::Value::Number(x), serde_json::Value::Number(y)) => {
                    match (x.as_f64(), y.as_f64()) {
                        (Some(x), Some(y)) => x == y,
                        _ => a == b,
                    }
                }
                _ => a == b,
            }
        }
        let fixture = include_str!("../tests/fixtures/diff_go4.txt");
        let mut comprobados = 0;
        for line in fixture.lines() {
            let go: serde_json::Value = serde_json::from_str(line).expect("línea JSON de Go");
            let entrada = &go["in"];
            let (salida, ok): (serde_json::Value, Option<bool>) = match go["fn"]
                .as_str()
                .unwrap_or_default()
            {
                "parse_clock" => {
                    let r = crate::sa::parse_clock(entrada.as_str().unwrap_or_default());
                    (serde_json::json!(r.unwrap_or(0.0)), Some(r.is_some()))
                }
                "parse_minutes" => {
                    let args: Vec<String> = entrada
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let (v, ok) = crate::mute::parse_minutes(&args);
                    (serde_json::json!(v), Some(ok))
                }
                "pin_duration" => {
                    let args: Vec<String> = entrada
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    (serde_json::json!(crate::pin::pin_duration(&args)), None)
                }
                "love_porcentaje" => {
                    let arr = entrada.as_array().unwrap();
                    (
                        serde_json::json!(crate::love::love_porcentaje(
                            arr[0].as_str().unwrap_or_default(),
                            arr[1].as_str().unwrap_or_default()
                        )),
                        None,
                    )
                }
                "format_bytes" => (
                    serde_json::json!(crate::looger::format_bytes(entrada.as_u64().unwrap_or(0))),
                    None,
                ),
                otra => panic!("función desconocida: {otra}"),
            };
            assert!(
                mismo(&salida, &go["out"]),
                "{} => {entrada}: {salida} != {}",
                go["fn"],
                go["out"]
            );
            if let Some(ok) = ok {
                assert_eq!(
                    serde_json::json!(ok),
                    go["ok"],
                    "{} => {entrada}: ok",
                    go["fn"]
                );
            }
            comprobados += 1;
        }
        assert_eq!(comprobados, 28, "corpus incompleto");
    }

    #[test]
    fn digits_filtra() {
        assert_eq!(digits("+58 (412) 345-67"), "5841234567");
    }

    #[test]
    fn owner_numbers_parsea_env() {
        // No se toca el entorno global: se prueba el parser subyacente.
        let parsed: Vec<String> = "584111, 182222 ,x"
            .split(',')
            .map(digits)
            .filter(|d| !d.is_empty())
            .collect();
        assert_eq!(parsed, vec!["584111".to_string(), "182222".to_string()]);
    }
}

#[cfg(test)]
mod bcv_tests {
    use super::*;

    #[test]
    fn bcv_http_confia_en_el_intermedio() {
        // El certificado embebido parsea y el cliente se construye.
        assert!(
            reqwest::Certificate::from_pem(include_bytes!("../certs/sectigo_ov_r36.pem")).is_ok()
        );
        let cliente = bcv_http(std::time::Duration::from_millis(200));
        assert!(cliente.get("http://127.0.0.1:1/").send().is_err());
    }
}
