//! `.factn`: factibilidad de instalación de fibra óptica en una zona.
//!
//! Consulta Netcom Maps (`maps.netcomplus.com.ve`) a partir de coordenadas en
//! texto (múltiples formatos), enlaces de Google Maps o la ubicación nativa de
//! WhatsApp (normal, en vivo y su actualización final).

use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use whatsbot_core::{Addon, Context, Message, Result};

/// Máximo de recorrido vial (m) para considerar factible la fibra.
pub const FIBRA_MAX_RUTA_M: f64 = 400.0;
/// URL de Netcom Maps por defecto.
pub const MAPS_URL: &str = "https://maps.netcomplus.com.ve";
const TIMEOUT_HTTP: Duration = Duration::from_secs(12);
const TIMEOUT_OSRM: Duration = Duration::from_secs(8);
const TTL_TOKEN: Duration = Duration::from_secs(3 * 3600);
const TTL_POLIGONOS: Duration = Duration::from_secs(6 * 3600);

/// Ubicación válida (rango geográfico y no nula).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ubicacion {
    /// Latitud.
    pub lat: f64,
    /// Longitud.
    pub lng: f64,
}

impl Ubicacion {
    /// Crea una ubicación si las coordenadas son finitas, están en rango y no
    /// son el punto nulo (0,0).
    pub fn nueva(lat: f64, lng: f64) -> Option<Self> {
        if !lat.is_finite() || !lng.is_finite() {
            return None;
        }
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
            return None;
        }
        if lat == 0.0 && lng == 0.0 {
            return None;
        }
        Some(Self { lat, lng })
    }
}

// ─── Extracción de coordenadas ──────────────────────────────────────────────

/// Normaliza escapes habituales de enlaces (`%2C`, `%21`, `\u003d`, `&amp;`).
pub fn normalizar(texto: &str) -> String {
    texto
        .replace("%2C", ",")
        .replace("%2c", ",")
        .replace("%21", "!")
        .replace("\\u003d", "=")
        .replace("\\u0026", "&")
        .replace("&amp;", "&")
}

/// Toma un número (signo, entero y decimales) y devuelve (valor, bytes, decimales).
fn tomar_float(s: &str) -> Option<(f64, usize, usize)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if i < bytes.len() && matches!(bytes[i], b'-' | b'+') {
        i += 1;
    }
    let inicio_entero = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == inicio_entero {
        return None;
    }
    let mut decimales = 0usize;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let inicio_dec = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        decimales = i - inicio_dec;
        if decimales == 0 {
            return None;
        }
    }
    let valor = s[..i].parse::<f64>().ok()?;
    Some((valor, i, decimales))
}

/// Parsea `LAT,LNG` (o `LAT;LNG`) y valida el rango.
fn parsear_par(s: &str, exigir_precision: bool) -> Option<(f64, f64)> {
    let (lat, usado, dec_lat) = tomar_float(s)?;
    let resto = s[usado..].trim_start_matches([' ', '+']);
    let resto = resto
        .strip_prefix(',')
        .or_else(|| resto.strip_prefix(';'))?;
    let resto = resto.trim_start_matches([' ', '+']);
    let (lng, _, dec_lng) = tomar_float(resto)?;
    if exigir_precision && (dec_lat < 4 || dec_lng < 4) {
        return None;
    }
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
        return None;
    }
    Some((lat, lng))
}

/// Parsea un único número admitiendo `.` o `,` como separador decimal.
/// Devuelve (valor, decimales) y exige que todo el texto sea numérico.
fn numero_tolerante(parte: &str) -> Option<(f64, usize)> {
    let p = parte.trim();
    if p.is_empty() {
        return None;
    }
    let mut limpio = String::with_capacity(p.len());
    let mut decimales = 0usize;
    let mut visto_decimal = false;
    for (i, ch) in p.char_indices() {
        match ch {
            '0'..='9' => {
                if visto_decimal {
                    decimales += 1;
                }
                limpio.push(ch);
            }
            '.' | ',' | ';' if !visto_decimal => {
                visto_decimal = true;
                limpio.push('.');
            }
            '-' | '+' if i == 0 => limpio.push(ch),
            _ => return None,
        }
    }
    let valor: f64 = limpio.parse().ok()?;
    Some((valor, decimales))
}

/// Par `LAT, LNG` tolerante: el separador del par puede ser `,`, `;` o espacio
/// y cada número puede usar `.` o `,` como decimal (`69.01010,-10,01010`).
pub fn parsear_par_tolerante(s: &str, min_decimales: usize) -> Option<(f64, f64)> {
    // Separadores de par primero; los espacios quedan para el final.
    let mut candidatos: Vec<usize> = s
        .char_indices()
        .filter(|(_, c)| *c == ',' || *c == ';' || c.is_whitespace())
        .map(|(i, _)| i)
        .collect();
    candidatos.sort_by_key(|i| {
        s[*i..]
            .chars()
            .next()
            .map(|c| u8::from(c.is_whitespace()))
            .unwrap_or(1)
    });
    for i in candidatos {
        let izquierda = s[..i].trim_end();
        let derecha =
            s[i..].trim_start_matches(|c: char| c == ',' || c == ';' || c.is_whitespace());
        let (Some((lat, dec_lat)), Some((lng, dec_lng))) =
            (numero_tolerante(izquierda), numero_tolerante(derecha))
        else {
            continue;
        };
        if dec_lat < min_decimales || dec_lng < min_decimales {
            continue;
        }
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
            continue;
        }
        if lat == 0.0 && lng == 0.0 {
            continue;
        }
        return Some((lat, lng));
    }
    None
}

/// Busca un par `!3dLAT!4dLNG` (marcador exacto de Google Maps).
fn buscar_par_marcas(s: &str, primera: &str, segunda: &str) -> Option<(f64, f64)> {
    let mut pos = 0usize;
    while let Some(rel) = s[pos..].find(primera) {
        let inicio = pos + rel + primera.len();
        if let Some((a, usado)) = tomar_float(&s[inicio..]).map(|(v, u, _)| (v, u)) {
            let tras = &s[inicio + usado..];
            if let Some(resto) = tras.strip_prefix(segunda) {
                if let Some((b, _, _)) = tomar_float(resto) {
                    return Some((a, b));
                }
            }
        }
        pos = inicio;
    }
    None
}

/// Busca un par en un parámetro de consulta (`?q=`, `&ll=`, …).
fn buscar_par_consulta(s: &str, clave: &str) -> Option<(f64, f64)> {
    let mut pos = 0usize;
    while let Some(rel) = s[pos..].find(clave) {
        let idx = pos + rel;
        let frontera = idx == 0
            || matches!(
                s.as_bytes()[idx - 1],
                b'?' | b'&' | b' ' | b'"' | b'\'' | b'('
            );
        let inicio = idx + clave.len();
        if frontera {
            let trozo = s[inicio..]
                .split(['&', ' ', '"', '\'', '\n', '\r'])
                .next()
                .unwrap_or("");
            let limpio = trozo.strip_prefix("loc:").unwrap_or(trozo);
            let objetivo = limpio.rsplit_once('@').map_or(limpio, |(_, tras)| tras);
            if let Some(par) = parsear_par(objetivo, false) {
                return Some(par);
            }
        }
        pos = inicio;
    }
    None
}

