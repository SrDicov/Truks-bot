//! `.wallpaper` / `.wp`: busca en wallhaven.cc y envía un wallpaper aleatorio.
//! Réplica de `addons/wallpaper.go`.

use std::sync::Arc;
use std::time::Duration;

use reqwest::blocking::Client;
use serde::Deserialize;
use whatsbot_core::{Addon, Context, CoreError, Result};

const MAX_BYTES: u64 = 25 * 1024 * 1024;
const TOP_RESULTS: usize = 12;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

type RngInt = Arc<dyn Fn(usize) -> usize + Send + Sync>;
type RngFloat = Arc<dyn Fn() -> f64 + Send + Sync>;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
/// Resultado de búsqueda de wallhaven.
pub struct Item {
    #[serde(default)]
    path: String,
    #[serde(default)]
    resolution: String,
    #[serde(default)]
    file_size: i64,
    #[serde(default)]
    source: String,
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    data: Vec<Item>,
}

/// Addon de wallpapers.
pub struct Wallpaper {
    http: Client,
    rand_int: RngInt,
    rand_float: RngFloat,
    api_base: String,
}

impl Wallpaper {
    /// Addon con red y aleatoriedad reales.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("cliente HTTP válido"),
            rand_int: Arc::new(|n| {
                use rand::Rng;
                if n == 0 {
                    0
                } else {
                    rand::rng().random_range(0..n)
                }
            }),
            rand_float: Arc::new(|| {
                use rand::Rng;
                rand::rng().random::<f64>()
            }),
            api_base: "https://wallhaven.cc/api/v1/search".into(),
        }
    }

    /// Addon con cliente y aleatoriedad inyectados (tests).
    pub fn with(
        http: Client,
        rand_int: impl Fn(usize) -> usize + Send + Sync + 'static,
        rand_float: impl Fn() -> f64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            http,
            rand_int: Arc::new(rand_int),
            rand_float: Arc::new(rand_float),
            api_base: "https://wallhaven.cc/api/v1/search".into(),
        }
    }

    /// Sustituye la base de la API (tests).
    pub fn with_api_base(mut self, api_base: impl Into<String>) -> Self {
        self.api_base = api_base.into();
        self
    }

    /// Consulta la API y devuelve los elementos con `path`.
    pub fn search(&self, api_url: &str) -> Result<Vec<Item>> {
        let response = self
            .http
            .get(api_url)
            .header("User-Agent", USER_AGENT)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!("HTTP {}", response.status())));
        }
        let parsed: Response = serde_json::from_slice(
            &response
                .bytes()
                .map_err(|err| CoreError::Message(err.to_string()))?,
        )
        .map_err(|err| CoreError::Message(err.to_string()))?;
        Ok(parsed
            .data
            .into_iter()
            .filter(|item| !item.path.is_empty())
            .collect())
    }

    /// Descarga una imagen con límite de tamaño.
    pub fn fetch_image(&self, image_url: &str) -> Result<Vec<u8>> {
        use std::io::Read;
        let response = self
            .http
            .get(image_url)
            .header("User-Agent", USER_AGENT)
            .send()
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!(
                "HTTP {} al descargar la imagen",
                response.status()
            )));
        }
        let mut buf = Vec::new();
        response
            .take(MAX_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|err| CoreError::Message(err.to_string()))?;
        if buf.is_empty() || buf.len() as u64 > MAX_BYTES {
            return Err(CoreError::Message("Imagen vacía o demasiado grande".into()));
        }
        Ok(buf)
    }

    /// Consulta de la API: relevancia si hay término, página aleatoria si no.
    pub fn api_url(&self, query: &str) -> String {
        let mut url = url::Url::parse(&self.api_base).expect("URL válida");
        {
            let mut params = url.query_pairs_mut();
            if !query.is_empty() {
                params.append_pair("q", query);
                params.append_pair("sorting", "relevance");
                params.append_pair("order", "desc");
                params.append_pair("page", "1");
            } else {
                params.append_pair("page", &(1 + (self.rand_int)(5)).to_string());
            }
        }
        url.to_string()
    }

    /// Elige entre los primeros resultados con peso decreciente.
    pub fn pick(&self, items: &[Item], query: &str) -> Item {
        if items.is_empty() {
            return Item::default();
        }
        if query.trim().is_empty() || items.len() == 1 {
            return items[(self.rand_int)(items.len())].clone();
        }
        let n = items.len().min(TOP_RESULTS);
        let weights: Vec<f64> = (0..n).map(|i| 1.0 / ((i + 1) as f64).powf(1.5)).collect();
        let total: f64 = weights.iter().sum();
        let r = (self.rand_float)() * total;
        let mut acc = 0.0;
        for (i, weight) in weights.iter().enumerate() {
            acc += weight;
            if r < acc {
                return items[i].clone();
            }
        }
        items[n - 1].clone()
    }

    fn fail(ctx: &Context, err: &CoreError) -> Result<()> {
        eprintln!("❌ [wallpaper]: {err}");
        ctx.react("❌")
    }
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self::new()
    }
}

