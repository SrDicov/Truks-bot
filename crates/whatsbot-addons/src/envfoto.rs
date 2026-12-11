//! `.envfoto`: envía una imagen al canal configurado. Réplica de
//! `addons/envfoto.go`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local};
use image::Rgba;
use reqwest::blocking::Client;
use whatsbot_core::{Addon, Context, CoreError, Jid, Result, paths};

use crate::draw::{lienzo, png, texto};

type NowFn = Arc<dyn Fn() -> DateTime<Local> + Send + Sync>;
type SendFn = Arc<dyn Fn(&Context, &Jid, &[u8], &str) -> Result<()> + Send + Sync>;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8";

/// Addon de envío de imágenes al canal.
pub struct Envfoto {
    http: Client,
    now: NowFn,
    channel: String,
    send: SendFn,
}

impl Envfoto {
    /// Addon con la configuración del entorno.
    pub fn new() -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("cliente HTTP válido"),
            now: Arc::new(Local::now),
            channel: std::env::var("NEWS_CHANNEL_ID").unwrap_or_default(),
            send: Arc::new(enviar_canal),
        }
    }

    /// Addon con canal, envío, reloj y HTTP inyectados (tests).
    pub fn with(
        channel: impl Into<String>,
        send: impl Fn(&Context, &Jid, &[u8], &str) -> Result<()> + Send + Sync + 'static,
        now: impl Fn() -> DateTime<Local> + Send + Sync + 'static,
    ) -> Self {
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("cliente HTTP válido"),
            now: Arc::new(now),
            channel: channel.into(),
            send: Arc::new(send),
        }
    }

    /// Sustituye el cliente HTTP (tests).
    pub fn with_http(mut self, http: Client) -> Self {
        self.http = http;
        self
    }

    /// Canvas 800x400 del modo 1.
    pub fn generar_imagen(ahora: DateTime<Local>) -> Vec<u8> {
        let mut img = lienzo(800, 400, Rgba([255, 255, 255, 255]));
        let negro = Rgba([0, 0, 0, 255]);
        texto(&mut img, "Prueba de imagen a canal", 50, 200, 13.0, negro);
        texto(
            &mut img,
            &format!("Enviado: {}", ahora.format("%-d/%-m/%Y, %H:%M:%S")),
            50,
            300,
            13.0,
            negro,
        );
        png(&img)
    }

    /// Descarga una imagen con headers de navegador.
    pub fn descargar(&self, raw_url: &str) -> Result<Vec<u8>> {
        let response = self
            .http
            .get(raw_url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", ACCEPT)
            .header("Accept-Language", "es-ES,es;q=0.9")
            .send()
            .map_err(|err| CoreError::Message(format!("no se pudo descargar la imagen: {err}")))?;
        if !response.status().is_success() {
            return Err(CoreError::Message(format!(
                "no se pudo descargar la imagen: HTTP {}",
                response.status()
            )));
        }
        response
            .bytes()
            .map(|b| b.to_vec())
            .map_err(|err| CoreError::Message(err.to_string()))
    }
}

impl Default for Envfoto {
    fn default() -> Self {
        Self::new()
    }
}

fn enviar_canal(ctx: &Context, jid: &Jid, data: &[u8], caption: &str) -> Result<()> {
    match &ctx.transport {
        Some(transport) => transport.send_image(jid, data, caption, &[]),
        None => Err(CoreError::Message("cliente no disponible".into())),
    }
}

/// Ruta por defecto del modo 3.
pub fn ruta_grafico_por_defecto() -> PathBuf {
    paths::data_path(&["assets", "statistics", "rates_chart.png"])
}