/// `/@LAT,LNG` de la vista de Google Maps.
fn buscar_par_arroba(s: &str) -> Option<(f64, f64)> {
    let mut pos = 0usize;
    while let Some(rel) = s[pos..].find("/@") {
        let inicio = pos + rel + 2;
        if let Some(par) = parsear_par(&s[inicio..], false) {
            return Some(par);
        }
        pos = inicio;
    }
    None
}

/// `mlat=` / `mlon=` de OpenStreetMap y `#map=Z/LAT/LNG`.
fn buscar_osm(s: &str) -> Option<(f64, f64)> {
    let param = |clave: &str| -> Option<f64> {
        let rel = s.find(clave)?;
        tomar_float(&s[rel + clave.len()..]).map(|(v, _, _)| v)
    };
    if let (Some(lat), Some(lng)) = (param("mlat="), param("mlon=")) {
        return Some((lat, lng));
    }
    let idx = s.find("#map=")?;
    let resto = &s[idx + 5..];
    let (_, tras_zoom) = resto.split_once('/')?;
    let (lat, usado, _) = tomar_float(tras_zoom)?;
    let tras_lat = tras_zoom[usado..].strip_prefix('/')?;
    let (lng, _, _) = tomar_float(tras_lat)?;
    Some((lat, lng))
}

/// `geo:LAT,LNG`, `/search/LAT,LNG` o `/place/LAT,LNG`.
fn buscar_par_marcador(s: &str, marcador: &str) -> Option<(f64, f64)> {
    let mut pos = 0usize;
    while let Some(rel) = s[pos..].find(marcador) {
        let inicio = pos + rel + marcador.len();
        if let Some(par) = parsear_par(&s[inicio..], false) {
            return Some(par);
        }
        pos = inicio;
    }
    None
}

/// Regex de grados-minutos-segundos con hemisferio.
fn dms_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(\d{1,3})\s*[°º]\s*(\d{1,2})\s*['′’]\s*(\d{1,2}(?:[.,]\d+)?)\s*["″”]?\s*([NSEW])"#)
            .expect("regex DMS válida")
    })
}

/// Extrae coordenadas en grados-minutos-segundos (`10°14'40"N 68°00'24"W`).
pub fn extraer_dms(texto: &str) -> Option<(f64, f64)> {
    let mut lat: Option<f64> = None;
    let mut lng: Option<f64> = None;
    for caps in dms_re().captures_iter(texto) {
        let grados: f64 = caps.get(1)?.as_str().parse().ok()?;
        let minutos: f64 = caps.get(2)?.as_str().parse().ok()?;
        let segundos: f64 = caps.get(3)?.as_str().replace(',', ".").parse().ok()?;
        let hemi = caps.get(4)?.as_str().to_ascii_uppercase();
        let valor = grados + minutos / 60.0 + segundos / 3600.0;
        match hemi.as_str() {
            "N" => lat = Some(valor),
            "S" => lat = Some(-valor),
            "E" => lng = Some(valor),
            "W" => lng = Some(-valor),
            _ => {}
        }
        if lat.is_some() && lng.is_some() {
            return Some((lat?, lng?));
        }
    }
    None
}

/// Ventana con como mucho dos números (admite separadores y espacios).
fn ventana_coordenada(texto: &str) -> &str {
    let bytes = texto.as_bytes();
    let mut numeros = 0;
    let mut en_numero = false;
    for (i, b) in bytes.iter().enumerate() {
        let es_numero = b.is_ascii_digit() || matches!(b, b'.' | b',' | b';' | b'-' | b'+');
        if es_numero {
            if !en_numero {
                numeros += 1;
                en_numero = true;
            }
            if numeros > 2 {
                return &texto[..i];
            }
        } else if b.is_ascii_whitespace() {
            en_numero = false;
        } else {
            return &texto[..i];
        }
    }
    texto
}

/// Extrae un par decimal suelto (mínimo 4 decimales en ambas cifras),
/// admitiendo `.` o `,` como separador decimal.
fn extraer_par_suelto(texto: &str) -> Option<(f64, f64)> {
    for idx in 0..texto.len() {
        if !texto.is_char_boundary(idx) {
            continue;
        }
        let b = texto.as_bytes()[idx];
        if !(b.is_ascii_digit() || b == b'-') {
            continue;
        }
        if idx > 0 {
            let prev = texto.as_bytes()[idx - 1];
            if prev.is_ascii_alphanumeric() || prev == b'.' || prev == b',' {
                continue;
            }
        }
        // Ventana: como mucho dos números y 64 caracteres.
        let ventana = ventana_coordenada(&texto[idx..]);
        let fin = (idx + 64).min(idx + ventana.len());
        let mut fin = fin;
        while fin > idx && !texto.is_char_boundary(fin) {
            fin -= 1;
        }
        if let Some((lat, lng)) = parsear_par_tolerante(&texto[idx..fin], 4) {
            return Some((lat, lng));
        }
    }
    None
}

/// Extrae coordenadas de un texto o enlace (múltiples formatos).
pub fn extraer_coordenadas(texto: &str) -> Option<Ubicacion> {
    let t = normalizar(texto);

    // 1. Marcador exacto de ruta.
    if let Some((lat, lng)) = buscar_par_marcas(&t, "!3d", "!4d") {
        return Ubicacion::nueva(lat, lng);
    }
    // 2. Parámetros de consulta.
    for clave in [
        "q=",
        "query=",
        "ll=",
        "center=",
        "sll=",
        "destination=",
        "daddr=",
        "viewpoint=",
    ] {
        if let Some((lat, lng)) = buscar_par_consulta(&t, clave) {
            return Ubicacion::nueva(lat, lng);
        }
    }
    // 3. OpenStreetMap.
    if let Some((lat, lng)) = buscar_osm(&t) {
        return Ubicacion::nueva(lat, lng);
    }
    // 4. Vista `@LAT,LNG`.
    if let Some((lat, lng)) = buscar_par_arroba(&t) {
        return Ubicacion::nueva(lat, lng);
    }
    // 5. Esquemas y rutas con marcador.
    for marcador in ["geo:", "/search/", "/place/"] {
        if let Some((lat, lng)) = buscar_par_marcador(&t, marcador) {
            return Ubicacion::nueva(lat, lng);
        }
    }
    // 6. Datos internos de Google Maps (`!2dLNG!3dLAT`).
    if let Some((lng, lat)) = buscar_par_marcas(&t, "!2d", "!3d") {
        return Ubicacion::nueva(lat, lng);
    }
    // 7. Grados-minutos-segundos.
    if let Some((lat, lng)) = extraer_dms(&t) {
        return Ubicacion::nueva(lat, lng);
    }
    // 8. Par decimal suelto.
    if let Some((lat, lng)) = extraer_par_suelto(&t) {
        return Ubicacion::nueva(lat, lng);
    }
    None
}

