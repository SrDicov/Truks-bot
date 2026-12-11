//! `.graf` y publicación programada en el canal. Réplica de `addons/channel.go`
//! y de `channel_report.go`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use regex::Regex;
use reqwest::blocking::Client;
use serde_json::Value;
use whatsbot_core::{Addon, BackgroundFn, Context, CoreError, Jid, Result, paths};

use crate::channel_chart::{Historial, Punto, chart_png, fmt, numero};
use crate::tasas::parse_ves;

type NowFn = Arc<dyn Fn() -> DateTime<Local> + Send + Sync>;
type ChartFn = Arc<dyn Fn() -> Result<Vec<u8>> + Send + Sync>;
type SendImageFn = Arc<dyn Fn(&Jid, &[u8], &str) -> Result<()> + Send + Sync>;
type SendTextFn = Arc<dyn Fn(&Jid, &str) -> Result<()> + Send + Sync>;

/// Valor de una moneda en la página del BCV.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Valor {
    /// Valor tal cual aparece.
    pub valor: String,
    /// Código ISO.
    pub codigo: String,
    /// Nombre.
    pub nombre: String,
}

/// Datos del reporte.
#[derive(Debug, Clone, Default)]
pub struct ChannelData {
    /// Texto del reporte.
    pub mensaje: String,
    /// Dólar BCV.
    pub bcv_usd: f64,
    /// Euro BCV.
    pub bcv_eur: f64,
    /// USDT Binance.
    pub binance_usdt: Option<f64>,
    /// Fecha del BCV.
    pub fecha: String,
    /// Momento del reporte.
    pub now: DateTime<Local>,
}

/// Mapa de puntos por fecha.
#[derive(Debug, Clone, Default)]
pub struct Serie {
    /// Fechas ordenadas.
    pub fechas: Vec<String>,
    /// Puntos por fecha.
    pub datos: HashMap<String, Punto>,
}

impl Serie {
    /// Punto más reciente hasta `fecha`.
    pub fn hasta(&self, fecha: &str) -> Option<Punto> {
        let clave = format!("{fecha}z");
        let idx = self.fechas.partition_point(|f| *f < clave);
        if idx == 0 {
            return None;
        }
        self.datos.get(&self.fechas[idx - 1]).cloned()
    }
}

/// Variaciones porcentuales.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Variacion {
    /// Dólar.
    pub bcv: f64,
    /// Euro.
    pub eur: f64,
    /// Binance.
    pub bin: f64,
    /// Brecha.
    pub brecha: f64,
}

fn var_pct(actual: f64, prev: f64) -> f64 {
    if prev == 0.0 || prev.is_nan() {
        return f64::NAN;
    }
    (actual - prev) / prev * 100.0
}

fn variacion(serie: &Serie, fecha: &str, bcv: f64, eur: f64, bin: f64, brecha: f64) -> Variacion {
    let Some(p) = serie.hasta(fecha) else {
        let nan = f64::NAN;
        return Variacion {
            bcv: nan,
            eur: nan,
            bin: nan,
            brecha: nan,
        };
    };
    let mut out = Variacion {
        bcv: var_pct(bcv, numero(&p.bcv_usd)),
        eur: var_pct(eur, numero(&p.bcv_eur)),
        bin: var_pct(bin, numero(&p.binance_usdt)),
        brecha: f64::NAN,
    };
    let pb = numero(&p.bcv_usd);
    let pbin = numero(&p.binance_usdt);
    if pb > 0.0 && pbin > 0.0 && !brecha.is_nan() {
        out.brecha = brecha - (pbin - pb) / pb * 100.0;
    }
    out
}

/// Formato es-VE con 2 decimales (`1.016,30`).
pub fn fmt_ves(v: f64) -> String {
    if v.is_nan() || v.is_infinite() {
        return "—".to_string();
    }
    fmt(v, 2)
}

/// Porcentaje con signo.
pub fn fmt_pct(v: f64) -> String {
    if v.is_nan() || v.is_infinite() {
        return "—".to_string();
    }
    let signo = if v > 0.0 { "+" } else { "" };
    format!("{signo}{}%", fmt_ves(v))
}

/// Bolívares con signo.
pub fn fmt_bs(v: f64) -> String {
    if v.is_nan() || v.is_infinite() {
        return "—".to_string();
    }
    let signo = if v > 0.0 { "+" } else { "" };
    format!("{signo}{} Bs", fmt_ves(v))
}

/// Flecha según el signo.
pub fn signo(v: f64) -> &'static str {
    if v > 0.0 {
        "📈"
    } else if v < 0.0 {
        "📉"
    } else {
        "➖"
    }
}

const DIAS: [&str; 7] = [
    "Domingo",
    "Lunes",
    "Martes",
    "Miércoles",
    "Jueves",
    "Viernes",
    "Sábado",
];
const MESES: [&str; 12] = [
    "Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic",
];

fn a_vet(t: DateTime<Local>) -> DateTime<chrono::FixedOffset> {
    t.with_timezone(&chrono::FixedOffset::west_opt(4 * 3600).expect("offset válido"))
}

/// Fecha y hora en VET (UTC-4).
pub fn fecha_hora(t: DateTime<Local>) -> String {
    let vet = a_vet(t);
    let hora = {
        let h = vet.hour() % 12;
        if h == 0 { 12 } else { h }
    };
    let ampm = if vet.hour() >= 12 { "PM" } else { "AM" };
    format!(
        "{}, {} {} {} • 🕒 {}:{:02} {} (VET)",
        DIAS[vet.weekday().num_days_from_sunday() as usize],
        vet.day(),
        MESES[vet.month0() as usize],
        vet.year(),
        hora,
        vet.minute(),
        ampm
    )
}

