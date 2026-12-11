//! `.dolar` / `.euro` / … / `.tasas`: tasas BCV, Binance P2P y Airtm.
//! Réplica de `addons/tasas.go`.
//!
//! Diferencia deliberada: el cliente del BCV valida TLS (el original lo
//! desactivaba con `InsecureSkipVerify`). Nunca se recorta seguridad.

use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;
use whatsbot_core::{Addon, Context, Message, Result};

const MONEDAS: [(&str, &str, &str); 5] = [
    ("dolar", "USD", "Dólar"),
    ("euro", "EUR", "Euro"),
    ("yuan", "CNY", "Yuan"),
    ("lira", "TRY", "Lira"),
    ("rublo", "RUB", "Rublo"),
];

/// Addon de tasas de cambio.
pub struct Tasas {
    bcv_url: String,
    binance_url: String,
    airtm_url: String,
    bcv_http: Client,
    binance_http: Client,
    airtm_http: Client,
}

impl Tasas {
    /// Addon con los servicios reales.
    pub fn new() -> Self {
        let bcv_http = crate::shared::bcv_http(Duration::from_secs(10));
        let binance_http = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("cliente HTTP válido");
        let airtm_http = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("cliente HTTP válido");
        Self {
            bcv_url: "https://www.bcv.org.ve/".into(),
            binance_url: "https://p2p.binance.com/bapi/c2c/v2/friendly/c2c/adv/search".into(),
            airtm_url: "https://rates.airtm.io/".into(),
            bcv_http,
            binance_http,
            airtm_http,
        }
    }

    /// Addon con URLs y clientes inyectados (tests).
    pub fn with(
        bcv_url: impl Into<String>,
        binance_url: impl Into<String>,
        airtm_url: impl Into<String>,
        bcv_http: Client,
        binance_http: Client,
        airtm_http: Client,
    ) -> Self {
        Self {
            bcv_url: bcv_url.into(),
            binance_url: binance_url.into(),
            airtm_url: airtm_url.into(),
            bcv_http,
            binance_http,
            airtm_http,
        }
    }