/// Extrae coordenadas escritas a propósito (`.factn 10.2,-68.0`), aceptando
/// cualquier precisión porque el usuario las está pidiendo explícitamente.
pub fn extraer_explicitas(texto: &str) -> Option<Ubicacion> {
    let limpio = texto.trim();
    // Tolerante primero: admite `.` y `,` mezclados en cualquier combinación.
    if let Some((lat, lng)) = parsear_par_tolerante(limpio, 0) {
        return Ubicacion::nueva(lat, lng);
    }
    if let Some((lat, lng)) = parsear_par(limpio, false) {
        return Ubicacion::nueva(lat, lng);
    }
    // También `lat,lng` seguido de texto libre.
    let primer = limpio.split_whitespace().next().unwrap_or("");
    if let Some((lat, lng)) = parsear_par(primer, false) {
        return Ubicacion::nueva(lat, lng);
    }
    extraer_coordenadas(texto)
}

/// Extrae la ubicación de un mensaje: datos nativos primero, luego texto/cita.
pub fn extraer_de_mensaje(msg: &Message) -> Option<Ubicacion> {
    let base = crate::sa::unwrap_message(msg);
    if let Some(datos) = &base.location_data {
        // Las coordenadas válidas mandan, también en la actualización final.
        if let Some(u) = Ubicacion::nueva(datos.latitude, datos.longitude) {
            return Some(u);
        }
    }
    if let Some(texto) = base.extended_text.as_ref().and_then(|e| e.text.as_deref()) {
        if let Some(u) = extraer_coordenadas(texto) {
            return Some(u);
        }
    }
    if let Some(conversacion) = &base.conversation {
        if let Some(u) = extraer_coordenadas(conversacion) {
            return Some(u);
        }
    }
    if let Some(ci) = base.context_info() {
        if let Some(citado) = &ci.quoted_message {
            return extraer_de_mensaje(citado);
        }
    }
    None
}

/// `true` si la URL es un host de Google Maps permitido (anti-SSRF).
pub fn host_permitido(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let ruta = parsed.path().to_ascii_lowercase();
    match host.as_str() {
        "maps.app.goo.gl" => true,
        "goo.gl" => ruta.starts_with("/maps"),
        "maps.google.com" | "www.google.com" | "google.com" => {
            ruta.contains("/maps") || ruta.starts_with("/maps")
        }
        _ => {
            // Dominios google.<ccTLD> de Google Maps.
            (host.starts_with("maps.google.") || host.starts_with("www.google."))
                && !host.contains("..")
        }
    }
}

/// Resuelve una redirección relativa o absoluta si el destino es un host permitido.
pub fn resolver_redireccion(actual: &str, location: &str) -> Option<String> {
    let base = url::Url::parse(actual).ok()?;
    let destino = base.join(location.trim()).ok()?;
    let destino = destino.to_string();
    host_permitido(&destino).then_some(destino)
}

/// Sigue redirecciones de un enlace corto validando cada salto.
pub fn expandir_enlace(http: &Client, url: &str) -> Option<String> {
    if !host_permitido(url) {
        return None;
    }
    let mut actual = url.to_string();
    for _ in 0..6 {
        if extraer_coordenadas(&actual).is_some() {
            return Some(actual);
        }
        let resp = http.get(&actual).timeout(TIMEOUT_HTTP).send().ok()?;
        // Con o sin seguimiento de redirecciones, el destino está en url().
        if let Some(location) = resp.headers().get(reqwest::header::LOCATION) {
            let location = location.to_str().ok()?;
            actual = resolver_redireccion(&actual, location)?;
            continue;
        }
        let final_url = resp.url().to_string();
        if final_url != actual {
            if !host_permitido(&final_url) {
                return None;
            }
            actual = final_url;
            continue;
        }
        return Some(actual);
    }
    Some(actual)
}

/// URLs presentes en un texto (sin signos finales).
pub fn urls_en(texto: &str) -> Vec<&str> {
    let mut urls = Vec::new();
    let mut inicio = 0usize;
    while inicio < texto.len() {
        let sub = &texto[inicio..];
        let offset = match (sub.find("https://"), sub.find("http://")) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };
        let comienzo = inicio + offset;
        let resto = &texto[comienzo..];
        let fin = resto
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')'))
            .unwrap_or(resto.len());
        let limpio = resto[..fin].trim_end_matches(['.', ',', ';', '!', '?']);
        if !limpio.is_empty() {
            urls.push(limpio);
        }
        inicio = comienzo + fin.max(1);
    }
    urls
}

// ─── Cliente de Netcom Maps ────────────────────────────────────────────────

/// Polígono con huecos.
#[derive(Debug, Clone, Default)]
struct Poligono {
    anillo: Vec<(f64, f64)>,
    huecos: Vec<Vec<(f64, f64)>>,
}

/// Cajas de viabilidad devueltas por la API.
#[derive(Debug, Clone, Default)]
pub struct Viabilidad {
    /// Hay cajas viables.
    pub viable: bool,
    /// Cajas viables.
    pub cajas: Vec<Caja>,
    /// Cajas sin disponibilidad.
    pub rechazadas: Vec<Caja>,
}

/// Caja de fibra.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Caja {
    /// Nombre.
    pub nombre: String,
    /// Latitud.
    pub lat: f64,
    /// Longitud.
    pub lng: f64,
    /// Distancia en línea recta (m).
    pub distancia: f64,
}

#[derive(Debug, Clone)]
struct Token {
    valor: String,
    obtenido: Instant,
}

#[derive(Debug, Clone)]
struct Poligonos {
    fibra: Vec<Poligono>,
    inalambrica: Vec<Poligono>,
    obtenido: Instant,
}

/// Informe de factibilidad.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Informe {
    /// Latitud consultada.
    pub lat: f64,
    /// Longitud consultada.
    pub lng: f64,
    /// Dentro de zona de fibra.
    pub dentro_fibra: Option<bool>,
    /// Dentro de zona inalámbrica.
    pub dentro_inalambrica: Option<bool>,
    /// Polígonos inalámbricos cargados.
    pub poligonos_inalambricos: usize,
    /// Cajas viables.
    pub cajas_viables: usize,
    /// Cajas rechazadas.
    pub cajas_rechazadas: usize,
    /// Caja viable más cercana en línea recta (m).
    pub recta_m: Option<f64>,
    /// Ruta vial a la caja viable más cercana (m).
    pub ruta_m: Option<f64>,
    /// Nombre de la caja viable más cercana.
    pub caja: Option<String>,
    /// Ruta a cajas rechazadas (m).
    pub ruta_alternativa_m: Option<f64>,
    /// Error de consulta, si hubo.
    pub error: Option<String>,
}

impl Informe {
    /// `true` si la ruta vial a una caja viable es de 400 m o menos.
    #[must_use]
    pub fn fibra_factible(&self) -> bool {
        self.ruta_m
            .is_some_and(|d| d > 0.0 && d <= FIBRA_MAX_RUTA_M)
    }