/// Texto con resolución, tamaño y fuente.
pub fn caption(item: &Item) -> String {
    let mb = ((item.file_size as f64 / 1024.0 / 102.4).round()) / 10.0;
    let mut lines = vec![format!("🖼️ *{}* · {} MB", item.resolution, mb)];
    if !item.source.is_empty() {
        lines.push(format!("🔗 {}", item.url));
    }
    lines.join("\n")
}

impl Addon for Wallpaper {
    fn commands(&self) -> Vec<String> {
        vec!["wallpaper".into(), "wp".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let query = ctx.args.join(" ").trim().to_string();
        ctx.react("🔍")?;

        let items = match self.search(&self.api_url(&query)) {
            Ok(items) => items,
            Err(err) => return Self::fail(ctx, &err),
        };
        if items.is_empty() {
            ctx.react("❌")?;
            return ctx.reply("Sin resultados para esa búsqueda.");
        }

        let pick = self.pick(&items, &query);
        ctx.react("⏳")?;

        let buffer = match self.fetch_image(&pick.path) {
            Ok(buffer) => buffer,
            Err(err) => return Self::fail(ctx, &err),
        };

        let img = match image::load_from_memory(&buffer) {
            Ok(img) => img,
            Err(err) => return Self::fail(ctx, &CoreError::Message(err.to_string())),
        };
        let img = if img.width() > 1600 || img.height() > 1600 {
            let scale = (1600.0 / img.width() as f64).min(1600.0 / img.height() as f64);
            let w = (img.width() as f64 * scale) as u32;
            let h = (img.height() as f64 * scale) as u32;
            image::DynamicImage::ImageRgba8(image::imageops::resize(
                &img.to_rgba8(),
                w.max(1),
                h.max(1),
                image::imageops::FilterType::Lanczos3,
            ))
        } else {
            img
        };

        let mut out = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
        if let Err(err) = encoder.encode_image(&img) {
            return Self::fail(ctx, &CoreError::Message(err.to_string()));
        }

        if let Err(err) = ctx.send_image(&out, &caption(&pick)) {
            return Self::fail(ctx, &err);
        }
        ctx.react("✅")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testserver::{Response, serve_many};
    use crate::testutil::Capture;
    use image::ImageFormat;

    fn cliente() -> Client {
        Client::builder().build().unwrap()
    }

    fn png_8x8() -> Vec<u8> {
        let mut img = image::RgbaImage::new(8, 8);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        buf
    }

    #[test]
    fn wallpaper_commands() {
        assert_eq!(
            Wallpaper::new().commands(),
            vec!["wallpaper".to_string(), "wp".to_string()]
        );
    }

    #[test]
    fn wallpaper_search_y_fetch() {
        let png = png_8x8();
        let (url, handle) = serve_many(2, move |request| {
            if request.starts_with("GET /api") {
                assert!(request.contains("q=gatos"), "request={request:?}");
                let host = request
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("host")
                            .then(|| value.trim().to_string())
                    })
                    .unwrap_or_default();
                Response::ok(
                    "application/json",
                    format!(
                        r#"{{"data":[{{"path":"http://{host}/img.png","resolution":"1920x1080","file_size":2500000,"source":"wallhaven","url":"https://wallhaven.cc/w/x"}}]}}"#
                    )
                    .into_bytes(),
                )
            } else {
                Response::ok("image/png", png.clone())
            }
        });

        let wallpaper = Wallpaper::with(cliente(), |n| n - 1, || 0.0);
        let items = wallpaper.search(&format!("{url}/api?q=gatos")).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].resolution, "1920x1080");

        let data = wallpaper.fetch_image(&items[0].path).unwrap();
        assert!(!data.is_empty());

        let text = caption(&items[0]);
        for want in ["1920x1080", "wallhaven"] {
            assert!(text.contains(want), "caption {text:?} sin {want:?}");
        }
        handle.join().unwrap();
    }

    #[test]
    fn wallpaper_search_error_http() {
        let (url, _handle) = serve_many(2, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        let wallpaper = Wallpaper::with(cliente(), |n| n - 1, || 0.0);
        assert!(wallpaper.search(&url).is_err());
        assert!(wallpaper.fetch_image(&format!("{url}/x")).is_err());
    }

    #[test]
    fn wallpaper_api_url_relevancia() {
        let wallpaper = Wallpaper::with(cliente(), |_| 3, || 0.0);
        let parsed = url::Url::parse(&wallpaper.api_url("gatos cyberpunk")).unwrap();
        let params: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(params.get("q").map(String::as_str), Some("gatos cyberpunk"));
        assert_eq!(params.get("sorting").map(String::as_str), Some("relevance"));
        assert_eq!(params.get("page").map(String::as_str), Some("1"));

        let parsed = url::Url::parse(&wallpaper.api_url("")).unwrap();
        let params: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(params.get("page").map(String::as_str), Some("4"));
        assert!(!params.contains_key("sorting"));
        assert!(!params.contains_key("q"));
    }

    #[test]
    fn wallpaper_pick_favorece_relevancia() {
        let items: Vec<Item> = (0..30)
            .map(|i| Item {
                path: format!("p{i}"),
                ..Default::default()
            })
            .collect();

        let primero = Wallpaper::with(cliente(), |n| n - 1, || 0.0);
        assert_eq!(primero.pick(&items, "gatos").path, "p0");

        let ultimo = Wallpaper::with(cliente(), |n| n - 1, || 0.999999);
        assert_eq!(ultimo.pick(&items, "gatos").path, "p11");

        let aleatorio = Wallpaper::with(cliente(), |n| n - 1, || 0.0);
        assert_eq!(aleatorio.pick(&items, "").path, "p29");
    }

    #[test]
    fn wallpaper_caption() {
        let item = Item {
            resolution: "1920x1080".into(),
            file_size: 2_500_000,
            source: "wallhaven".into(),
            url: "https://wallhaven.cc/w/x".into(),
            ..Default::default()
        };
        let text = caption(&item);
        assert!(text.contains("1920x1080"));
        assert!(text.contains("wallhaven"));
        assert!(text.contains("2.4 MB"), "text={text:?}");
        let _ = Arc::new(Capture::default());

        // Sin fuente no se añade enlace.
        let sin_fuente = Item {
            resolution: "1x1".into(),
            ..Default::default()
        };
        assert_eq!(caption(&sin_fuente), "🖼️ *1x1* · 0 MB");
    }

    #[test]
    fn wallpaper_rng_real_y_default() {
        let w = Wallpaper::new();
        assert_eq!((w.rand_int)(0), 0);
        assert_eq!((w.rand_int)(1), 0);
        let x = (w.rand_float)();
        assert!((0.0..1.0).contains(&x), "x={x}");
        assert_eq!(Wallpaper::default().commands().len(), 2);
    }

    #[test]
    fn wallpaper_pick_bordes() {
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0);
        assert_eq!(w.pick(&[], "gatos"), Item::default());

        let uno = vec![Item {
            path: "p0".into(),
            ..Default::default()
        }];
        assert_eq!(w.pick(&uno, "gatos").path, "p0");

        // r = total (float 1.0): cae al último por el fallback del acumulador.
        let items: Vec<Item> = (0..3)
            .map(|i| Item {
                path: format!("p{i}"),
                ..Default::default()
            })
            .collect();
        let w = Wallpaper::with(cliente(), |n| n - 1, || 1.0);
        assert_eq!(w.pick(&items, "gatos").path, "p2");
    }

    #[test]
    fn wallpaper_errores_de_conexion_y_json() {
        // Conexión rechazada: cubre los mapeos de error de envío.
        let sin_red = Wallpaper::with(cliente(), |n| n - 1, || 0.0);
        assert!(sin_red.search("http://127.0.0.1:1/x").is_err());
        assert!(sin_red.fetch_image("http://127.0.0.1:1/x").is_err());

        // JSON inválido y cuerpo vacío.
        let (url, handle) = serve_many(2, |request| {
            if request.starts_with("GET /api") {
                Response::ok("application/json", b"no es json".to_vec())
            } else {
                Response::ok("image/png", Vec::new())
            }
        });
        assert!(sin_red.search(&format!("{url}/api")).is_err());
        assert!(sin_red.fetch_image(&format!("{url}/img")).is_err());
        handle.join().unwrap();
    }

    fn png_de(ancho: u32, alto: u32) -> Vec<u8> {
        let mut img = image::RgbaImage::new(ancho, alto);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        buf
    }

    fn servidor_api(png: Vec<u8>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        serve_many(2, move |request| {
            if request.starts_with("GET /api") {
                assert!(request.contains("q=gatos"), "request={request:?}");
                let host = request
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("host")
                            .then(|| value.trim().to_string())
                    })
                    .unwrap_or_default();
                Response::ok(
                    "application/json",
                    format!(
                        r#"{{"data":[{{"path":"http://{host}/img.png","resolution":"1920x1080","file_size":2500000,"source":"wallhaven","url":"https://wallhaven.cc/w/x"}}]}}"#
                    )
                    .into_bytes(),
                )
            } else {
                Response::ok("image/png", png.clone())
            }
        })
    }

    fn ctx_con_transporte(
        c: &Arc<Capture>,
        t: &Arc<crate::testutil::RecordingTransport>,
    ) -> Context {
        use whatsbot_core::Jid;
        use whatsbot_core::message::{MessageInfo, ReceivedMessage};

        let mut ctx = c.ctx("wp", &["gatos"]);
        ctx.send_hook = None; // la imagen va por el transporte, no por el hook
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx.transport = Some(t.clone());
        ctx
    }

    #[test]
    fn wallpaper_handle_envia_imagen() {
        use crate::testutil::RecordingTransport;

        let (url, handle) = servidor_api(png_8x8());
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0).with_api_base(format!("{url}/api"));
        let c = Arc::new(Capture::default());
        let t = Arc::new(RecordingTransport::new(None));
        w.handle(&ctx_con_transporte(&c, &t)).unwrap();
        handle.join().unwrap();

        let imagenes = t.imagenes();
        assert_eq!(imagenes.len(), 1);
        assert!(
            imagenes[0].2.contains("1920x1080"),
            "caption={:?}",
            imagenes[0].2
        );
        let img = image::load_from_memory(&imagenes[0].1).unwrap();
        assert_eq!((img.width(), img.height()), (8, 8));
        assert_eq!(
            c.reactions(),
            vec!["🔍".to_string(), "⏳".to_string(), "✅".to_string()]
        );
    }

    #[test]
    fn wallpaper_handle_redimensiona_grande() {
        use crate::testutil::RecordingTransport;

        let (url, handle) = servidor_api(png_de(1700, 100));
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0).with_api_base(format!("{url}/api"));
        let c = Arc::new(Capture::default());
        let t = Arc::new(RecordingTransport::new(None));
        w.handle(&ctx_con_transporte(&c, &t)).unwrap();
        handle.join().unwrap();

        let img = image::load_from_memory(&t.imagenes()[0].1).unwrap();
        assert_eq!((img.width(), img.height()), (1600, 94));
    }

    #[test]
    fn wallpaper_handle_sin_resultados() {
        let (url, handle) = serve_many(1, |_| {
            Response::ok("application/json", br#"{"data":[]}"#.to_vec())
        });
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0).with_api_base(format!("{url}/api"));
        let c = Arc::new(Capture::default());
        let ctx = c.ctx("wp", &["nada"]);
        w.handle(&ctx).unwrap();
        handle.join().unwrap();
        assert!(c.texts().iter().any(|t| t.contains("Sin resultados")));
        assert_eq!(c.reactions(), vec!["🔍".to_string(), "❌".to_string()]);
    }

    #[test]
    fn wallpaper_handle_errores() {
        use crate::testutil::RecordingTransport;

        // API con error HTTP.
        let (url, handle) = serve_many(1, |_| Response {
            status: 500,
            content_type: "text/plain",
            body: Vec::new(),
        });
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0).with_api_base(format!("{url}/api"));
        let c = Arc::new(Capture::default());
        let t = Arc::new(RecordingTransport::new(None));
        w.handle(&ctx_con_transporte(&c, &t)).unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Imagen con error HTTP.
        let (url, handle) = serve_many(2, |request| {
            if request.starts_with("GET /api") {
                let host = request
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("host")
                            .then(|| value.trim().to_string())
                    })
                    .unwrap_or_default();
                Response::ok(
                    "application/json",
                    format!(r#"{{"data":[{{"path":"http://{host}/img.png"}}]}}"#).into_bytes(),
                )
            } else {
                Response {
                    status: 404,
                    content_type: "text/plain",
                    body: Vec::new(),
                }
            }
        });
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0).with_api_base(format!("{url}/api"));
        let t = Arc::new(RecordingTransport::new(None));
        w.handle(&ctx_con_transporte(&c, &t)).unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Imagen que no decodifica.
        let (url, handle) = servidor_api(b"no es imagen".to_vec());
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0).with_api_base(format!("{url}/api"));
        let t = Arc::new(RecordingTransport::new(None));
        w.handle(&ctx_con_transporte(&c, &t)).unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Error al enviar la imagen.
        let (url, handle) = servidor_api(png_8x8());
        let w = Wallpaper::with(cliente(), |n| n - 1, || 0.0).with_api_base(format!("{url}/api"));
        let mut ctx = c.ctx("wp", &["gatos"]);
        ctx.send_hook = Some(Arc::new(|_| Err(CoreError::Message("sin red".into()))));
        w.handle(&ctx).unwrap();
        handle.join().unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));
    }
}
