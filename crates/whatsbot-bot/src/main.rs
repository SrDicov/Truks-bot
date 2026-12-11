//! Binario del bot en modo consola.
//!
//! Sin un cliente WhatsApp Rust con paridad demostrada, el binario arranca el
//! router completo con un transporte de consola: lee comandos de stdin y
//! escribe las respuestas en stdout. El transporte real es el único límite
//! documentado del port.

use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use tokio::runtime::Handle;
use wa_rs::bot::Bot;
use wa_rs::store::SqliteStore;
use wa_rs_core::types::events::Event;
use wa_rs_tokio_transport::TokioWebSocketTransportFactory;
use wa_rs_ureq_http::UreqHttpClient;
use whatsbot_core::transport::{GroupInfo, Transport};
use whatsbot_core::{CoreError, Jid, Message, ReceivedMessage, Result, Router};
use whatsbot_core::{config, paths, store::Store};
use whatsbot_transport_wa::{WaTransport, from_wa_message};

/// Transporte de consola: imprime lo que el bot enviaría.
struct CliTransport {
    out: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl CliTransport {
    fn new() -> Self {
        Self {
            out: Arc::new(Mutex::new(Box::new(std::io::stdout()))),
        }
    }

    #[cfg(test)]
    fn with_writer(out: Arc<Mutex<Box<dyn Write + Send>>>) -> Self {
        Self { out }
    }

    fn escribir(&self, texto: &str) {
        let mut out = whatsbot_core::lock(&self.out);
        let _ = writeln!(out, "{texto}");
    }
}

impl Transport for CliTransport {
    fn send_message(&self, _chat: &Jid, msg: &Message) -> Result<String> {
        let text = msg.extract_text();
        if !text.is_empty() {
            self.escribir(&text);
        }
        if let Some(image) = &msg.image {
            self.escribir(&format!(
                "[imagen: {}]",
                image.caption.clone().unwrap_or_default()
            ));
        }
        if let Some(audio) = &msg.audio {
            self.escribir(&format!(
                "[audio: {}]",
                audio.mimetype.clone().unwrap_or_default()
            ));
        }
        if let Some(document) = &msg.document {
            println!(
                "[documento: {}]",
                document.filename.clone().unwrap_or_default()
            );
        }
        if let Some(pin) = &msg.pin {
            self.escribir(&format!("[pin: {} {}]", pin.remote_jid, pin.id));
        }
        Ok(String::new())
    }

    fn edit_message(&self, _chat: &Jid, message_id: &str, text: &str) -> Result<()> {
        self.escribir(&format!("[edit {message_id}] {text}"));
        Ok(())
    }

    fn send_image(
        &self,
        _chat: &Jid,
        _data: &[u8],
        caption: &str,
        _mentions: &[Jid],
    ) -> Result<()> {
        self.escribir(&format!("[imagen: {caption}]"));
        Ok(())
    }

    fn send_audio(
        &self,
        _chat: &Jid,
        _data: &[u8],
        mimetype: &str,
        _ptt: bool,
        _seconds: u32,
    ) -> Result<()> {
        self.escribir(&format!("[audio: {mimetype}]"));
        Ok(())
    }

    fn send_sticker(&self, _chat: &Jid, webp: &[u8], animated: bool) -> Result<()> {
        self.escribir(&format!(
            "[sticker {} bytes, animado={animated}]",
            webp.len()
        ));
        Ok(())
    }

    fn send_video(
        &self,
        _chat: &Jid,
        _data: &[u8],
        caption: &str,
        _gif: bool,
        _meta: &whatsbot_core::message::VideoMeta,
        _mentions: &[Jid],
    ) -> Result<()> {
        self.escribir(&format!("[vídeo: {caption}]"));
        Ok(())
    }

    fn send_document(&self, _chat: &Jid, filename: &str, data: &[u8]) -> Result<()> {
        self.escribir(&format!("[documento: {filename} ({} bytes)]", data.len()));
        Ok(())
    }