    /// `true` si el punto cae en zona de cobertura inalámbrica.
    #[must_use]
    pub fn inalambrica_cubierta(&self) -> bool {
        self.dentro_inalambrica == Some(true)
    }

    /// Texto del informe para el usuario.
    #[must_use]
    pub fn texto(&self, maps_url: &str) -> String {
        let enlace = format!(
            "https://www.google.com/maps?q={:.6},{:.6}",
            self.lat, self.lng
        );
        if let Some(err) = &self.error {
            return format!(
                "📍 *{:.6}, {:.6}*\n\n⚠️ No pude verificar en Netcom Maps ahora mismo ({err}).\nComprueba en {maps_url} o consulta con un asesor.",
                self.lat, self.lng
            );
        }

        let fibra = if self.fibra_factible() {
            let distancia = self.ruta_m.unwrap_or(0.0);
            let caja = self
                .caja
                .as_deref()
                .map_or(String::new(), |n| format!(" (caja {n})"));
            format!(
                "✅ *FIBRA FACTIBLE*: ruta vial de {distancia:.0} m{caja} (límite {FIBRA_MAX_RUTA_M:.0} m)."
            )
        } else if let Some(ruta) = self.ruta_m {
            format!(
                "⚠️ *REQUIERE EVALUACIÓN*: la caja viable más cercana está a {ruta:.0} m de recorrido vial (supera {FIBRA_MAX_RUTA_M:.0} m)."
            )
        } else if self.cajas_viables > 0 {
            let recta = self
                .recta_m
                .map_or("desconocida".to_string(), |d| format!("{d:.0} m"));
            format!(
                "⚠️ *REQUIERE EVALUACIÓN*: hay {} caja(s) viable(s) a {recta} en línea recta, pero no se confirmó la ruta.",
                self.cajas_viables
            )
        } else if self.cajas_rechazadas > 0 {
            let alt = self
                .ruta_alternativa_m
                .map_or(String::new(), |d| format!(" a {d:.0} m"));
            format!(
                "❌ *SIN CAJAS VIABLES*: {} caja(s) sin disponibilidad{alt}; sujeto a evaluación técnica o lista de espera.",
                self.cajas_rechazadas
            )
        } else {
            "❌ *NO DISPONIBLE*: sin cajas de fibra viables en el radio consultado.".to_string()
        };

        let inalambrica = match self.dentro_inalambrica {
            Some(true) => {
                "📶 Dentro de zona de cobertura inalámbrica (sujeto a línea de vista/inspección)."
            }
            Some(false) if self.poligonos_inalambricos == 0 => {
                "📶 No hay zonas inalámbricas cargadas; un asesor puede confirmar."
            }
            Some(false) => "📶 Fuera de la zona inalámbrica registrada.",
            None => "📶 Cobertura inalámbrica no verificada.",
        };

        format!(
            "📍 *Ubicación:* {:.6}, {:.6}\n🗺️ {enlace}\n\n{fibra}\n{inalambrica}",
            self.lat, self.lng
        )
    }
}

type Cache<T> = Mutex<Option<T>>;

/// Cliente de Netcom Maps.
pub struct NetcomMaps {
    base: String,
    http: Client,
    usuario: Option<String>,
    clave: Option<String>,
    token: Cache<Token>,
    poligonos: Cache<Poligonos>,
}