/// Texto del reporte (mismo formato que `channel.js`).
pub fn reporte(data: &ChannelData, serie: &Serie) -> String {
    let now = data.now;
    let bcv = data.bcv_usd;
    let eur = data.bcv_eur;
    let bin = data.binance_usdt.unwrap_or(0.0);
    let brecha = if bcv > 0.0 && bin > 0.0 {
        (bin - bcv) / bcv * 100.0
    } else {
        f64::NAN
    };
    let ayer = (a_vet(now) - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let v_ayer = variacion(serie, &ayer, bcv, eur, bin, brecha);

    let mut out = String::new();
    out.push_str("💵 *REPORTE CAMBIARIO — VENEZUELA*\n");
    out.push_str(&format!("📅 {}\n\n", fecha_hora(now)));
    out.push_str("🏛 *BCV Oficial*\n");
    out.push_str(&format!(
        "• USD: *Bs. {}*  {} {} ({})\n",
        fmt_ves(bcv),
        signo(v_ayer.bcv),
        fmt_pct(v_ayer.bcv),
        fmt_bs(bcv * v_ayer.bcv / 100.0)
    ));
    out.push_str(&format!(
        "• EUR: *Bs. {}*  {} {} ({})\n\n",
        fmt_ves(eur),
        signo(v_ayer.eur),
        fmt_pct(v_ayer.eur),
        fmt_bs(eur * v_ayer.eur / 100.0)
    ));
    out.push_str("🔸 *Binance P2P (Mediana)*\n");
    if data.binance_usdt.is_none() || bin <= 0.0 {
        out.push_str("• USDT: No disponible\n\n");
    } else {
        out.push_str(&format!(
            "• USDT: *Bs. {}*  {} {} ({})\n\n",
            fmt_ves(bin),
            signo(v_ayer.bin),
            fmt_pct(v_ayer.bin),
            fmt_bs(bin * v_ayer.bin / 100.0)
        ));
    }
    out.trim().to_string()
}

/// Texto tipo `channelBuildMessage`.
pub fn build_message(
    valores: &HashMap<String, Valor>,
    precio_usdt: Option<f64>,
    fecha: &str,
) -> String {
    let mut out = String::new();
    out.push_str("💵 *Actualización del Dólar & Euro*\n");
    out.push_str(&format!("📅 {fecha}\n\n"));
    for key in ["dolar", "euro"] {
        let Some(dato) = valores.get(key) else {
            continue;
        };
        out.push_str(&format!(
            "🌍 *{} ({})*\n🏛 BCV: {}\n",
            dato.nombre, dato.codigo, dato.valor
        ));
        if let Some(precio) = precio_usdt {
            let p_bcv = parse_ves(&Value::String(dato.valor.clone()));
            let etiqueta = if key == "euro" { "Ref. USDT" } else { "USDT" };
            out.push_str(&format!("🔸 Binance ({etiqueta}): {}\n", fmt(precio, 2)));
            if !p_bcv.is_nan() && p_bcv != 0.0 {
                out.push_str(&format!(
                    "📊 Brecha: {}%\n\n",
                    fmt((precio - p_bcv) / p_bcv * 100.0, 2)
                ));
            } else {
                out.push('\n');
            }
        } else {
            out.push_str("🔸 Binance: No disponible\n\n");
        }
    }
    out
}

/// Historial persistido (esquema Go).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct HistorialArchivo {
    /// Última actualización.
    #[serde(rename = "lastUpdate", default)]
    pub last_update: String,
    /// Puntos diarios.
    #[serde(default)]
    pub daily: Vec<Value>,
    /// Puntos intradía.
    #[serde(default)]
    pub intraday: Vec<Value>,
}