    fn fetch_bcv(&self) -> Result<String> {
        let response = self
            .bcv_http
            .get(&self.bcv_url)
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .send()
            .map_err(|err| whatsbot_core::CoreError::Message(err.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(whatsbot_core::CoreError::Message(format!(
                "HTTP BCV Falló: {status}"
            )));
        }
        Ok(response.text().unwrap_or_default())
    }

    fn procesar(&self, ctx: &Context, command_used: &str, multiplicador: f64) -> Result<()> {
        let html = self.fetch_bcv()?;
        let valores = parse_valores(&html);

        if command_used == "tasas" {
            if valores.is_empty() {
                return Err(whatsbot_core::CoreError::Message(
                    "Estructura del BCV alterada temporalmente.".into(),
                ));
            }
            let mut respuesta = String::new();
            respuesta.push_str("*🏛️ Tasas de Cambio Oficiales (BCV)*\n\n");
            if multiplicador != 1.0 {
                respuesta.push_str(&format!(
                    "🧮 *Equivalencia para:* {}\n\n",
                    js_number(multiplicador)
                ));
            }
            for (id, _codigo, _nombre) in MONEDAS {
                let Some(data) = valores.get(id) else {
                    continue;
                };
                let total = parse_ves(&Value::String(data.valor.clone())) * multiplicador;
                respuesta.push_str(&format!("• {}: {} VES\n", data.nombre, to_fixed(total, 2)));
            }
            if let Some(fecha) = fecha(&html) {
                respuesta.push_str(&format!("\n📅 {fecha}"));
            }
            ctx.send_quoted(&Message::text(respuesta), ctx.message.as_deref())?;
            return ctx.react("✅");
        }

        for (id, codigo, _nombre) in MONEDAS {
            if command_used != id {
                continue;
            }
            let Some(data) = valores.get(id) else {
                return Err(whatsbot_core::CoreError::Message(format!(
                    "El valor de {codigo} no está disponible en la página."
                )));
            };

            let precio_bcv = parse_ves(&Value::String(data.valor.clone()));
            let total_bcv = precio_bcv * multiplicador;

            if id == "dolar" {
                let mut respuesta = String::new();
                if multiplicador != 1.0 {
                    respuesta.push_str(&format!(
                        "🧮 *Calculando:* {} USD\n\n",
                        js_number(multiplicador)
                    ));
                }
                respuesta.push_str(&format!("🏛 *BCV:* {} VES\n", to_fixed(total_bcv, 2)));
                self.binance(&mut respuesta, precio_bcv, multiplicador);
                self.airtm(&mut respuesta, multiplicador);
                ctx.send_quoted(&Message::text(respuesta.trim()), ctx.message.as_deref())?;
            } else {
                let mut respuesta = String::new();
                if multiplicador != 1.0 {
                    respuesta.push_str(&format!(
                        "🧮 *Calculando:* {} {codigo}\n\n",
                        js_number(multiplicador)
                    ));
                }
                respuesta.push_str(&format!("🏛 *BCV:* {} VES", to_fixed(total_bcv, 2)));
                ctx.send_quoted(&Message::text(respuesta), ctx.message.as_deref())?;
            }

            return ctx.react("✅");
        }

        Ok(())
    }

    fn binance(&self, respuesta: &mut String, precio_bcv: f64, multiplicador: f64) {
        let payload = serde_json::json!({
            "fiat": "VES", "page": 1, "rows": 1, "tradeType": "BUY",
            "asset": "USDT", "payTypes": [], "publisherType": "merchant",
        });
        let response = self
            .binance_http
            .post(&self.binance_url)
            .header("Content-Type", "application/json")
            .header("User-Agent", "Mozilla/5.0")
            .body(payload.to_string())
            .send();
        let Ok(response) = response else {
            respuesta.push_str("🔸 *Binance:* Error de conexión\n");
            return;
        };

        #[derive(Deserialize)]
        struct Data {
            #[serde(default)]
            data: Vec<Entry>,
        }
        #[derive(Deserialize)]
        struct Entry {
            adv: Adv,
        }
        #[derive(Deserialize)]
        struct Adv {
            #[serde(default)]
            price: String,
        }

        let Ok(body) = response.bytes() else {
            respuesta.push_str("🔸 *Binance:* No disponible\n");
            return;
        };
        let Ok(data) = serde_json::from_slice::<Data>(&body) else {
            respuesta.push_str("🔸 *Binance:* No disponible\n");
            return;
        };
        let Some(entry) = data.data.first() else {
            respuesta.push_str("🔸 *Binance:* No disponible\n");
            return;
        };
        let Ok(precio_binance) = entry.adv.price.parse::<f64>() else {
            respuesta.push_str("🔸 *Binance:* No disponible\n");
            return;
        };

        let total = precio_binance * multiplicador;
        let porcentaje = if precio_bcv != 0.0 {
            (precio_binance - precio_bcv) / precio_bcv * 100.0
        } else {
            0.0
        };
        respuesta.push_str(&format!(
            "🔸 *Binance:* {} VES\n📊 *Brecha:* {}%\n",
            to_fixed(total, 2),
            to_fixed(porcentaje, 2)
        ));
    }

    fn airtm(&self, respuesta: &mut String, multiplicador: f64) {
        let response = self.airtm_http.get(&self.airtm_url).send();
        let Ok(response) = response else {
            respuesta.push_str("🔹 *Airtm:* Error de red\n");
            return;
        };
        if !response.status().is_success() {
            respuesta.push_str("🔹 *Airtm:* No disponible\n");
            return;
        }

        #[derive(Deserialize)]
        struct Data {
            #[serde(default)]
            data: std::collections::HashMap<String, Rate>,
        }
        #[derive(Deserialize)]
        struct Rate {
            #[serde(default, rename = "addValue")]
            add_value: Value,
        }

        let Ok(body) = response.bytes() else {
            respuesta.push_str("🔹 *Airtm:* No disponible\n");
            return;
        };
        let Ok(data) = serde_json::from_slice::<Data>(&body) else {
            respuesta.push_str("🔹 *Airtm:* No disponible\n");
            return;
        };
        let Some(rate) = data.data.get("ves/usd") else {
            respuesta.push_str("🔹 *Airtm:* No disponible\n");
            return;
        };
        let Some(precio) = airtm_valor(&rate.add_value) else {
            respuesta.push_str("🔹 *Airtm:* No disponible\n");
            return;
        };
        if precio <= 0.0 || precio.is_nan() {
            respuesta.push_str("🔹 *Airtm:* No disponible\n");
            return;
        }
        respuesta.push_str(&format!(
            "🔹 *Airtm:* {} VES\n",
            to_fixed(precio * multiplicador, 2)
        ));
    }
}

impl Default for Tasas {
    fn default() -> Self {
        Self::new()
    }
}

impl Addon for Tasas {
    fn commands(&self) -> Vec<String> {
        vec![
            "dolar".into(),
            "dólar".into(),
            "euro".into(),
            "yuan".into(),
            "lira".into(),
            "rublo".into(),
            "tasas".into(),
        ]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let multiplicador = multiplicador(&ctx.args);
        let command_used = command_used(&ctx.raw_text);

        if let Err(err) = ctx.react("⏳") {
            tracing::error!(error = %err, "tasas: no se pudo reaccionar");
            let _ = ctx.react("❌");
            return Ok(());
        }

        if let Err(err) = self.procesar(ctx, &command_used, multiplicador) {
            tracing::error!(error = %err, "tasas: error procesando");
            let _ = ctx.react("❌");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Valor {
    valor: String,
    codigo: String,
    nombre: String,
}

fn parse_valores(html: &str) -> std::collections::HashMap<String, Valor> {
    let mut valores = std::collections::HashMap::new();
    for (id, codigo, nombre) in MONEDAS {
        let pattern = format!(
            r#"(?is)id=["']{}["'][\s\S]*?<strong[^>]*>\s*([\d.,]+)\s*</strong>"#,
            regex::escape(id)
        );
        let re = regex::Regex::new(&pattern).expect("regex de moneda válida");
        if let Some(capturas) = re.captures(html) {
            if let Some(m) = capturas.get(1) {
                if !m.as_str().is_empty() {
                    let valor: String = m.as_str().chars().filter(|c| !c.is_whitespace()).collect();
                    valores.insert(
                        id.to_string(),
                        Valor {
                            valor,
                            codigo: codigo.to_string(),
                            nombre: nombre.to_string(),
                        },
                    );
                }
            }
        }
    }
    valores
}

fn fecha(html: &str) -> Option<String> {
    let re = regex::Regex::new(r"Fecha Valor:[^>]*>([^<]+)<").unwrap();
    re.captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty())
}

fn airtm_valor(raw: &Value) -> Option<f64> {
    let s = match raw {
        Value::String(s) => s.trim().to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    if s.is_empty() || s == "null" {
        return None;
    }
    let s = s.trim_matches('"');
    s.parse::<f64>().ok()
}

/// `parseFloat(args[0].replace(',', '.'))` con el recorte de seguridad.
fn multiplicador(args: &[String]) -> f64 {
    let Some(arg) = args.first() else {
        return 1.0;
    };
    let arg = arg.replacen(',', ".", 1);
    match arg.parse::<f64>() {
        Ok(num) if num.is_finite() && !num.is_nan() && num > 0.0 => num.min(999_999_999.0),
        _ => 1.0,
    }
}

/// Limpia prefijo, minúsculas y acentos del primer token.
fn command_used(raw_text: &str) -> String {
    let mut fields = raw_text.split_whitespace();
    let Some(token) = fields.next() else {
        return String::new();
    };
    let token = token.to_lowercase();
    let token = match token.chars().next() {
        Some(first) if ".! /,".contains(first) => token.chars().skip(1).collect(),
        _ => token,
    };
    sin_acentos(&token)
}

fn sin_acentos(s: &str) -> String {
    s.nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect()
}

/// Porta `parseVes()`: distingue `1.009,07` (es-VE) de `1,009.07` (en-US).
pub(crate) fn parse_ves(raw: &Value) -> f64 {
    match raw {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::Null => f64::NAN,
        Value::String(s) => parse_ves_texto(s),
        other => parse_ves_texto(&other.to_string()),
    }
}

fn parse_ves_texto(s: &str) -> f64 {
    let s: String = s
        .chars()
        .filter(|r| r.is_ascii_digit() || *r == '.' || *r == ',')
        .collect();
    if s.is_empty() {
        return f64::NAN;
    }

    let last_comma = s.rfind(',');
    let last_dot = s.rfind('.');

    let s = match (last_comma, last_dot) {
        (Some(comma), Some(dot)) => {
            if comma > dot {
                s.replace('.', "").replacen(',', ".", 1)
            } else {
                s.replace(',', "")
            }
        }
        (Some(_), None) => s.replacen(',', ".", 1),
        (None, Some(_)) => {
            let partes: Vec<&str> = s.split('.').collect();
            if partes.len() > 2 || partes.get(1).map(|p| p.len()) == Some(3) {
                partes.join("")
            } else {
                s
            }
        }
        (None, None) => s,
    };

    s.parse::<f64>().unwrap_or(f64::NAN)
}

fn to_fixed(n: f64, digits: usize) -> String {
    if n.is_nan() || n.is_infinite() {
        return "NaN".to_string();
    }
    format!("{n:.digits$}")
}

/// Imita `${n}` de JavaScript: sin decimales innecesarios.
fn js_number(n: f64) -> String {
    format!("{n}")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn tasas_con_airtm(url: String) -> Tasas {
        Tasas::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            url,
            cliente(),
            cliente(),
            cliente(),
        )
    }

    #[test]
    fn tasas_commands() {
        let got = Tasas::new().commands();
        let want = ["dolar", "dólar", "euro", "yuan", "lira", "rublo", "tasas"];
        assert_eq!(got.len(), want.len());
        for (i, w) in want.iter().enumerate() {
            assert_eq!(got[i], *w, "comando {i}");
        }
    }

    #[test]
    fn tasas_parse_ves() {
        let casos: Vec<(Value, f64)> = vec![
            (serde_json::json!("1.009,07"), 1009.07),
            (serde_json::json!("1,009.07"), 1009.07),
            (serde_json::json!("1.009"), 1009.0),
            (serde_json::json!("36,50"), 36.5),
            (serde_json::json!("36.50"), 36.5),
            (serde_json::json!("0,85"), 0.85),
            (serde_json::json!("  1.234.567,89 "), 1234567.89),
            (serde_json::json!("abc"), f64::NAN),
            (serde_json::json!(""), f64::NAN),
            (serde_json::json!(42.5), 42.5),
        ];
        for (entrada, want) in casos {
            let got = parse_ves(&entrada);
            if want.is_nan() {
                assert!(got.is_nan(), "parse_ves({entrada})={got}, esperaba NaN");
            } else {
                assert!(
                    (got - want).abs() < 0.0001,
                    "parse_ves({entrada})={got}, esperaba {want}"
                );
            }
        }
    }

    #[test]
    fn tasas_multiplicador() {
        let casos: Vec<(&str, f64)> = vec![
            ("", 1.0),
            ("2", 2.0),
            ("2,5", 2.5),
            ("0", 1.0),
            ("-3", 1.0),
            ("abc", 1.0),
            ("1e9999", 1.0),
        ];
        for (entrada, want) in casos {
            let args: Vec<String> = if entrada.is_empty() {
                vec![]
            } else {
                vec![entrada.to_string()]
            };
            assert_eq!(multiplicador(&args), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn tasas_command_used() {
        let casos = [
            (",dolar", "dolar"),
            ("!DÓLAR", "dolar"),
            ("/euro", "euro"),
            (".tasas", "tasas"),
            ("  ,yuan ", "yuan"),
            ("", ""),
            ("rublo", "rublo"),
        ];
        for (entrada, want) in casos {
            assert_eq!(command_used(entrada), want, "entrada={entrada:?}");
        }
    }

    #[test]
    fn tasas_sin_acentos() {
        assert_eq!(sin_acentos("Dólar Día Ñandú"), "Dolar Dia Nandu");
    }

    #[test]
    fn tasas_airtm_numerico() {
        for cuerpo in [
            r#"{"data":{"ves/usd":{"addValue":1111.03}}}"#,
            r#"{"data":{"ves/usd":{"addValue":"1111.03"}}}"#,
        ] {
            let body = cuerpo.as_bytes().to_vec();
            let (url, _h) = serve_many(1, move |_| Response::ok("application/json", body.clone()));
            let tasas = tasas_con_airtm(url);
            let mut out = String::new();
            tasas.airtm(&mut out, 1.0);
            assert!(out.contains("Airtm:"), "out={out:?} cuerpo={cuerpo}");
            assert!(out.contains("1111.03 VES"), "out={out:?} cuerpo={cuerpo}");
        }
    }

    #[test]
    fn tasas_parse_valores_y_fecha() {
        let html = r#"<div id="dolar"><strong> 36,50 </strong></div>
            <div id="euro"><strong> 40,10 </strong></div>
            <span>Fecha Valor: <b> 07/12/2026 </b></span>"#;
        let valores = parse_valores(html);
        assert_eq!(valores["dolar"].valor, "36,50");
        assert_eq!(valores["euro"].valor, "40,10");
        assert!(!valores.contains_key("yuan"));
        assert_eq!(fecha(html).as_deref(), Some("07/12/2026"));
    }

    #[test]
    fn tasas_flujo_tasas() {
        let html = r#"<div id="dolar"><strong> 36,50 </strong></div>
            <div id="euro"><strong> 40,10 </strong></div>
            <div id="yuan"><strong> 5,00 </strong></div>
            <div id="lira"><strong> 1,10 </strong></div>
            <div id="rublo"><strong> 0,40 </strong></div>
            <span>Fecha Valor: <b> 07/12/2026 </b></span>"#
            .as_bytes()
            .to_vec();
        let (url, _h) = serve_many(1, move |_| Response::ok("text/html", html.clone()));
        let tasas = Tasas::with(
            url,
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            cliente(),
            cliente(),
            cliente(),
        );
        let c = Arc::new(Capture::default());
        let ctx = Context {
            command: "tasas".into(),
            raw_text: ",tasas".into(),
            ..c.ctx("tasas", &[])
        };
        tasas.handle(&ctx).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Tasas de Cambio Oficiales (BCV)"));
        assert!(texts[0].contains("Dólar: 36.50 VES"));
        assert!(texts[0].contains("📅 07/12/2026"));
    }

    fn tasas_con_bcv(url: String) -> Tasas {
        Tasas::with(
            url,
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            cliente(),
            cliente(),
            cliente(),
        )
    }

    fn ctx_cmd(c: &Arc<Capture>, raw: &str) -> Context {
        let mut partes = raw.split_whitespace();
        let _ = partes.next();
        let args: Vec<String> = partes.map(|s| s.to_string()).collect();
        Context {
            command: "x".into(),
            raw_text: raw.into(),
            args,
            ..c.ctx("x", &[])
        }
    }

    #[test]
    fn tasas_bcv_errores() {
        // Error de conexión.
        let tasas = tasas_con_bcv("http://127.0.0.1:1".into());
        let c = Arc::new(Capture::default());
        tasas.handle(&ctx_cmd(&c, ",tasas")).unwrap();
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "❌".to_string()]);

        // HTTP no exitoso.
        let (url, handle) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/html",
            body: Vec::new(),
        });
        let tasas = tasas_con_bcv(url);
        let c = Arc::new(Capture::default());
        tasas.handle(&ctx_cmd(&c, ",tasas")).unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn tasas_sin_monedas_y_con_multiplicador() {
        // Página sin monedas: error controlado en `.tasas`.
        let (url, handle) = serve_many(1, |_| Response::ok("text/html", b"<html></html>".to_vec()));
        let tasas = tasas_con_bcv(url);
        let c = Arc::new(Capture::default());
        tasas.handle(&ctx_cmd(&c, ",tasas")).unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Multiplicador: cabecera de equivalencia y monedas ausentes omitidas.
        let html = r#"<div id="dolar"><strong> 36,50 </strong></div>"#;
        let (url, handle) = serve_many(1, move |_| {
            Response::ok("text/html", html.as_bytes().to_vec())
        });
        let tasas = tasas_con_bcv(url);
        let c = Arc::new(Capture::default());
        tasas.handle(&ctx_cmd(&c, ",tasas 2")).unwrap();
        handle.join().unwrap();
        let texto = &c.texts()[0];
        assert!(texto.contains("Equivalencia para:* 2"), "{texto}");
        assert!(texto.contains("Dólar: 73.00 VES"), "{texto}");
    }

    #[test]
    fn tasas_moneda_faltante() {
        let (url, handle) = serve_many(1, |_| Response::ok("text/html", b"<html></html>".to_vec()));
        let tasas = tasas_con_bcv(url);
        let c = Arc::new(Capture::default());
        tasas.handle(&ctx_cmd(&c, ",dolar")).unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }

    #[test]
    fn tasas_dolar_y_otra_moneda_con_multiplicador() {
        let html = r#"<div id="dolar"><strong> 36,50 </strong></div>
            <div id="euro"><strong> 40,10 </strong></div>"#;

        let (url, handle) = serve_many(1, move |_| {
            Response::ok("text/html", html.as_bytes().to_vec())
        });
        let tasas = tasas_con_bcv(url);
        let c = Arc::new(Capture::default());
        tasas.handle(&ctx_cmd(&c, ",dolar 2")).unwrap();
        handle.join().unwrap();
        let texto = &c.texts()[0];
        assert!(texto.contains("*Calculando:* 2 USD"), "{texto}");
        assert!(texto.contains("🏛 *BCV:* 73.00 VES"), "{texto}");
        assert!(texto.contains("*Binance:* Error de conexión"), "{texto}");
        assert!(texto.contains("*Airtm:* Error de red"), "{texto}");

        let (url, handle) = serve_many(1, move |_| {
            Response::ok("text/html", html.as_bytes().to_vec())
        });
        let tasas = tasas_con_bcv(url);
        let c = Arc::new(Capture::default());
        tasas.handle(&ctx_cmd(&c, ",euro 2")).unwrap();
        handle.join().unwrap();
        let texto = &c.texts()[0];
        assert!(texto.contains("*Calculando:* 2 EUR"), "{texto}");
        assert!(texto.contains("🏛 *BCV:* 80.20 VES"), "{texto}");
    }

    #[test]
    fn tasas_binance_ramas() {
        let con_binance = |url: String| {
            Tasas::with(
                "http://127.0.0.1:1",
                url,
                "http://127.0.0.1:1",
                cliente(),
                cliente(),
                cliente(),
            )
        };

        // Éxito con brecha.
        let (url, handle) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"40.0"}}]}"#.to_vec(),
            )
        });
        let tasas = con_binance(url);
        let mut out = String::new();
        tasas.binance(&mut out, 36.5, 1.0);
        handle.join().unwrap();
        assert!(out.contains("*Binance:* 40.00 VES"), "{out}");
        assert!(out.contains("*Brecha:* 9.59%"), "{out}");

        // Sin datos, precio no numérico y JSON inválido.
        for cuerpo in [
            r#"{"data":[]}"#,
            r#"{"data":[{"adv":{"price":"x"}}]}"#,
            "no json",
        ] {
            let body = cuerpo.as_bytes().to_vec();
            let (url, handle) =
                serve_many(1, move |_| Response::ok("application/json", body.clone()));
            let tasas = con_binance(url);
            let mut out = String::new();
            tasas.binance(&mut out, 1.0, 1.0);
            handle.join().unwrap();
            assert!(out.contains("No disponible"), "cuerpo={cuerpo} out={out}");
        }

        // BCV cero: la brecha se informa como 0 y el multiplicador se aplica.
        let (url, handle) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"40.0"}}]}"#.to_vec(),
            )
        });
        let tasas = con_binance(url);
        let mut out = String::new();
        tasas.binance(&mut out, 0.0, 2.0);
        handle.join().unwrap();
        assert!(out.contains("80.00 VES"), "{out}");
        assert!(out.contains("*Brecha:* 0.00%"), "{out}");
    }

    #[test]
    fn tasas_airtm_ramas() {
        // HTTP no exitoso.
        let (url, handle) = serve_many(1, |_| Response {
            status: 500,
            content_type: "application/json",
            body: Vec::new(),
        });
        let tasas = tasas_con_airtm(url);
        let mut out = String::new();
        tasas.airtm(&mut out, 1.0);
        handle.join().unwrap();
        assert!(out.contains("No disponible"), "{out}");

        // JSON inválido, sin ves/usd, addValue nulo o no positivo.
        for cuerpo in [
            "no json",
            r#"{"data":{}}"#,
            r#"{"data":{"ves/usd":{"addValue":null}}}"#,
            r#"{"data":{"ves/usd":{"addValue":0}}}"#,
            r#"{"data":{"ves/usd":{"addValue":-1}}}"#,
        ] {
            let body = cuerpo.as_bytes().to_vec();
            let (url, handle) =
                serve_many(1, move |_| Response::ok("application/json", body.clone()));
            let tasas = tasas_con_airtm(url);
            let mut out = String::new();
            tasas.airtm(&mut out, 1.0);
            handle.join().unwrap();
            assert!(out.contains("No disponible"), "cuerpo={cuerpo} out={out}");
        }

        // Multiplicador aplicado.
        let body = br#"{"data":{"ves/usd":{"addValue":"2.5"}}}"#.to_vec();
        let (url, handle) = serve_many(1, move |_| Response::ok("application/json", body.clone()));
        let tasas = tasas_con_airtm(url);
        let mut out = String::new();
        tasas.airtm(&mut out, 2.0);
        handle.join().unwrap();
        assert!(out.contains("5.00 VES"), "{out}");
    }

    #[test]
    fn tasas_airtm_valor_y_formato() {
        assert_eq!(airtm_valor(&serde_json::json!(null)), None);
        assert_eq!(airtm_valor(&serde_json::json!("")), None);
        assert_eq!(airtm_valor(&serde_json::json!("null")), None);
        assert_eq!(airtm_valor(&serde_json::json!("\"2.5\"")), Some(2.5));
        assert_eq!(airtm_valor(&serde_json::json!("2.5")), Some(2.5));
        assert_eq!(airtm_valor(&serde_json::json!(3)), Some(3.0));
        assert_eq!(airtm_valor(&serde_json::json!("x")), None);

        assert_eq!(to_fixed(f64::NAN, 2), "NaN");
        assert_eq!(to_fixed(f64::INFINITY, 2), "NaN");
        assert_eq!(to_fixed(1.234, 2), "1.23");
        assert_eq!(js_number(2.0), "2");
        assert_eq!(js_number(2.5), "2.5");
        assert_eq!(Tasas::default().commands().len(), 7);
    }

    #[test]
    fn tasas_parse_ves_y_fecha_varias() {
        assert!(parse_ves(&serde_json::json!(null)).is_nan());
        assert!(parse_ves(&serde_json::json!(true)).is_nan());
        assert_eq!(fecha("<span>Fecha Valor: <b>  </b></span>"), None);
        assert_eq!(fecha("sin fecha"), None);
    }

    #[test]
    fn tasas_handle_sin_reaccion() {
        let tasas = tasas_con_bcv("http://127.0.0.1:1".into());
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_cmd(&c, ",tasas");
        ctx.react_hook = Some(Arc::new(|_| {
            Err(whatsbot_core::CoreError::Message("sin reacción".into()))
        }));
        tasas.handle(&ctx).unwrap();
        assert!(c.texts().is_empty());
    }
}