impl NetcomMaps {
    /// Cliente con la URL base y el HTTP indicados.
    pub fn new(base: impl Into<String>, http: Client) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            http,
            usuario: None,
            clave: None,
            token: Mutex::new(None),
            poligonos: Mutex::new(None),
        }
    }

    /// Fija credenciales del SPA (si no se descubren del bundle).
    pub fn con_credenciales(
        mut self,
        usuario: impl Into<String>,
        clave: impl Into<String>,
    ) -> Self {
        self.usuario = Some(usuario.into());
        self.clave = Some(clave.into());
        self
    }

    /// URL base del mapa.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    fn token(&self, forzar: bool) -> std::result::Result<String, String> {
        let mut cache = whatsbot_core::lock(&self.token);
        if !forzar {
            if let Some(t) = cache.as_ref() {
                if t.obtenido.elapsed() < TTL_TOKEN {
                    return Ok(t.valor.clone());
                }
            }
        }
        let (usuario, clave) = self.credenciales()?;
        let url = format!("{}/api/login", self.base);
        let resp = self
            .http
            .post(&url)
            .timeout(TIMEOUT_HTTP)
            .header("Content-Type", "application/json")
            .body(json!({"username": usuario, "password": clave}).to_string())
            .send()
            .map_err(|e| format!("red en /api/login: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {} en /api/login", resp.status().as_u16()));
        }
        let cuerpo = resp
            .bytes()
            .map_err(|e| format!("error leyendo /api/login: {e}"))?;
        let env: Value = serde_json::from_slice(&cuerpo)
            .map_err(|e| format!("JSON inválido en /api/login: {e}"))?;
        if env.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(format!(
                "login rechazado: {}",
                env.get("message").and_then(Value::as_str).unwrap_or("")
            ));
        }
        let token = env["data"]["new_token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or_else(|| "login sin token".to_string())?
            .to_string();
        *cache = Some(Token {
            valor: token.clone(),
            obtenido: Instant::now(),
        });
        Ok(token)
    }

    fn credenciales(&self) -> std::result::Result<(String, String), String> {
        if let (Some(u), Some(c)) = (&self.usuario, &self.clave) {
            return Ok((u.clone(), c.clone()));
        }
        let html = self
            .http
            .get(format!("{}/", self.base))
            .timeout(TIMEOUT_HTTP)
            .send()
            .map_err(|e| format!("error leyendo la SPA: {e}"))?
            .text()
            .map_err(|e| format!("error leyendo HTML: {e}"))?;
        let indice = buscar_asset(&html, "index-", ".js")
            .ok_or_else(|| "no se halló index-*.js".to_string())?;
        let js = self
            .http
            .get(format!("{}/assets/{indice}", self.base))
            .timeout(TIMEOUT_HTTP)
            .send()
            .map_err(|e| format!("error leyendo {indice}: {e}"))?
            .text()
            .map_err(|e| format!("error leyendo {indice}: {e}"))?;
        let auth = buscar_asset(&js, "useAuthStore-", ".js")
            .ok_or_else(|| "no se halló useAuthStore-*.js".to_string())?;
        let auth_js = self
            .http
            .get(format!("{}/assets/{auth}", self.base))
            .timeout(TIMEOUT_HTTP)
            .send()
            .map_err(|e| format!("error leyendo {auth}: {e}"))?
            .text()
            .map_err(|e| format!("error leyendo {auth}: {e}"))?;
        extraer_credenciales(&auth_js)
            .ok_or_else(|| "no se pudieron leer credenciales públicas del SPA".to_string())
    }

    fn poligonos(&self, token: &str) -> Option<Poligonos> {
        let mut cache = whatsbot_core::lock(&self.poligonos);
        if let Some(p) = cache.as_ref() {
            if p.obtenido.elapsed() < TTL_POLIGONOS {
                return Some(p.clone());
            }
        }
        let fibra = self
            .api(
                "GET",
                "/api/maps?coverageType=fiber",
                token,
                None,
                TIMEOUT_HTTP,
            )
            .ok()?;
        let inalambrica = self
            .api(
                "GET",
                "/api/maps?coverageType=wireless",
                token,
                None,
                TIMEOUT_HTTP,
            )
            .ok()?;
        let p = Poligonos {
            fibra: parsear_geojson(&fibra),
            inalambrica: parsear_geojson(&inalambrica),
            obtenido: Instant::now(),
        };
        *cache = Some(p.clone());
        Some(p)
    }

    fn viabilidad(
        &self,
        token: &str,
        lat: f64,
        lng: f64,
    ) -> std::result::Result<Viabilidad, String> {
        let leer = |radio: u32| -> std::result::Result<Value, String> {
            self.api(
                "GET",
                &format!("/api/viability?lat={lat}&lng={lng}&radius={radio}"),
                token,
                None,
                TIMEOUT_HTTP,
            )
        };
        let primero = leer(200)?;
        if let Some(datos) = parsear_viabilidad(&primero) {
            if datos.viable && !datos.cajas.is_empty() {
                return Ok(datos);
            }
        }
        let segundo = leer(400)?;
        parsear_viabilidad(&segundo).ok_or_else(|| "sin datos en /viability".to_string())
    }

    fn ruta(
        &self,
        token: &str,
        lat: f64,
        lng: f64,
        cajas: &[Caja],
    ) -> std::result::Result<Option<f64>, String> {
        let puntos: Vec<Value> = cajas
            .iter()
            .take(12)
            .map(|c| json!({"lat": c.lat, "lng": c.lng}))
            .collect();
        let cuerpo = json!({
            "startPoint": {"lat": lat, "lng": lng},
            "viabilityPoints": puntos,
            "options": {"alternatives": true, "steps": true, "continue_straight": true}
        });
        let valor = self.api(
            "POST",
            "/api/osrm/routes",
            token,
            Some(&cuerpo),
            TIMEOUT_OSRM,
        )?;
        Ok(valor["data"]["shortestRoute"]["routes"][0]["distance"].as_f64())
    }

    fn api(
        &self,
        metodo: &str,
        ruta: &str,
        token: &str,
        cuerpo: Option<&Value>,
        timeout: Duration,
    ) -> std::result::Result<Value, String> {
        let url = format!("{}{ruta}", self.base);
        let enviar = |bearer: &str| -> std::result::Result<reqwest::blocking::Response, String> {
            let metodo =
                reqwest::Method::from_bytes(metodo.as_bytes()).map_err(|e| e.to_string())?;
            let mut req = self
                .http
                .request(metodo, &url)
                .timeout(timeout)
                .bearer_auth(bearer);
            if let Some(carga) = cuerpo {
                req = req
                    .header("Content-Type", "application/json")
                    .body(carga.to_string());
            }
            req.send().map_err(|e| e.to_string())
        };
        let resp = enviar(token)?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            let nuevo = self.token(true)?;
            let resp = enviar(&nuevo)?;
            return parsear_json(resp, ruta);
        }
        parsear_json(resp, ruta)
    }

    /// Consulta la factibilidad completa de un punto.
    pub fn informe(&self, lat: f64, lng: f64) -> Informe {
        let mut informe = Informe {
            lat,
            lng,
            ..Default::default()
        };
        let token = match self.token(false) {
            Ok(t) => t,
            Err(err) => {
                informe.error = Some(err);
                return informe;
            }
        };
        if let Some(polys) = self.poligonos(&token) {
            informe.poligonos_inalambricos = polys.inalambrica.len();
            informe.dentro_fibra = Some(en_alguna_zona(lng, lat, &polys.fibra));
            informe.dentro_inalambrica = Some(en_alguna_zona(lng, lat, &polys.inalambrica));
        }
        let viabilidad = match self.viabilidad(&token, lat, lng) {
            Ok(v) => v,
            Err(err) => {
                if informe.dentro_fibra.is_none() && informe.dentro_inalambrica.is_none() {
                    informe.error = Some(err);
                }
                return informe;
            }
        };
        informe.cajas_viables = viabilidad.cajas.len();
        informe.cajas_rechazadas = viabilidad.rechazadas.len();
        if let Some(cercana) = viabilidad
            .cajas
            .iter()
            .min_by(|a, b| a.distancia.total_cmp(&b.distancia))
        {
            informe.recta_m = Some(cercana.distancia);
            informe.caja = (!cercana.nombre.is_empty()).then(|| cercana.nombre.clone());
        }
        if !viabilidad.cajas.is_empty() {
            informe.ruta_m = self
                .ruta(&token, lat, lng, &viabilidad.cajas)
                .ok()
                .flatten();
        }
        if !informe.fibra_factible() && !viabilidad.rechazadas.is_empty() {
            let subconjunto = &viabilidad.rechazadas[..viabilidad.rechazadas.len().min(8)];
            informe.ruta_alternativa_m = self.ruta(&token, lat, lng, subconjunto).ok().flatten();
        }
        informe
    }
}

fn parsear_json(
    resp: reqwest::blocking::Response,
    ruta: &str,
) -> std::result::Result<Value, String> {
    if !resp.status().is_success() {
        return Err(format!("HTTP {} en {ruta}", resp.status().as_u16()));
    }
    let cuerpo = resp
        .bytes()
        .map_err(|e| format!("error leyendo {ruta}: {e}"))?;
    serde_json::from_slice(&cuerpo).map_err(|e| format!("JSON inválido en {ruta}: {e}"))
}

/// Nombre de asset (`index-*.js`) dentro de un texto.
fn buscar_asset(texto: &str, prefijo: &str, sufijo: &str) -> Option<String> {
    let mut pos = 0usize;
    while let Some(rel) = texto[pos..].find(prefijo) {
        let inicio = pos + rel;
        let resto = &texto[inicio..];
        let fin = resto
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(resto.len());
        let candidato = &resto[..fin];
        if candidato.ends_with(sufijo) && candidato.len() > prefijo.len() + sufijo.len() {
            return Some(candidato.to_string());
        }
        pos = inicio + prefijo.len();
    }
    None
}

/// Credenciales públicas del SPA (`username`/`password` cerca de `/login`).
fn extraer_credenciales(js: &str) -> Option<(String, String)> {
    let idx = js.find("\"/login\"").or_else(|| js.find("'/login'"))?;
    let inicio = idx.saturating_sub(320);
    let ventana = &js[inicio..(idx + 320).min(js.len())];
    let usuario = extraer_campo_js(ventana, "username")?;
    let clave = extraer_campo_js(ventana, "password")?;
    Some((usuario, clave))
}