fn fecha_de(item: &Value) -> String {
    item.get("date")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Añade un punto al historial con recortes de 7/90 días.
pub fn hist_actualizar(
    h: &mut HistorialArchivo,
    bcv: f64,
    eur: f64,
    bin: f64,
    now: DateTime<Local>,
) {
    let vet = a_vet(now);
    let hoy = vet.format("%Y-%m-%d").to_string();
    let entry = serde_json::json!({
        "timestamp": now.with_timezone(&Utc).to_rfc3339(),
        "date": hoy,
        "bcv_usd": bcv,
        "bcv_eur": eur,
        "binance_usdt": bin,
    });
    h.intraday.push(entry.clone());
    let corte7 = (vet - chrono::Duration::days(7))
        .format("%Y-%m-%d")
        .to_string();
    h.intraday.retain(|it| fecha_de(it) >= corte7);

    let mut reemplazado = false;
    for it in h.daily.iter_mut() {
        if fecha_de(it) == hoy {
            if let Some(map) = it.as_object_mut() {
                for (k, v) in entry.as_object().unwrap() {
                    map.insert(k.clone(), v.clone());
                }
            }
            reemplazado = true;
            break;
        }
    }
    if !reemplazado {
        h.daily.push(entry);
    }
    let corte90 = (vet - chrono::Duration::days(90))
        .format("%Y-%m-%d")
        .to_string();
    h.daily.retain(|it| fecha_de(it) >= corte90);
    h.last_update = now.with_timezone(&Utc).to_rfc3339();
}

/// Addon `.graf` + publicación programada.
#[derive(Clone)]
pub struct Channel {
    bcv_url: String,
    binance_url: String,
    http: Client,
    state_path: PathBuf,
    history_path: PathBuf,
    now: NowFn,
    target: String,
    schedule: Vec<u32>,
    chart: ChartFn,
    send_image: SendImageFn,
    send_text: SendTextFn,
}

fn boxed_image(ctx: &Context) -> SendImageFn {
    let ctx = ctx.clone();
    Arc::new(
        move |jid: &Jid, data: &[u8], caption: &str| match &ctx.transport {
            Some(transport) => transport.send_image(jid, data, caption, &[]),
            None => Err(CoreError::Message("cliente no disponible".into())),
        },
    )
}

fn boxed_text(ctx: &Context) -> SendTextFn {
    let ctx = ctx.clone();
    Arc::new(move |jid: &Jid, text: &str| match &ctx.transport {
        Some(transport) => transport
            .send_message(jid, &whatsbot_core::Message::text(text))
            .map(|_| ()),
        None => Err(CoreError::Message("cliente no disponible".into())),
    })
}

impl Channel {
    /// Addon con URLs y estado reales.
    pub fn new() -> Self {
        let history_path = paths::data_path(&["assets", "statistics", "rates_history.json"]);
        let chart_history = history_path.clone();
        Self {
            bcv_url: "https://www.bcv.org.ve/".into(),
            binance_url: "https://p2p.binance.com/bapi/c2c/v2/friendly/c2c/adv/search".into(),
            http: crate::shared::bcv_http(Duration::from_secs(15)),
            state_path: paths::data_path(&["assets", "statistics", "channel_state.json"]),
            history_path,
            now: Arc::new(Local::now),
            target: std::env::var("NEWS_CHANNEL_ID").unwrap_or_default(),
            schedule: vec![6, 12, 15, 18],
            chart: Arc::new(move || {
                let h: Historial = paths::read_json(&chart_history)?;
                chart_png(&h, Local::now())
            }),
            send_image: Arc::new(|_, _, _| Ok(())),
            send_text: Arc::new(|_, _| Ok(())),
        }
    }

    /// Addon con dependencias inyectadas (tests).
    pub fn with(
        bcv_url: impl Into<String>,
        binance_url: impl Into<String>,
        state_path: impl Into<PathBuf>,
        history_path: impl Into<PathBuf>,
        now: impl Fn() -> DateTime<Local> + Send + Sync + 'static,
    ) -> Self {
        let mut addon = Self::new();
        addon.bcv_url = bcv_url.into();
        addon.binance_url = binance_url.into();
        addon.state_path = state_path.into();
        addon.history_path = history_path.into();
        addon.now = Arc::new(now);
        // La gráfica por defecto debe leer el historial inyectado, no el real.
        let chart_history = addon.history_path.clone();
        addon.chart = Arc::new(move || {
            let h: Historial = paths::read_json(&chart_history)?;
            chart_png(&h, Local::now())
        });
        addon
    }

    /// Sustituye la generación de la gráfica (tests).
    pub fn with_chart(
        mut self,
        chart: impl Fn() -> Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.chart = Arc::new(chart);
        self
    }

    /// Sustituye los envíos al canal (tests).
    pub fn with_senders(
        mut self,
        send_image: impl Fn(&Jid, &[u8], &str) -> Result<()> + Send + Sync + 'static,
        send_text: impl Fn(&Jid, &str) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.send_image = Arc::new(send_image);
        self.send_text = Arc::new(send_text);
        self
    }

    /// Sustituye el destino del canal (tests).
    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = target.into();
        self
    }

    fn fetch_bcv_html(&self) -> Result<String> {
        let response = self
            .http
            .get(&self.bcv_url)
            .header("User-Agent", "Mozilla/5.0")
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message("BCV caído".into()));
        }
        response
            .text()
            .map_err(|err| CoreError::Message(err.to_string()))
    }

    /// Mediana de las ofertas USDT/VES de Binance P2P.
    pub fn fetch_binance(&self) -> Result<f64> {
        let payload = r#"{"fiat":"VES","page":1,"rows":10,"tradeType":"BUY","asset":"USDT","payTypes":[],"publisherType":"merchant"}"#;
        let response = self
            .http
            .post(&self.binance_url)
            .header("Content-Type", "application/json")
            .header("User-Agent", "Mozilla/5.0")
            .body(payload)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        let body = response
            .bytes()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        #[derive(serde::Deserialize)]
        struct Parsed {
            #[serde(default)]
            data: Vec<Oferta>,
        }
        #[derive(serde::Deserialize)]
        struct Oferta {
            adv: Adv,
        }
        #[derive(serde::Deserialize)]
        struct Adv {
            #[serde(default)]
            price: String,
        }
        let parsed: Parsed =
            serde_json::from_slice(&body).map_err(|err| CoreError::Message(err.to_string()))?;
        let mut precios: Vec<f64> = parsed
            .data
            .iter()
            .filter_map(|o| o.adv.price.parse::<f64>().ok())
            .filter(|p| *p > 0.0)
            .collect();
        if precios.is_empty() {
            return Err(CoreError::Message("sin ofertas".into()));
        }
        precios.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med = if precios.len() % 2 == 0 {
            (precios[precios.len() / 2 - 1] + precios[precios.len() / 2]) / 2.0
        } else {
            precios[precios.len() / 2]
        };
        Ok(med)
    }

    /// Serie de puntos válidos del historial.
    pub fn serie_actual(&self) -> Serie {
        let h: Historial = paths::read_json(&self.history_path).unwrap_or_default();
        let mut datos: HashMap<String, Punto> = HashMap::new();
        for p in h.daily.iter().chain(h.intraday.iter()) {
            if numero(&p.bcv_usd) > 0.0 && numero(&p.binance_usdt) > 0.0 {
                datos.insert(p.date.clone(), p.clone());
            }
        }
        let mut fechas: Vec<String> = datos.keys().cloned().collect();
        fechas.sort();
        Serie { fechas, datos }
    }

    /// Consulta BCV + Binance y arma el reporte.
    pub fn obtener_mensaje(&self) -> Result<ChannelData> {
        let html = self.fetch_bcv_html()?;
        let monedas = [("dolar", "USD", "Dólar"), ("euro", "EUR", "Euro")];
        let mut valores: HashMap<String, Valor> = HashMap::new();
        let mut bcv_usd = 0.0;
        let mut bcv_eur = 0.0;
        for (key, codigo, nombre) in monedas {
            let re = Regex::new(&format!(
                r#"(?is)id=["']{}["'][\s\S]*?<strong[^>]*>\s*([\d.,]+)\s*</strong>"#,
                regex::escape(key)
            ))
            .expect("regex válida");
            if let Some(caps) = re.captures(&html) {
                let valor = caps
                    .get(1)
                    .map(|m| m.as_str().replace(' ', ""))
                    .unwrap_or_default();
                let info = Valor {
                    valor: valor.clone(),
                    codigo: codigo.to_string(),
                    nombre: nombre.to_string(),
                };
                valores.insert(key.to_string(), info);
                let parsed = parse_ves(&Value::String(valor));
                if key == "dolar" {
                    bcv_usd = parsed;
                } else {
                    bcv_eur = parsed;
                }
            }
        }
        if valores.is_empty() {
            return Err(CoreError::Message("BCV sin datos".into()));
        }

        let precio = self.fetch_binance().ok();
        let fecha = Regex::new(r"(?is)Fecha Valor:[^>]*>([^<]+)<")
            .expect("regex válida")
            .captures(&html)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_else(|| "Hoy".to_string());

        let now = (self.now)();
        let mut data = ChannelData {
            bcv_usd,
            bcv_eur,
            binance_usdt: precio,
            fecha,
            now,
            mensaje: String::new(),
        };
        data.mensaje = reporte(&data, &self.serie_actual());
        Ok(data)
    }

    /// Guarda el punto del historial si hay datos.
    pub fn save_history(&self, bcv: f64, eur: f64, binance: Option<f64>, now: DateTime<Local>) {
        if bcv == 0.0 {
            return;
        }
        let Some(binance) = binance else {
            return;
        };
        let mut h: HistorialArchivo = paths::read_json(&self.history_path).unwrap_or_default();
        hist_actualizar(&mut h, bcv, eur, binance, now);
        let _ = paths::write_json(&self.history_path, &h);
    }

    /// Último evento publicado.
    pub fn last_post(&self) -> String {
        #[derive(serde::Deserialize, Default)]
        struct State {
            #[serde(rename = "lastId", default)]
            last_id: String,
        }
        paths::read_json::<State>(&self.state_path)
            .unwrap_or_default()
            .last_id
    }

    /// Guarda el último evento publicado.
    pub fn save_last_post(&self, id: &str) {
        let _ = paths::write_json(&self.state_path, &serde_json::json!({"lastId": id}));
    }

    /// Hora objetivo (VET) según el horario.
    pub fn target_hour(&self, now: DateTime<Local>) -> i64 {
        let vet = now.with_timezone(&chrono::FixedOffset::west_opt(4 * 3600).expect("offset"));
        let h = vet.hour();
        let mut target: i64 = -1;
        for v in &self.schedule {
            if h >= *v {
                target = *v as i64;
            }
        }
        target
    }

    /// Publica la gráfica y/o el texto en el canal.
    pub fn publicar(&self, jid: &Jid, mensaje: &str, con_grafica: bool) -> Result<()> {
        if con_grafica {
            if let Ok(png) = (self.chart)() {
                if !png.is_empty() {
                    if (self.send_image)(jid, &png, mensaje).is_ok() {
                        return Ok(());
                    }
                    tracing::error!("CHANNEL: no se pudo enviar la gráfica");
                }
            }
        }
        (self.send_text)(jid, mensaje)
    }

    fn publicar_canal(&self, ctx: &Context, data: &ChannelData) -> Result<()> {
        if self.target.is_empty() {
            let _ = ctx.react("❌");
            return ctx.reply("⚠️ NEWS_CHANNEL_ID no está configurado.");
        }
        match Jid::parse(&self.target) {
            Ok(jid) if jid.server == "newsletter" => {}
            _ => {
                let _ = ctx.react("❌");
                return ctx.reply("❌ NEWS_CHANNEL_ID inválido: debe ser un canal @newsletter.");
            }
        }
        if ctx.transport.is_none() {
            let _ = ctx.react("❌");
            return ctx.reply("❌ Sin cliente de WhatsApp para publicar en el canal.");
        }
        let jid = Jid::parse(&self.target).expect("JID validado");
        let con_grafica = true;
        // Se conservan las dependencias inyectadas (gráfica incluida) y solo
        // se sustituyen los envíos por los del contexto.
        let publicar = Channel {
            send_image: boxed_image(ctx),
            send_text: boxed_text(ctx),
            ..self.clone()
        };
        if let Err(err) = publicar.publicar(&jid, &data.mensaje, con_grafica) {
            tracing::error!(error = %err, "CHANNEL: no se pudo publicar en el canal");
            let _ = ctx.react("❌");
            return ctx.reply(&format!("❌ No pude publicar en el canal: {err}"));
        }
        ctx.react("✅")
    }

    fn tick(&self) {
        let now = (self.now)();
        let current_hour = now
            .with_timezone(&chrono::FixedOffset::west_opt(4 * 3600).expect("offset"))
            .hour();
        let target_hour = self.target_hour(now);
        if target_hour == -1 {
            return;
        }
        let event_id = format!("{}-{}", a_vet(now).format("%Y-%m-%d"), target_hour);
        if self.last_post() == event_id {
            return;
        }
        let is_late = current_hour as i64 > target_hour
            || (current_hour as i64 == target_hour && now.minute() > 20);
        let Ok(data) = self.obtener_mensaje() else {
            return;
        };
        self.save_history(data.bcv_usd, data.bcv_eur, data.binance_usdt, now);
        let mut mensaje = data.mensaje.clone();
        if is_late {
            mensaje = format!(
                "🙇🏻‍♂️ *Disculpa la demora*, aquí tienes el reporte correspondiente a las {target_hour}:00.\n\n{mensaje}"
            );
        }
        let Ok(jid) = Jid::parse(&self.target) else {
            return;
        };
        let chart_all = std::env::var("CHANNEL_CHART_ALL_POSTS")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let con_grafica = target_hour == 18 || chart_all;
        if self.publicar(&jid, &mensaje, con_grafica).is_ok() {
            self.save_last_post(&event_id);
        }
    }
}