impl Addon for Envfoto {
    fn commands(&self) -> Vec<String> {
        vec!["envfoto".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if self.channel.is_empty() {
            return ctx.reply("❌ Configura NEWS_CHANNEL_ID en el .env para usar este comando.");
        }
        let modo = ctx
            .args
            .first()
            .filter(|a| !a.is_empty())
            .cloned()
            .unwrap_or_else(|| "1".to_string());
        ctx.react("⏳")?;

        let resultado = (|| -> Result<(Vec<u8>, String)> {
            match modo.as_str() {
                "1" => Ok((
                    Self::generar_imagen((self.now)()),
                    "🎨 Imagen generada con Canvas (modo 1)".to_string(),
                )),
                "2" => {
                    let url = ctx.args.get(1).filter(|u| !u.is_empty()).ok_or_else(|| {
                        CoreError::Message("falta la URL. Uso: envfoto 2 <url>".into())
                    })?;
                    let buffer = self.descargar(url)?;
                    let nombre = url.rsplit('/').find(|n| !n.is_empty()).unwrap_or("web");
                    Ok((buffer, format!("🌐 Imagen descargada: {nombre}")))
                }
                "3" => {
                    let ruta = ctx
                        .args
                        .get(1)
                        .filter(|r| !r.is_empty())
                        .map(PathBuf::from)
                        .unwrap_or_else(ruta_grafico_por_defecto);
                    if !ruta.exists() {
                        return Err(CoreError::Message(format!(
                            "archivo no encontrado: {}",
                            ruta.display()
                        )));
                    }
                    let buffer = std::fs::read(&ruta)?;
                    let nombre = Path::new(&ruta)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    Ok((buffer, format!("📁 Imagen local: {nombre}")))
                }
                _ => Err(CoreError::Message(
                    "modo inválido. Usa envfoto [1|2|3] [url|ruta]".into(),
                )),
            }
        })();

        match resultado {
            Ok((buffer, caption)) => match Jid::parse(&self.channel) {
                Err(err) => {
                    let _ = ctx.reply(&format!("❌ Error: {err}"));
                }
                Ok(jid) => match (self.send)(ctx, &jid, &buffer, &caption) {
                    Ok(()) => {
                        ctx.reply(&format!("✅ Imagen enviada al canal (modo {modo})"))?;
                    }
                    Err(err) => {
                        let _ = ctx.reply(&format!("❌ Error: {err}"));
                    }
                },
            },
            Err(err) => {
                let _ = ctx.reply(&format!("❌ Error: {err}"));
            }
        }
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

    const CANAL: &str = "120363000000000000@newsletter";

    fn ahora() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 24, 10, 30, 0).unwrap()
    }

    #[test]
    fn envfoto_commands() {
        assert_eq!(Envfoto::new().commands(), vec!["envfoto".to_string()]);
    }

    #[test]
    fn envfoto_generar_imagen() {
        let data = Envfoto::generar_imagen(ahora());
        let img = image::load_from_memory(&data).unwrap();
        assert_eq!((img.width(), img.height()), (800, 400));
    }

    #[test]
    fn envfoto_sin_canal() {
        let c = Arc::new(Capture::default());
        Envfoto::with("", |_, _, _, _| Ok(()), ahora)
            .handle(&c.ctx("envfoto", &[]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("NEWS_CHANNEL_ID"));
    }

    #[test]
    fn envfoto_modo_invalido() {
        let c = Arc::new(Capture::default());
        Envfoto::with(CANAL, |_, _, _, _| Ok(()), ahora)
            .handle(&c.ctx("envfoto", &["9"]))
            .unwrap();
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("modo inválido"));
        assert_eq!(c.reactions(), vec!["⏳".to_string(), "✅".to_string()]);
    }

    #[test]
    fn envfoto_modo1_envia() {
        let enviado = Arc::new(Mutex::new(false));
        let marcador = enviado.clone();
        let c = Arc::new(Capture::default());
        Envfoto::with(
            CANAL,
            move |_, _, data: &[u8], caption: &str| {
                *marcador.lock().unwrap() = true;
                assert!(!data.is_empty());
                assert!(caption.contains("modo 1"));
                Ok(())
            },
            ahora,
        )
        .handle(&c.ctx("envfoto", &["1"]))
        .unwrap();
        assert!(*enviado.lock().unwrap());
        let texts = c.texts();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Imagen enviada al canal (modo 1)"));
    }

    #[test]
    fn envfoto_modo3_archivo() {
        let dir = tempfile::tempdir().unwrap();
        let ruta = dir.path().join("imagen.png");
        std::fs::write(&ruta, b"datos").unwrap();

        let caption = Arc::new(Mutex::new(String::new()));
        let registro = caption.clone();
        let c = Arc::new(Capture::default());
        Envfoto::with(
            CANAL,
            move |_, _, _, cap: &str| {
                *registro.lock().unwrap() = cap.to_string();
                Ok(())
            },
            ahora,
        )
        .handle(&c.ctx("envfoto", &["3", &ruta.to_string_lossy()]))
        .unwrap();
        assert!(caption.lock().unwrap().contains("imagen.png"));
    }

    #[test]
    fn envfoto_descargar() {
        let (url, handle) = serve_many(1, |_| Response::ok("image/png", b"IMAGEN".to_vec()));
        let envfoto = Envfoto::new().with_http(Client::builder().build().unwrap());
        let data = envfoto.descargar(&url).unwrap();
        assert_eq!(data, b"IMAGEN");
        let request = handle.join().unwrap().remove(0);
        assert!(request.contains("Mozilla"), "UA={request:?}");
    }
}