fn extraer_campo_js(s: &str, clave: &str) -> Option<String> {
    for sep in [":\"", ":'", ": \"", ": '"] {
        let aguja = format!("{clave}{sep}");
        if let Some(pos) = s.find(&aguja) {
            let comilla = aguja.chars().last()?;
            let resto = &s[pos + aguja.len()..];
            let fin = resto.find(comilla)?;
            let valor = &resto[..fin];
            if !valor.is_empty() {
                return Some(valor.to_string());
            }
        }
    }
    None
}

fn parsear_viabilidad(valor: &Value) -> Option<Viabilidad> {
    let datos = valor.get("data")?;
    let cajas = |clave: &str| -> Vec<Caja> {
        datos[clave]
            .as_array()
            .map(|lista| {
                lista
                    .iter()
                    .filter_map(|c| {
                        Some(Caja {
                            nombre: c.get("name")?.as_str().unwrap_or("").to_string(),
                            lat: c.get("lat")?.as_f64()?,
                            lng: c.get("lng")?.as_f64()?,
                            distancia: c.get("distance").and_then(Value::as_f64).unwrap_or(0.0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(Viabilidad {
        viable: datos
            .get("viable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        cajas: cajas("boxes"),
        rechazadas: cajas("refused_boxes"),
    })
}

fn parsear_geojson(raiz: &Value) -> Vec<Poligono> {
    let features = raiz["data"]["features"]
        .as_array()
        .or_else(|| raiz["features"].as_array());
    let Some(features) = features else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for feat in features {
        let geom = &feat["geometry"];
        match geom["type"].as_str() {
            Some("Polygon") => {
                if let Some(anillos) = geom["coordinates"].as_array() {
                    if let Some(p) = parsear_anillos(anillos) {
                        out.push(p);
                    }
                }
            }
            Some("MultiPolygon") => {
                if let Some(polys) = geom["coordinates"].as_array() {
                    for poly in polys {
                        if let Some(anillos) = poly.as_array() {
                            if let Some(p) = parsear_anillos(anillos) {
                                out.push(p);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn parsear_anillos(anillos: &[Value]) -> Option<Poligono> {
    let anillo = parsear_anillo(anillos.first()?.as_array()?)?;
    let huecos = anillos
        .iter()
        .skip(1)
        .filter_map(|r| r.as_array().and_then(|a| parsear_anillo(a)))
        .collect();
    Some(Poligono { anillo, huecos })
}

fn parsear_anillo(puntos: &[Value]) -> Option<Vec<(f64, f64)>> {
    let anillo: Vec<(f64, f64)> = puntos
        .iter()
        .filter_map(|p| Some((p[0].as_f64()?, p[1].as_f64()?)))
        .collect();
    (anillo.len() >= 3).then_some(anillo)
}

fn en_alguna_zona(x: f64, y: f64, poligonos: &[Poligono]) -> bool {
    poligonos
        .iter()
        .any(|p| en_anillo(x, y, &p.anillo) && !p.huecos.iter().any(|h| en_anillo(x, y, h)))
}

fn en_anillo(x: f64, y: f64, anillo: &[(f64, f64)]) -> bool {
    if anillo.len() < 3 {
        return false;
    }
    let mut dentro = false;
    let mut j = anillo.len() - 1;
    for i in 0..anillo.len() {
        let (xi, yi) = anillo[i];
        let (xj, yj) = anillo[j];
        let cruza = ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi);
        if cruza {
            dentro = !dentro;
        }
        j = i;
    }
    dentro
}

// ─── Addon ─────────────────────────────────────────────────────────────────

/// Expansor de enlaces cortos (inyectable en tests).
type ExpansorFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Addon `.factn`.
pub struct Factn {
    maps: std::sync::Arc<NetcomMaps>,
    ultimas: Mutex<std::collections::HashMap<String, Ubicacion>>,
    expansor: ExpansorFn,
}

impl Factn {
    /// Addon con Netcom Maps real (`NETCOM_MAPS_URL` opcional).
    pub fn new() -> Self {
        let base = std::env::var("NETCOM_MAPS_URL").unwrap_or_else(|_| MAPS_URL.to_string());
        let http = Client::builder()
            .timeout(TIMEOUT_HTTP)
            .build()
            .expect("cliente HTTP válido");
        let expansor_http = http.clone();
        Self {
            maps: std::sync::Arc::new(NetcomMaps::new(base, http)),
            ultimas: Mutex::new(std::collections::HashMap::new()),
            expansor: Arc::new(move |url: &str| expandir_enlace(&expansor_http, url)),
        }
    }

    /// Addon con cliente inyectado (tests).
    pub fn with(maps: std::sync::Arc<NetcomMaps>) -> Self {
        Self {
            maps,
            ultimas: Mutex::new(std::collections::HashMap::new()),
            // Por defecto no se sale a la red al expandir enlaces.
            expansor: Arc::new(|_| None),
        }
    }

    /// Sustituye el expansor de enlaces cortos (tests).
    pub fn with_expansor(
        mut self,
        expansor: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.expansor = Arc::new(expansor);
        self
    }
}

impl Default for Factn {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Factn {
    fn commands(&self) -> Vec<String> {
        vec!["factn".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let chat = ctx.chat_jid().to_string();
        let mut ubicacion = ctx
            .message
            .as_ref()
            .and_then(|m| extraer_de_mensaje(&m.message));

        // Ubicación en vivo: recuerda el último punto y lo reutiliza cuando la
        // actualización final llega sin coordenadas.
        if let Some(datos) = ctx
            .message
            .as_ref()
            .and_then(|m| crate::sa::unwrap_message(&m.message).location_data.as_ref())
        {
            if datos.is_live {
                let mut ultimas = whatsbot_core::lock(&self.ultimas);
                match ubicacion {
                    Some(u) => {
                        ultimas.insert(chat.clone(), u);
                    }
                    None => ubicacion = ultimas.get(&chat).copied(),
                }
            }
        }

        if ubicacion.is_none() {
            let texto = ctx.args.join(" ");
            ubicacion = extraer_explicitas(&texto);
            // Enlaces cortos de Google Maps: se expanden y se reintenta.
            if ubicacion.is_none() {
                for url in urls_en(&texto) {
                    if let Some(final_url) = (self.expansor)(url) {
                        if let Some(u) = extraer_coordenadas(&final_url) {
                            ubicacion = Some(u);
                            break;
                        }
                    }
                }
            }
        }
        let Some(u) = ubicacion else {
            let _ = ctx.react("❓");
            return ctx.reply(
                "📍 Envíame una ubicación de WhatsApp o escribe `.factn <lat,lng>` o `.factn <enlace de Google Maps>`.",
            );
        };
        let _ = ctx.react("📍");
        let informe = self.maps.informe(u.lat, u.lng);
        ctx.reply(&informe.texto(self.maps.base()))?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;
    use std::sync::Arc;

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    #[test]
    fn extrae_formatos() {
        let casos = [
            (
                "https://www.google.com/maps/@10.244512,-68.006834,17z",
                10.244512,
                -68.006834,
            ),
            (
                "https://www.google.com/maps/place/X/@10.2,-68.01,15z/data=!3m1!4b1!4m6!8m2!3d10.244243!4d-68.006923",
                10.244243,
                -68.006923,
            ),
            (
                "https://maps.google.com/?q=10.2217,-68.0045",
                10.2217,
                -68.0045,
            ),
            ("mira 10.20075, -68.00362 porfa", 10.20075, -68.00362),
            ("geo:10.15,-68.02", 10.15, -68.02),
            (
                "https://www.openstreetmap.org/#map=15/10.17/-68.01",
                10.17,
                -68.01,
            ),
            ("10°14'40.2\"N 68°00'24.9\"W", 10.2445, -68.006916),
        ];
        for (texto, lat, lng) in casos {
            let u =
                extraer_coordenadas(texto).unwrap_or_else(|| panic!("sin ubicación en {texto:?}"));
            assert!((u.lat - lat).abs() < 1e-3, "{texto}: lat {}", u.lat);
            assert!((u.lng - lng).abs() < 1e-3, "{texto}: lng {}", u.lng);
        }
        assert!(extraer_coordenadas("hola mundo").is_none());
        assert!(extraer_coordenadas("0,0").is_none());
        // Precios sin 4 decimales no se confunden con coordenadas.
        assert!(extraer_coordenadas("cuesta 10,50 dólares").is_none());
    }

    #[test]
    fn extrae_de_mensaje_nativo() {
        let msg = Message {
            location_data: Some(whatsbot_core::message::LocationData {
                latitude: 10.24,
                longitude: -68.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(extraer_de_mensaje(&msg), Ubicacion::nueva(10.24, -68.0));
        // Actualización final sin coordenadas: no aporta ubicación.
        let final_msg = Message {
            location_data: Some(whatsbot_core::message::LocationData {
                latitude: 0.0,
                longitude: 0.0,
                is_final: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(extraer_de_mensaje(&final_msg).is_none());
        // Texto y cita.
        let texto = Message::text("https://maps.google.com/?q=10.5,-68.5");
        assert_eq!(extraer_de_mensaje(&texto), Ubicacion::nueva(10.5, -68.5));
    }

    #[test]
    fn informe_aplica_el_criterio_de_400_m() {
        let informe = Informe {
            lat: 10.0,
            lng: -68.0,
            ruta_m: Some(250.0),
            caja: Some("Caja 1".into()),
            ..Default::default()
        };
        assert!(informe.fibra_factible());
        let texto = informe.texto(MAPS_URL);
        assert!(texto.contains("FIBRA FACTIBLE"), "{texto}");
        assert!(texto.contains("Caja 1"), "{texto}");

        let lejos = Informe {
            ruta_m: Some(401.0),
            cajas_viables: 1,
            ..Default::default()
        };
        assert!(!lejos.fibra_factible());
        assert!(lejos.texto(MAPS_URL).contains("REQUIERE EVALUACIÓN"));

        let sin = Informe {
            error: Some("sin red".into()),
            ..Default::default()
        };
        assert!(sin.texto(MAPS_URL).contains("No pude verificar"));

        let rechazadas = Informe {
            cajas_rechazadas: 2,
            ..Default::default()
        };
        assert!(rechazadas.texto(MAPS_URL).contains("SIN CAJAS VIABLES"));
    }

    fn respuesta_satn(valor: serde_json::Value) -> Response {
        Response::ok("application/json", valor.to_string().into_bytes())
    }

    fn servidor_maps() -> String {
        let (url, _h) = serve_many(10, |peticion| {
            if peticion.starts_with("GET / HTTP") {
                Response::ok(
                    "text/html",
                    b"<script src=\"/assets/index-abc.js\"></script>".to_vec(),
                )
            } else if peticion.starts_with("GET /assets/index-abc.js") {
                Response::ok(
                    "application/javascript",
                    b"import './useAuthStore-xyz.js'".to_vec(),
                )
            } else if peticion.starts_with("GET /assets/useAuthStore-xyz.js") {
                Response::ok(
                    "application/javascript",
                    b"const f=()=>\"/login\"; x={username:\"demo\",password:\"clave\"}".to_vec(),
                )
            } else if peticion.starts_with("POST /api/login") {
                respuesta_satn(json!({"success": true, "data": {"new_token": "tok"}}))
            } else if peticion.contains("coverageType=fiber") {
                respuesta_satn(
                    json!({"data": {"features": [{"geometry": {"type": "Polygon", "coordinates": [[[-68.1, 9.9], [-67.9, 9.9], [-67.9, 10.1], [-68.1, 10.1], [-68.1, 9.9]]]}}]}}),
                )
            } else if peticion.contains("coverageType=wireless") {
                respuesta_satn(json!({"data": {"features": []}}))
            } else if peticion.contains("/api/viability") {
                respuesta_satn(
                    json!({"success": true, "data": {"viable": true, "boxes": [{"name": "Caja 7", "lat": 10.001, "lng": -68.001, "distance": 120.0}], "refused_boxes": []}}),
                )
            } else if peticion.starts_with("POST /api/osrm/routes") {
                respuesta_satn(
                    json!({"success": true, "data": {"shortestRoute": {"routes": [{"distance": 310.0}]}}}),
                )
            } else {
                Response {
                    status: 404,
                    content_type: "text/plain",
                    body: Vec::new(),
                }
            }
        });
        url
    }

    #[test]
    fn consulta_real_contra_servidor_local() {
        let maps = Arc::new(NetcomMaps::new(servidor_maps(), cliente()));
        let informe = maps.informe(10.0, -68.0);
        assert_eq!(informe.error, None);
        assert_eq!(informe.dentro_fibra, Some(true));
        assert_eq!(informe.dentro_inalambrica, Some(false));
        assert_eq!(informe.cajas_viables, 1);
        assert_eq!(informe.caja.as_deref(), Some("Caja 7"));
        assert_eq!(informe.ruta_m, Some(310.0));
        assert!(informe.fibra_factible());

        // La segunda consulta usa las cachés de token y polígonos.
        let otra = maps.informe(10.0, -68.0);
        assert_eq!(otra.ruta_m, Some(310.0));
    }

    #[test]
    fn acepta_punto_o_coma_decimal() {
        let casos = [
            ("69.01010,-10.01010", 69.01010, -10.01010),
            ("69,01010,-10,01010", 69.01010, -10.01010),
            ("10.2445, -68,0068", 10.2445, -68.0068),
            ("10,2445 -68.0068", 10.2445, -68.0068),
            ("10;2445;-68;0068", 10.2445, -68.0068),
        ];
        for (texto, lat, lng) in casos {
            let u = extraer_explicitas(texto).unwrap_or_else(|| panic!("no se detectó {texto:?}"));
            assert!((u.lat - lat).abs() < 1e-6, "{texto}: lat {}", u.lat);
            assert!((u.lng - lng).abs() < 1e-6, "{texto}: lng {}", u.lng);
        }
        // Un precio con dos decimales no se confunde en el texto libre.
        assert!(extraer_coordenadas("cuesta 1.234,56 dólares").is_none());
        assert!(parsear_par_tolerante("1.234,56", 4).is_none());
    }

    #[test]
    fn hosts_y_redirecciones_seguras() {
        for buena in [
            "https://maps.app.goo.gl/abc",
            "https://goo.gl/maps/abc",
            "https://www.google.com/maps/@10.2,-68.0,17z",
            "https://maps.google.co.ve/?q=10.2,-68.0",
        ] {
            assert!(host_permitido(buena), "{buena} debía permitirse");
        }
        for mala in [
            "http://127.0.0.1:8080/admin",
            "http://169.254.169.254/latest",
            "https://evil.test/x",
            "https://maps.app.goo.gl@evil.test/x",
            "https://google.com/",
            "ftp://maps.app.goo.gl/x",
            "no es url",
        ] {
            assert!(!host_permitido(mala), "{mala} no debía permitirse");
        }

        // Redirección relativa dentro del host permitido.
        assert_eq!(
            resolver_redireccion("https://maps.app.goo.gl/abc", "/maps/@10.2,-68.0,17z").as_deref(),
            Some("https://maps.app.goo.gl/maps/@10.2,-68.0,17z")
        );
        // A otro host permitido.
        assert!(
            resolver_redireccion(
                "https://maps.app.goo.gl/abc",
                "https://www.google.com/maps/@10.2,-68.0,17z"
            )
            .is_some()
        );
        // Host prohibido y redirección inválida.
        assert!(
            resolver_redireccion("https://maps.app.goo.gl/abc", "https://evil.test/x").is_none()
        );
        assert!(
            resolver_redireccion("https://maps.app.goo.gl/abc", "http://169.254.169.254/")
                .is_none()
        );

        // Sin red no se intenta expandir un host no permitido.
        assert!(expandir_enlace(&cliente(), "https://evil.test/x").is_none());

        // Extracción de URLs del texto.
        let texto = "mira https://maps.app.goo.gl/abc. y http://x.test/y, ok";
        assert_eq!(
            urls_en(texto),
            vec!["https://maps.app.goo.gl/abc", "http://x.test/y"]
        );
    }

    #[test]
    fn addon_expande_enlace_corto() {
        let maps = Arc::new(NetcomMaps::new(servidor_maps(), cliente()));
        let addon = Factn::with(maps).with_expansor(|url: &str| {
            assert_eq!(url, "https://maps.app.goo.gl/abc");
            Some("https://www.google.com/maps/@10.0,-68.0,17z".to_string())
        });
        let c = Arc::new(Capture::default());
        let ctx = c.ctx("factn", &["https://maps.app.goo.gl/abc"]);
        addon.handle(&ctx).unwrap();
        assert!(
            c.texts().last().unwrap().contains("FIBRA FACTIBLE"),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn errores_del_cliente() {
        // Login caído: el informe lleva el error y el texto avisa.
        let (url, _h) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        let maps = NetcomMaps::new(url, cliente()).con_credenciales("u", "c");
        let informe = maps.informe(10.0, -68.0);
        assert!(informe.error.is_some());
        assert!(informe.texto(MAPS_URL).contains("No pude verificar"));

        // Polígonos cargados pero viabilidad caída: informe parcial sin error.
        let (url, _h) = serve_many(7, |peticion| {
            if peticion.starts_with("GET / HTTP") {
                Response::ok(
                    "text/html",
                    b"<script src=\"/assets/index-abc.js\"></script>".to_vec(),
                )
            } else if peticion.starts_with("GET /assets/index-abc.js") {
                Response::ok("application/javascript", b"./useAuthStore-xyz.js".to_vec())
            } else if peticion.starts_with("GET /assets/useAuthStore-xyz.js") {
                Response::ok(
                    "application/javascript",
                    b"\"/login\" username:\"u\" password:\"c\"".to_vec(),
                )
            } else if peticion.starts_with("POST /api/login") {
                respuesta_satn(json!({"success": true, "data": {"new_token": "tok"}}))
            } else if peticion.contains("coverageType=") {
                respuesta_satn(json!({"data": {"features": []}}))
            } else {
                Response {
                    status: 500,
                    content_type: "text/plain",
                    body: Vec::new(),
                }
            }
        });
        let maps = NetcomMaps::new(url, cliente());
        let informe = maps.informe(10.0, -68.0);
        assert_eq!(informe.dentro_fibra, Some(false));
        assert_eq!(informe.error, None, "hay datos parciales de polígonos");
    }

    #[test]
    fn recuerda_la_ubicacion_en_vivo() {
        use whatsbot_core::message::LocationData;

        let maps = Arc::new(NetcomMaps::new(servidor_maps(), cliente()));
        let addon = Factn::with(maps);
        let c = Arc::new(Capture::default());

        // Actualización en vivo con coordenadas.
        let mut ctx = c.ctx("factn", &[]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo::default(),
            message: Message {
                location_data: Some(LocationData {
                    latitude: 10.0,
                    longitude: -68.0,
                    is_live: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        addon.handle(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("FIBRA FACTIBLE"));

        // Final sin coordenadas: reutiliza el último punto recordado.
        let mut ctx = c.ctx("factn", &[]);
        ctx.message = Some(Arc::new(whatsbot_core::message::ReceivedMessage {
            info: whatsbot_core::message::MessageInfo::default(),
            message: Message {
                location_data: Some(LocationData {
                    latitude: 0.0,
                    longitude: 0.0,
                    is_live: true,
                    is_final: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
        }));
        addon.handle(&ctx).unwrap();
        assert!(
            c.texts().last().unwrap().contains("FIBRA FACTIBLE"),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn addon_responde_y_usa_la_cita() {
        use whatsbot_core::message::{
            ContextInfo, ExtendedTextMessage, MessageInfo, ReceivedMessage,
        };

        let maps = Arc::new(NetcomMaps::new(servidor_maps(), cliente()));
        let addon = Factn::with(maps);
        let c = Arc::new(Capture::default());

        // Sin ubicación: pide una.
        let mut ctx = c.ctx("factn", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message::text("hola"),
        }));
        addon.handle(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("Envíame una ubicación"));

        // Coordenadas por argumentos.
        let ctx = c.ctx("factn", &["10.0,-68.0"]);
        addon.handle(&ctx).unwrap();
        assert!(
            c.texts().last().unwrap().contains("FIBRA FACTIBLE"),
            "{:?}",
            c.texts()
        );

        // Ubicación citada.
        let mut ctx = c.ctx("factn", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo::default(),
            message: Message {
                extended_text: Some(ExtendedTextMessage {
                    text: Some("factn".into()),
                    context_info: Some(ContextInfo {
                        quoted_message: Some(Box::new(Message {
                            location_data: Some(whatsbot_core::message::LocationData {
                                latitude: 10.0,
                                longitude: -68.0,
                                ..Default::default()
                            }),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        }));
        addon.handle(&ctx).unwrap();
        assert!(c.texts().last().unwrap().contains("FIBRA FACTIBLE"));
    }
}