impl Default for Channel {
    fn default() -> Self {
        Self::new()
    }
}

/// `true` si `.graf` debe publicar en el canal.
pub fn wants_channel(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.trim().to_lowercase().as_str(),
            "canal" | "channel" | "publicar" | "news"
        )
    })
}

impl Addon for Channel {
    fn commands(&self) -> Vec<String> {
        vec!["graf".into()]
    }

    fn init(&self) -> Option<BackgroundFn> {
        if self.target.is_empty() {
            return None;
        }
        let channel = self.clone();
        Some(Arc::new(move |_transport, _store| {
            let channel = channel.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                    channel.tick();
                }
            });
            Ok(())
        }))
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        ctx.react("📊")?;
        let data = match self.obtener_mensaje() {
            Ok(data) => data,
            Err(_) => {
                return ctx.reply("❌ Error: No pude obtener las tasas en este momento.");
            }
        };
        if wants_channel(&ctx.args) {
            return self.publicar_canal(ctx, &data);
        }
        if let Ok(png) = (self.chart)() {
            if !png.is_empty() && ctx.send_image(&png, &data.mensaje).is_ok() {
                return ctx.react("✅");
            }
        }
        ctx.reply(&data.mensaje)?;
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::TimeZone;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;

    fn ahora() -> DateTime<Local> {
        // 2026-11-30 22:00 en VET, expresado en Local para no depender del TZ del host.
        chrono::FixedOffset::west_opt(4 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 11, 30, 22, 0, 0)
            .unwrap()
            .with_timezone(&Local)
    }

    #[test]
    fn channel_commands() {
        assert_eq!(Channel::new().commands(), vec!["graf".to_string()]);
    }

    #[test]
    fn reporte_formato() {
        let mut datos = HashMap::new();
        datos.insert(
            "2026-11-29".to_string(),
            Punto {
                date: "2026-11-29".into(),
                bcv_usd: serde_json::json!(924.7),
                bcv_eur: serde_json::json!(1012.5),
                binance_usdt: serde_json::json!(1091.7),
            },
        );
        let serie = Serie {
            fechas: vec!["2026-11-29".into()],
            datos,
        };
        let data = ChannelData {
            bcv_usd: 928.5454,
            bcv_eur: 1016.3022,
            binance_usdt: Some(1089.0),
            now: ahora(),
            ..Default::default()
        };
        let msg = reporte(&data, &serie);
        for want in [
            "REPORTE CAMBIARIO",
            "Bs. 928,55",
            "Bs. 1.016,30",
            "Bs. 1.089,00",
            "EUR",
        ] {
            assert!(msg.contains(want), "mensaje sin {want:?}:\n{msg}");
        }
        for no_quiero in ["Evolución", "Periodo", "vs Ayer", "vs 7d", "vs 30d", "```"] {
            assert!(
                !msg.contains(no_quiero),
                "mensaje no debería contener {no_quiero:?}"
            );
        }
        assert!(!msg.contains("928,54540000"), "decimales crudos");
    }

    #[test]
    fn last_post_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("channel_state.json"),
            dir.path().join("rates_history.json"),
            ahora,
        );
        assert_eq!(addon.last_post(), "");
        addon.save_last_post("2026-11-24-18");
        assert_eq!(addon.last_post(), "2026-11-24-18");
    }

    #[test]
    fn wants_channel_tabla() {
        for arg in ["canal", "CANAL", "channel", "publicar", "news"] {
            assert!(wants_channel(&[arg.to_string()]), "{arg} debería publicar");
        }
        for args in [
            vec![],
            vec!["hola".to_string()],
            vec!["grafica".to_string()],
        ] {
            assert!(!wants_channel(&args), "{args:?} no debería publicar");
        }
    }

    #[test]
    fn target_invalido() {
        for (target, esperado) in [("", "NEWS_CHANNEL_ID"), ("123@s.whatsapp.net", "inválido")] {
            let dir = tempfile::tempdir().unwrap();
            let addon = Channel::with(
                "http://127.0.0.1:1",
                "http://127.0.0.1:1",
                dir.path().join("state.json"),
                dir.path().join("history.json"),
                ahora,
            )
            .with_target(target);
            let c = Arc::new(Capture::default());
            addon
                .publicar_canal(
                    &c.ctx("graf", &[]),
                    &ChannelData {
                        mensaje: "x".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
            let texts = c.texts();
            assert!(
                !texts.is_empty() && texts[0].contains(esperado),
                "target={target:?} respuesta={texts:?}"
            );
            assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
        }
    }

    #[test]
    fn obtener_mensaje() {
        let (bcv, _h1) = serve_many(1, |_| {
            Response::ok(
                "text/html",
                b"<div id=\"dolar\"><strong> 928,55 </strong></div>\n<div id=\"euro\"><strong> 1.010,20 </strong></div>\n<span>Fecha Valor: <span>28/11/2026</span></span>"
                    .to_vec(),
            )
        });
        let (binance, _h2) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"1082.00"}}]}"#.to_vec(),
            )
        });
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            bcv,
            binance,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        let data = addon.obtener_mensaje().unwrap();
        for want in ["Bs. 928,55", "Bs. 1.082,00", "REPORTE CAMBIARIO"] {
            assert!(
                data.mensaje.contains(want),
                "mensaje sin {want:?}:\n{}",
                data.mensaje
            );
        }
        assert!((data.bcv_usd - 928.55).abs() < 0.001);
    }

    #[test]
    fn binance_mediana() {
        let (server, _h) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"100"}},{"adv":{"price":"300"}},{"adv":{"price":"200"}},{"adv":{"price":"9999"}},{"adv":{"price":"400"}}]}"#.to_vec(),
            )
        });
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            server,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        assert!((addon.fetch_binance().unwrap() - 300.0).abs() < 0.001);
    }

    #[test]
    fn schedule_vet() {
        let casos = [
            ("2026-11-30T10:00:00Z", 6),
            ("2026-11-30T02:00:00Z", 18),
            ("2026-11-30T05:00:00Z", -1),
        ];
        for (utc, want) in casos {
            let ts = DateTime::parse_from_rfc3339(utc)
                .unwrap()
                .with_timezone(&Local);
            assert_eq!(Channel::new().target_hour(ts), want, "{utc}");
        }
    }

    #[test]
    fn publicar_orden() {
        let enviado = Arc::new(Mutex::new(Vec::<String>::new()));
        let reg_img = enviado.clone();
        let reg_txt = enviado.clone();
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        )
        .with_chart(|| Ok(b"png".to_vec()))
        .with_senders(
            move |_, _, caption| {
                reg_img.lock().unwrap().push(format!("imagen:{caption}"));
                Ok(())
            },
            move |_, texto| {
                reg_txt.lock().unwrap().push(format!("texto:{texto}"));
                Ok(())
            },
        );
        addon.publicar(&Jid::empty(), "hola", true).unwrap();
        assert_eq!(*enviado.lock().unwrap(), vec!["imagen:hola".to_string()]);
        addon.publicar(&Jid::empty(), "solo", false).unwrap();
        assert_eq!(
            *enviado.lock().unwrap(),
            vec!["imagen:hola".to_string(), "texto:solo".to_string()]
        );
    }

    #[test]
    fn publicar_sin_grafica() {
        let imagen = Arc::new(Mutex::new(false));
        let marca = imagen.clone();
        let textos = Arc::new(Mutex::new(Vec::<String>::new()));
        let reg = textos.clone();
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        )
        .with_chart(|| Err(CoreError::Message("sin historial".into())))
        .with_senders(
            move |_, _, _| {
                *marca.lock().unwrap() = true;
                Ok(())
            },
            move |_, texto| {
                reg.lock().unwrap().push(texto.to_string());
                Ok(())
            },
        );
        addon.publicar(&Jid::empty(), "reporte", true).unwrap();
        assert!(!*imagen.lock().unwrap());
        assert_eq!(*textos.lock().unwrap(), vec!["reporte".to_string()]);
    }

    #[test]
    fn publicar_errores() {
        let textos = Arc::new(Mutex::new(Vec::<String>::new()));
        let reg = textos.clone();
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        )
        .with_chart(|| Ok(b"png".to_vec()))
        .with_senders(
            |_, _, _| Err(CoreError::Message("imagen rota".into())),
            move |_, texto| {
                reg.lock().unwrap().push(texto.to_string());
                Ok(())
            },
        );
        addon.publicar(&Jid::empty(), "reporte", true).unwrap();
        assert_eq!(textos.lock().unwrap().len(), 1);

        let addon = addon.with_senders(
            |_, _, _| Ok(()),
            |_, _| Err(CoreError::Message("texto roto".into())),
        );
        assert!(addon.publicar(&Jid::empty(), "reporte", false).is_err());
    }

    #[test]
    fn historial_actualiza_y_recorta() {
        let mut h = HistorialArchivo::default();
        let now = ahora();
        hist_actualizar(&mut h, 100.0, 110.0, 120.0, now);
        assert_eq!(h.daily.len(), 1);
        assert_eq!(h.intraday.len(), 1);
        // Segundo punto del mismo día reemplaza el diario.
        hist_actualizar(&mut h, 101.0, 111.0, 121.0, now);
        assert_eq!(h.daily.len(), 1);
        assert_eq!(h.intraday.len(), 2);
        assert_eq!(h.daily[0]["bcv_usd"], serde_json::json!(101.0));
    }

    #[test]
    fn fecha_hora_formato() {
        let texto = fecha_hora(ahora());
        assert!(texto.contains("VET"), "{texto}");
        assert!(texto.contains("30 Nov 2026"), "{texto}");
        assert!(texto.contains("10:00 PM"), "{texto}");
    }

    #[test]
    fn query_escape_para_tts() {
        assert_eq!(crate::shared::query_escape("a b"), "a+b");
    }

    #[test]
    fn formatos_con_nan_e_infinito() {
        assert_eq!(fmt_ves(f64::NAN), "—");
        assert_eq!(fmt_pct(f64::INFINITY), "—");
        assert_eq!(fmt_bs(f64::NAN), "—");
        assert_eq!(fmt_pct(0.0), format!("{}%", fmt_ves(0.0)));
        assert_eq!(signo(0.0), "➖");
        assert_eq!(signo(-1.0), "📉");
        assert!(var_pct(1.0, f64::NAN).is_nan());
    }

    #[test]
    fn build_message_ramas() {
        let mut valores = HashMap::new();
        valores.insert(
            "dolar".to_string(),
            Valor {
                valor: "100,00".into(),
                codigo: "USD".into(),
                nombre: "Dólar".into(),
            },
        );

        // Con precio USDT y brecha.
        let texto = build_message(&valores, Some(110.0), "hoy");
        assert!(
            texto.contains(&format!("Binance (USDT): {}", fmt(110.0, 2))),
            "{texto}"
        );
        assert!(texto.contains("Brecha"), "{texto}");

        // Sin precio.
        let texto = build_message(&valores, None, "hoy");
        assert!(texto.contains("Binance: No disponible"), "{texto}");

        // Euro usa la etiqueta de referencia.
        valores.insert(
            "euro".to_string(),
            Valor {
                valor: "200,00".into(),
                codigo: "EUR".into(),
                nombre: "Euro".into(),
            },
        );
        let texto = build_message(&valores, Some(100.0), "hoy");
        assert!(texto.contains("Ref. USDT"), "{texto}");

        // Valor no numérico: se informa el precio sin brecha.
        valores.remove("euro");
        valores.insert(
            "dolar".to_string(),
            Valor {
                valor: "abc".into(),
                codigo: "USD".into(),
                nombre: "Dólar".into(),
            },
        );
        let texto = build_message(&valores, Some(100.0), "hoy");
        assert!(!texto.contains("Brecha"), "{texto}");
    }

    #[test]
    fn fetch_errores() {
        let dir = tempfile::tempdir().unwrap();
        let mudo = || {
            Channel::with(
                "http://127.0.0.1:1",
                "http://127.0.0.1:1",
                dir.path().join("state.json"),
                dir.path().join("history.json"),
                ahora,
            )
        };
        // Conexión rechazada.
        assert!(mudo().fetch_bcv_html().is_err());
        assert!(mudo().fetch_binance().is_err());

        // HTTP no exitoso.
        let (url, _h) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/html",
            body: Vec::new(),
        });
        let addon = Channel::with(
            url,
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        assert!(addon.fetch_bcv_html().is_err());

        // JSON inválido y sin ofertas.
        for cuerpo in ["no json", r#"{"data":[]}"#] {
            let body = cuerpo.as_bytes().to_vec();
            let (url, _h) = serve_many(1, move |_| Response::ok("application/json", body.clone()));
            let addon = Channel::with(
                "http://127.0.0.1:1",
                url,
                dir.path().join("state.json"),
                dir.path().join("history.json"),
                ahora,
            );
            assert!(addon.fetch_binance().is_err(), "cuerpo={cuerpo}");
        }
    }

    #[test]
    fn obtener_mensaje_sin_datos() {
        let (url, _h) = serve_many(1, |_| Response::ok("text/html", b"<html></html>".to_vec()));
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            url,
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        assert!(addon.obtener_mensaje().is_err());
    }

    #[test]
    fn serie_actual_filtra_puntos_invalidos() {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join("history.json");
        paths::write_json(
            &history,
            &serde_json::json!({
                "lastUpdate": "",
                "daily": [
                    {"date": "2026-11-29", "bcv_usd": 100.0, "bcv_eur": 110.0, "binance_usdt": 120.0},
                    {"date": "2026-11-30", "bcv_usd": 0, "binance_usdt": 120.0}
                ],
                "intraday": [
                    {"date": "2026-11-28", "bcv_usd": 90.0, "binance_usdt": 0}
                ]
            }),
        )
        .unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            &history,
            ahora,
        );
        let serie = addon.serie_actual();
        assert_eq!(serie.fechas, vec!["2026-11-29".to_string()]);
        assert_eq!(
            serie.hasta("2026-11-29").unwrap().bcv_usd,
            serde_json::json!(100.0)
        );
        // Sin puntos previos devuelve None.
        assert!(serie.hasta("2026-11-28").is_none());
    }

    #[test]
    fn save_history_solo_con_datos() {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join("history.json");
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            &history,
            ahora,
        );
        addon.save_history(0.0, 10.0, Some(20.0), ahora());
        assert!(!history.exists(), "sin BCV no guarda");
        addon.save_history(100.0, 10.0, None, ahora());
        assert!(!history.exists(), "sin Binance no guarda");
        addon.save_history(100.0, 10.0, Some(20.0), ahora());
        assert!(history.exists());
    }

    #[test]
    fn publicar_canal_con_y_sin_transporte() {
        use crate::testutil::RecordingTransport;

        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        )
        .with_target("1205@newsletter")
        .with_chart(|| Ok(b"png".to_vec()));
        let data = ChannelData {
            mensaje: "hola".into(),
            ..Default::default()
        };

        // Sin transporte no publica.
        let c = Arc::new(Capture::default());
        addon.publicar_canal(&c.ctx("graf", &[]), &data).unwrap();
        assert!(
            c.texts().last().unwrap().contains("Sin cliente"),
            "{:?}",
            c.texts()
        );

        // Con transporte publica la gráfica.
        let t = Arc::new(RecordingTransport::new(None));
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("graf", &[]);
        ctx.transport = Some(t.clone());
        addon.publicar_canal(&ctx, &data).unwrap();
        assert_eq!(t.imagenes().len(), 1);
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));

        // Si falla el envío del texto, se informa.
        let mut t2 = RecordingTransport::new(None);
        t2.fail_send = true;
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("graf", &[]);
        ctx.transport = Some(Arc::new(t2));
        let addon_sin_grafica = addon.with_chart(|| Err(CoreError::Message("sin gráfica".into())));
        addon_sin_grafica.publicar_canal(&ctx, &data).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
        assert!(
            c.texts().last().unwrap().contains("No pude publicar"),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn chart_por_defecto_lee_el_historial_inyectado() {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join("history.json");
        paths::write_json(
            &history,
            &serde_json::json!({
                "daily": [
                    {"date": "2026-11-28", "bcv_usd": 99.0, "bcv_eur": 109.0, "binance_usdt": 119.0},
                    {"date": "2026-11-29", "bcv_usd": 100.0, "bcv_eur": 110.0, "binance_usdt": 120.0}
                ]
            }),
        )
        .unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            &history,
            ahora,
        );
        let png = (addon.chart)().unwrap();
        assert!(!png.is_empty());
    }

    #[test]
    fn reporte_sin_binance_y_mediana_par() {
        // Sin precio de Binance: se informa "No disponible" y las variaciones
        // desconocidas salen como "—".
        let data = ChannelData {
            bcv_usd: 100.0,
            bcv_eur: 110.0,
            binance_usdt: None,
            now: ahora(),
            ..Default::default()
        };
        let msg = reporte(&data, &Serie::default());
        assert!(msg.contains("No disponible"), "{msg}");
        assert!(msg.contains('—'), "{msg}");

        // Mediana con número par de ofertas.
        let (server, _h) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"100"}},{"adv":{"price":"200"}}]}"#.to_vec(),
            )
        });
        let dir = tempfile::tempdir().unwrap();
        let addon = Channel::with(
            "http://127.0.0.1:1",
            server,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        assert!((addon.fetch_binance().unwrap() - 150.0).abs() < 0.001);
        assert_eq!(Channel::default().commands(), vec!["graf".to_string()]);
    }

    #[test]
    fn tick_tarde_por_minutos() {
        let (bcv, _h1) = serve_many(1, |_| {
            Response::ok(
                "text/html",
                br#"<div id="dolar"><strong> 100,00 </strong></div>"#.to_vec(),
            )
        });
        let (binance, _h2) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"110"}}]}"#.to_vec(),
            )
        });
        let dir = tempfile::tempdir().unwrap();
        let enviados = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = enviados.clone();
        // 18:30 VET: mismo horario pero pasados 20 minutos → aviso de demora.
        let addon = Channel::with(
            bcv,
            binance,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            || chrono::FixedOffset::west_opt(4 * 3600)
                .unwrap()
                .with_ymd_and_hms(2026, 11, 30, 18, 30, 0)
                .unwrap()
                .with_timezone(&Local),
        )
        .with_target("1205@newsletter")
        .with_chart(|| Ok(b"png".to_vec()))
        .with_senders(
            move |_, _, caption| {
                registro.lock().unwrap().push(caption.to_string());
                Ok(())
            },
            |_, _| Ok(()),
        );
        addon.tick();
        let enviados = enviados.lock().unwrap();
        assert_eq!(enviados.len(), 1);
        assert!(
            enviados[0].contains("Disculpa la demora"),
            "{}",
            enviados[0]
        );
    }

    #[test]
    fn tick_publica_una_vez() {
        let (bcv, _h1) = serve_many(1, |_| {
            Response::ok(
                "text/html",
                b"<div id=\"dolar\"><strong> 100,00 </strong></div>".to_vec(),
            )
        });
        let (binance, _h2) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"110"}}]}"#.to_vec(),
            )
        });
        let dir = tempfile::tempdir().unwrap();
        let enviados = Arc::new(Mutex::new(Vec::<String>::new()));
        let reg_img = enviados.clone();
        let reg_txt = enviados.clone();
        let addon = Channel::with(
            bcv,
            binance,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        )
        .with_target("1205@newsletter")
        .with_chart(|| Ok(b"png".to_vec()))
        .with_senders(
            move |_, _, caption| {
                reg_img.lock().unwrap().push(format!("img:{caption}"));
                Ok(())
            },
            move |_, texto| {
                reg_txt.lock().unwrap().push(format!("txt:{texto}"));
                Ok(())
            },
        );
        addon.tick();
        let vistos = enviados.lock().unwrap();
        assert_eq!(vistos.len(), 1);
        assert!(vistos[0].starts_with("img:"), "{}", vistos[0]);
        assert!(vistos[0].contains("Disculpa la demora"), "{}", vistos[0]);
        drop(vistos);
        assert_eq!(addon.last_post(), "2026-11-30-18");
        // El evento ya publicado no se repite.
        addon.tick();
        assert_eq!(enviados.lock().unwrap().len(), 1);
    }

    #[test]
    fn tick_se_omite() {
        let dir = tempfile::tempdir().unwrap();
        let enviados = Arc::new(Mutex::new(0usize));
        let reg = enviados.clone();
        let base = || {
            Channel::with(
                "http://127.0.0.1:1",
                "http://127.0.0.1:1",
                dir.path().join("state.json"),
                dir.path().join("history.json"),
                ahora,
            )
            .with_target("1205@newsletter")
            .with_senders(
                {
                    let reg = reg.clone();
                    move |_, _, _| {
                        *reg.lock().unwrap() += 1;
                        Ok(())
                    }
                },
                |_, _| Ok(()),
            )
        };

        // Antes del primer horario: nada.
        let temprano = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            || chrono::FixedOffset::west_opt(4 * 3600)
                .unwrap()
                .with_ymd_and_hms(2026, 11, 30, 5, 0, 0)
                .unwrap()
                .with_timezone(&Local),
        );
        assert_eq!(temprano.target_hour((temprano.now)()), -1);
        temprano.tick();

        // Ya publicado.
        let addon = base();
        addon.save_last_post("2026-11-30-18");
        addon.tick();

        // Sin datos del BCV.
        let caido = base();
        caido.tick();

        // Destino inválido con datos: no publica.
        let (bcv, _h1) = serve_many(1, |_| {
            Response::ok(
                "text/html",
                b"<div id=\"dolar\"><strong> 100,00 </strong></div>".to_vec(),
            )
        });
        let (binance, _h2) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"110"}}]}"#.to_vec(),
            )
        });
        let invalido = Channel::with(
            bcv,
            binance,
            dir.path().join("state2.json"),
            dir.path().join("history2.json"),
            ahora,
        )
        .with_target("sin-arroba")
        .with_senders(
            {
                let reg = reg.clone();
                move |_, _, _| {
                    *reg.lock().unwrap() += 1;
                    Ok(())
                }
            },
            |_, _| Ok(()),
        );
        invalido.tick();

        assert_eq!(*enviados.lock().unwrap(), 0, "no debió enviar nada");
    }

    #[test]
    fn handle_ramas() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(Capture::default());

        // Sin tasas.
        let addon = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        addon.handle(&c.ctx("graf", &[])).unwrap();
        assert!(
            c.texts()
                .last()
                .unwrap()
                .contains("No pude obtener las tasas"),
            "{:?}",
            c.texts()
        );

        // Con gráfica: se envía la imagen y se marca ✅.
        let (bcv, _h1) = serve_many(1, |_| {
            Response::ok(
                "text/html",
                b"<div id=\"dolar\"><strong> 100,00 </strong></div>".to_vec(),
            )
        });
        let (binance, _h2) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"110"}}]}"#.to_vec(),
            )
        });
        let con_grafica = Channel::with(
            bcv,
            binance,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        )
        .with_chart(|| Ok(b"png".to_vec()));
        let c = Arc::new(Capture::default());
        con_grafica.handle(&c.ctx("graf", &[])).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
        assert!(c.messages().iter().any(|m| {
            m.image
                .as_ref()
                .map(|i| !i.caption.as_deref().unwrap_or("").is_empty())
                .unwrap_or(false)
        }));

        // Gráfica rota: se envía el texto.
        let (bcv, _h1) = serve_many(1, |_| {
            Response::ok(
                "text/html",
                b"<div id=\"dolar\"><strong> 100,00 </strong></div>".to_vec(),
            )
        });
        let (binance, _h2) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"110"}}]}"#.to_vec(),
            )
        });
        let sin_grafica = Channel::with(
            bcv,
            binance,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        )
        .with_chart(|| Err(CoreError::Message("sin gráfica".into())));
        let c = Arc::new(Capture::default());
        sin_grafica.handle(&c.ctx("graf", &[])).unwrap();
        assert!(
            c.texts().last().unwrap().contains("REPORTE CAMBIARIO"),
            "{:?}",
            c.texts()
        );
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));

        // Argumento de canal: intenta publicar en el canal configurado.
        let (bcv, _h1) = serve_many(1, |_| {
            Response::ok(
                "text/html",
                b"<div id=\"dolar\"><strong> 100,00 </strong></div>".to_vec(),
            )
        });
        let (binance, _h2) = serve_many(1, |_| {
            Response::ok(
                "application/json",
                br#"{"data":[{"adv":{"price":"110"}}]}"#.to_vec(),
            )
        });
        let canal = Channel::with(
            bcv,
            binance,
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        let c = Arc::new(Capture::default());
        canal.handle(&c.ctx("graf", &["canal"])).unwrap();
        assert!(
            c.texts().last().unwrap().contains("NEWS_CHANNEL_ID"),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn boxed_senders_sin_transporte() {
        let ctx = Context::default();
        let imagen = boxed_image(&ctx);
        let texto = boxed_text(&ctx);
        assert!(imagen(&Jid::empty(), b"png", "cap").is_err());
        assert!(texto(&Jid::empty(), "hola").is_err());
    }

    #[test]
    fn init_solo_con_canal() {
        let dir = tempfile::tempdir().unwrap();
        let sin = Channel::with(
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
            dir.path().join("state.json"),
            dir.path().join("history.json"),
            ahora,
        );
        assert!(sin.init().is_none());

        let con = sin.with_target("1205@newsletter");
        // La tarea existe; no se invoca para no dejar un hilo de 60 s en la suite.
        assert!(con.init().is_some());
    }

    #[test]
    fn fecha_hora_doce_horas() {
        let c = |h, m| {
            fecha_hora(
                chrono::FixedOffset::west_opt(4 * 3600)
                    .unwrap()
                    .with_ymd_and_hms(2026, 11, 30, h, m, 0)
                    .unwrap()
                    .with_timezone(&Local),
            )
        };
        assert!(c(0, 30).contains("12:30 AM"), "{}", c(0, 30));
        assert!(c(12, 30).contains("12:30 PM"), "{}", c(12, 30));
        assert!(c(13, 5).contains("1:05 PM"), "{}", c(13, 5));
    }
}