    fn react(&self, _chat: &Jid, _message_id: &str, _sender: &Jid, emoji: &str) -> Result<()> {
        self.escribir(&format!("[reacción {emoji}]"));
        Ok(())
    }

    fn download_media(&self, _msg: &Message) -> Result<Vec<u8>> {
        Err(CoreError::Message("sin multimedia en modo consola".into()))
    }

    fn ping(&self) -> Result<Duration> {
        Ok(Duration::ZERO)
    }

    fn profile_picture(&self, _jid: &Jid) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    fn group_info(&self, _chat: &Jid) -> Result<GroupInfo> {
        Err(CoreError::Message("sin grupos en modo consola".into()))
    }

    fn joined_groups(&self) -> Result<Vec<GroupInfo>> {
        Ok(Vec::new())
    }

    fn self_jid(&self) -> Option<Jid> {
        Jid::parse("584000000000@s.whatsapp.net").ok()
    }

    fn set_group_announce(&self, _chat: &Jid, _announce: bool) -> Result<()> {
        Err(CoreError::Message("sin grupos en modo consola".into()))
    }

    fn update_group_participants(&self, _chat: &Jid, _participant: &Jid, _add: bool) -> Result<()> {
        Err(CoreError::Message("sin grupos en modo consola".into()))
    }

    fn is_on_whatsapp(&self, _number: &str) -> Result<Option<Jid>> {
        Ok(None)
    }

    fn get_group_invite_link(&self, _chat: &Jid) -> Result<String> {
        Err(CoreError::Message("sin grupos en modo consola".into()))
    }
}

/// Pinta un QR en ASCII con medios bloques (borde de 4 módulos).
fn print_qr_ascii(code: &str) -> bool {
    let Ok(qr) = qrcode::QrCode::new(code) else {
        return false;
    };
    let width = qr.width() as i32;
    let colors = qr.to_colors();
    const QUIET: i32 = 4;
    let total = width + QUIET * 2;
    let oscuro = |x: i32, y: i32| -> bool {
        let (mx, my) = (x - QUIET, y - QUIET);
        if mx < 0 || my < 0 || mx >= width || my >= width {
            return false;
        }
        colors[(my * width + mx) as usize] == qrcode::Color::Dark
    };
    let mut y = 0;
    while y < total {
        let mut line = String::new();
        for x in 0..total {
            let arriba = oscuro(x, y);
            let abajo = if y + 1 < total {
                oscuro(x, y + 1)
            } else {
                false
            };
            line.push(match (arriba, abajo) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        println!("{line}");
        y += 2;
    }
    true
}

/// Deja solo los dígitos del número.
fn sanitize_pair_phone(raw: &str) -> String {
    raw.chars().filter(char::is_ascii_digit).collect()
}

/// Busca `--pair <número>` o `--pair=<número>` en los argumentos.
fn pair_phone_from_args(args: &[String]) -> String {
    for (i, arg) in args.iter().enumerate() {
        if arg == "--pair" || arg == "-pair" {
            if let Some(next) = args.get(i + 1) {
                return sanitize_pair_phone(next);
            }
        }
        if let Some(rest) = arg
            .strip_prefix("--pair=")
            .or_else(|| arg.strip_prefix("-pair="))
        {
            return sanitize_pair_phone(rest);
        }
    }
    String::new()
}

/// Oculta todo menos los últimos 4 dígitos.
fn mask_pair_phone(phone: &str) -> String {
    if phone.chars().count() <= 4 {
        return "****".to_string();
    }
    let total = phone.chars().count();
    format!("{}{}", "*".repeat(total - 4), &phone[total - 4..])
}

/// `(destino, texto)` de `--enviar <jid> <texto...>`.
fn parse_enviar(args: &[String]) -> Option<(String, String)> {
    let pos = args.iter().position(|a| a == "--enviar")?;
    let destino = args.get(pos + 1)?.clone();
    Some((destino, args[pos + 2..].join(" ")))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("truks-bot terminó con error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let root = paths::root();
    let _ = dotenvy::from_path(root.join(".env"));

    let (manager, err) = config::Manager::new(root.join("assets").join("config.json"));
    if let Some(err) = err {
        eprintln!("config.json inválido, se usan los prefijos por defecto: {err}");
    }
    let manager = Arc::new(manager);
    config::set_default(Some(manager.clone()));

    let router = Router::new(Some(Arc::new({
        let manager = manager.clone();
        move || manager.prefixes()
    })));
    // Los errores y pánicos del router no deben ser invisibles.
    router.set_logger(Arc::new(|line: &str| eprintln!("[router] {line}")));

    let store = Arc::new(Store::new(root.join("baileys_store_cache.json")));
    if let Err(err) = store.load() {
        eprintln!("no se pudo leer el caché de contactos: {err}");
    }
    router.set_store(store.clone());
    router.set_transport(Arc::new(CliTransport::new()));

    whatsbot_addons::register_all(&router);
    let _ = router.start_backgrounds(Some(Arc::new(CliTransport::new())), Some(store.clone()));

    if std::env::var("WA_WEB").map(|v| v == "1").unwrap_or(false) {
        return run_wa(router, store);
    }

    println!(
        "truks-bot en modo consola ({} comandos). Escribe ,ayuda o un comando; Ctrl-D para salir.",
        router.commands().len()
    );

    let stdin = std::io::stdin();
    let mut counter = 0u64;
    for line in stdin.lock().lines() {
        let line = line.map_err(CoreError::Io)?;
        counter += 1;
        let msg = ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("120363000000000000", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("584000000000", whatsbot_core::jid::DEFAULT_USER_SERVER),
                push_name: "Consola".into(),
                id: format!("CLI-{counter}"),
                is_from_me: true,
                sender_alt: Jid::empty(),
                is_group: true,
                timestamp_ms: 0,
            },
            message: Message::text(line),
        };
        router.process_message(&msg);
        // shortccut: dispatch es asíncrono por diseño; en consola se espera un
        // instante para que el addon imprima antes de leer la siguiente línea.
        std::thread::sleep(Duration::from_millis(50));
        let _ = std::io::stdout().flush();
    }

    store.close()?;
    Ok(())
}

/// Arranca WhatsApp Web real con `wa-rs` y enruta los mensajes entrantes.
fn run_wa(router: Router, _store: Arc<Store>) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| CoreError::Message(err.to_string()))?;

    runtime.block_on(async move {
        let db_path = std::env::var("WA_DB_PATH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| paths::root().join("wa_session.db"));
        let db = db_path.to_string_lossy().to_string();
        let backend = Arc::new(
            SqliteStore::new(&db)
                .await
                .map_err(|err| CoreError::Message(err.to_string()))?,
        );

        let (tx, rx) = std::sync::mpsc::channel::<ReceivedMessage>();
        let mut builder = Bot::builder()
            .with_backend(backend)
            .with_transport_factory(TokioWebSocketTransportFactory::new())
            .with_http_client(UreqHttpClient::new());

        // Vinculación por código de teléfono: `--pair <número>` o WA_PAIR_PHONE.
        let args: Vec<String> = std::env::args().skip(1).collect();
        let pair_phone = {
            let from_args = pair_phone_from_args(&args);
            if from_args.is_empty() {
                sanitize_pair_phone(&std::env::var("WA_PAIR_PHONE").unwrap_or_default())
            } else {
                from_args
            }
        };
        if !pair_phone.is_empty() {
            println!(
                "Vinculación por código para {}",
                mask_pair_phone(&pair_phone)
            );
            builder = builder.with_pair_code(wa_rs::pair_code::PairCodeOptions {
                phone_number: pair_phone,
                ..Default::default()
            });
        }

        let mut bot = builder
            .on_event(move |event, _client| {
                let tx = tx.clone();
                async move {
                    match event {
                        Event::PairingQrCode { code, .. } => {
                            println!("QR de WhatsApp (escanea en Dispositivos vinculados):");
                            if !print_qr_ascii(&code) {
                                println!("{code}");
                            }
                        }
                        Event::PairingCode { code, .. } => {
                            println!("Código de vinculación de WhatsApp: {code}")
                        }
                        Event::Connected(_) => println!("WhatsApp Web conectado"),
                        Event::LoggedOut(_) => {
                            println!("sesión de WhatsApp cerrada desde el teléfono")
                        }
                        Event::Message(msg, info) => {
                            let recibido = from_wa_message(&msg, &info);
                            if std::env::var("WA_LOG_MESSAGES")
                                .map(|v| v == "1")
                                .unwrap_or(false)
                            {
                                println!(
                                    "recibido en {} de {} (mío={}): {:?}",
                                    recibido.info.chat,
                                    recibido.info.sender,
                                    recibido.info.is_from_me,
                                    recibido.message.extract_text()
                                );
                            }
                            let _ = tx.send(recibido);
                        }
                        _ => {}
                    }
                }
            })
            .build()
            .await
            .map_err(|err| CoreError::Message(err.to_string()))?;

        router.set_transport(Arc::new(WaTransport::new(bot.client(), Handle::current())));

        let consumidor = {
            let router = router.clone();
            std::thread::spawn(move || {
                for msg in rx {
                    router.process_message(&msg);
                }
            })
        };

        let handle = bot
            .run()
            .await
            .map_err(|err| CoreError::Message(err.to_string()))?;
        println!("truks-bot escuchando WhatsApp Web. Ctrl-C para salir.");

        // Diagnóstico: envía un texto y termina (ejercita el envío en vivo).
        if let Some((destino, texto)) = parse_enviar(&args) {
            let jid: wa_rs::Jid = destino
                .parse()
                .map_err(|err| CoreError::Message(format!("JID inválido {destino}: {err}")))?;
            let msg = wa_rs::wa_rs_proto::whatsapp::Message {
                conversation: Some(texto.clone()),
                ..Default::default()
            };
            // El cliente puede tardar en conectarse: reintenta el envío.
            let mut ultimo_error = String::new();
            let mut id = None;
            for intento in 0..20 {
                match bot.client().send_message(jid.clone(), msg.clone()).await {
                    Ok(res) => {
                        id = Some(res);
                        break;
                    }
                    Err(err) => {
                        ultimo_error = err.to_string();
                        if intento < 19 {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    }
                }
            }
            let id = id.ok_or(CoreError::Message(ultimo_error))?;
            println!("enviado a {destino}: {id:?} ({texto:?})");
            tokio::time::sleep(Duration::from_secs(10)).await;
            handle.abort();
            return Ok(());
        }

        let _ = tokio::signal::ctrl_c().await;
        handle.abort();
        drop(bot);
        let _ = consumidor.join();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_phone_from_args_tabla() {
        let casos: Vec<(Vec<&str>, &str)> = vec![
            (vec!["--pair", "584121234567"], "584121234567"),
            (vec!["--pair=+58 412-123-4567"], "584121234567"),
            (vec!["-pair", "584121234567"], "584121234567"),
            (vec!["-pair=584121234567"], "584121234567"),
            (vec!["--pair"], ""),
            (vec!["--otro", "584121234567"], ""),
            (vec![], ""),
        ];
        for (args, want) in casos {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            assert_eq!(pair_phone_from_args(&args), want, "args={args:?}");
        }
    }

    #[test]
    fn sanitize_pair_phone_tabla() {
        for (entrada, want) in [
            ("+58 412-123-4567", "584121234567"),
            ("584121234567", "584121234567"),
            ("abc", ""),
            ("", ""),
        ] {
            assert_eq!(sanitize_pair_phone(entrada), want, "entrada={entrada:?}");
        }
    }

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn transporte_de_consola_imprime() {
        let buf = Buf::default();
        let escritor: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(Box::new(buf.clone())));
        let t = CliTransport::with_writer(escritor);
        let jid = Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER);

        t.send_message(&jid, &whatsbot_core::Message::text("hola"))
            .unwrap();
        t.react(&jid, "ID", &jid, "👍").unwrap();
        t.edit_message(&jid, "ID", "editado").unwrap();
        t.send_image(&jid, b"x", "foto", &[]).unwrap();
        t.send_audio(&jid, b"x", "audio/ogg", true, 2).unwrap();
        t.send_video(&jid, b"x", "video", true, &Default::default(), &[])
            .unwrap();
        t.send_document(&jid, "d.pdf", b"xyz").unwrap();
        t.send_sticker(&jid, b"x", true).unwrap();

        // Resto del trait: en modo consola no hay cliente real.
        assert!(
            t.download_media(&whatsbot_core::Message::default())
                .is_err()
        );
        assert_eq!(t.ping().unwrap(), std::time::Duration::ZERO);
        assert!(t.profile_picture(&jid).unwrap().is_none());
        assert!(t.group_info(&jid).is_err());
        assert!(t.joined_groups().unwrap().is_empty());
        assert_eq!(t.self_jid().map(|j| j.user), Some("584000000000".into()));
        assert!(t.set_group_announce(&jid, true).is_err());
        assert!(t.update_group_participants(&jid, &jid, true).is_err());
        assert!(t.is_on_whatsapp("584").unwrap().is_none());
        assert!(t.get_group_invite_link(&jid).is_err());

        let texto = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        for want in [
            "hola",
            "[reacción 👍]",
            "[edit ID] editado",
            "[imagen: foto]",
            "[audio: audio/ogg]",
            "[vídeo: video]",
            "[documento: d.pdf (3 bytes)]",
            "[sticker 1 bytes, animado=true]",
        ] {
            assert!(texto.contains(want), "falta {want:?} en:\n{texto}");
        }
    }

    #[test]
    fn qr_ascii_genera() {
        let code = "2@8l6wrfWKKbVNceTIeP0MujQzT8/ueJWPnSdp7TyS6pAUXhBXHa8jRYqzz9YX1TY9IxBbfoawNQ7+DImyUQR8j5CJOZJ5xhjwAeQ=,7Z410d8KSuqHPwPKFqfryxUYz6WVnbuekZmTvkY3908=,dqmpHUIY+jcEgCRO5ywha8ZljRCsDwrRUuAiVOs1oRA=,BEnV7p+6Wm7q64WYvthymTUzw3iOmtJqZmh546NV0tM=";
        assert!(print_qr_ascii(code), "qrcode no pudo generar el QR");
    }

    #[test]
    fn parse_enviar_tabla() {
        let v = |args: &[&str]| -> Vec<String> { args.iter().map(|s| s.to_string()).collect() };
        assert_eq!(parse_enviar(&v(&[])), None);
        assert_eq!(parse_enviar(&v(&["--enviar"])), None);
        assert_eq!(
            parse_enviar(&v(&["--enviar", "1@s.whatsapp.net"])),
            Some(("1@s.whatsapp.net".to_string(), String::new()))
        );
        assert_eq!(
            parse_enviar(&v(&["--enviar", "1@s.whatsapp.net", ",ping", "x"])),
            Some(("1@s.whatsapp.net".to_string(), ",ping x".to_string()))
        );
    }

    #[test]
    fn mask_pair_phone_tabla() {
        assert_eq!(mask_pair_phone("584121234567"), "********4567");
        assert_eq!(mask_pair_phone("12"), "****");
    }
}
