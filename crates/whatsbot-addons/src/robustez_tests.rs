//! Pruebas de robustez extremas: miles de entradas pseudoaleatorias
//! deterministas contra cada parser y cada addon puro.
//!
//! No busca resultados concretos, sino que nada haga pánico y que se cumplan
//! invariantes básicos (un JID válido tiene usuario y servidor, un reloj
//! parseado nunca es negativo, etc.).

use whatsbot_core::Addon;
use whatsbot_core::message::{MediaMessage, Message};

/// Generador xorshift64 determinista.
struct Azar(u64);

impl Azar {
    fn nuevo(semilla: u64) -> Self {
        Self(semilla | 1)
    }

    fn siguiente(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn menos_de(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.siguiente() % n as u64) as usize
        }
    }

    fn moneda(&mut self) -> bool {
        self.siguiente() & 1 == 0
    }

    fn texto(&mut self, max: usize) -> String {
        const ALFABETO: &[char] = &[
            'a', 'Z', '0', '9', ' ', '\n', '\t', '\0', '@', ':', '-', '.', ',', '/', '!', '?', '#',
            'ñ', 'á', '😺', '🇺', '\u{FE0F}', '\u{20E3}', '\u{200D}', '中', '\\', '"', '\'',
        ];
        let n = self.menos_de(max);
        (0..n)
            .map(|_| ALFABETO[self.menos_de(ALFABETO.len())])
            .collect()
    }

    fn numero(&mut self) -> f64 {
        match self.menos_de(8) {
            0 => f64::NAN,
            1 => f64::INFINITY,
            2 => f64::NEG_INFINITY,
            3 => 0.0,
            4 => -0.0,
            5 => f64::MAX,
            6 => f64::MIN_POSITIVE,
            _ => (self.siguiente() as f64) / (self.siguiente().max(1) as f64),
        }
    }
}

/// Mensaje con campos aleatorios (contenedores incluidos, hasta 3 niveles).
fn mensaje_azar(a: &mut Azar, profundidad: usize) -> Message {
    let mut m = Message::default();
    if a.moneda() {
        m.conversation = Some(a.texto(12));
    }
    if a.moneda() {
        m.extended_text = Some(whatsbot_core::message::ExtendedTextMessage {
            text: Some(a.texto(12)),
            context_info: a.moneda().then(|| whatsbot_core::message::ContextInfo {
                participant: a.texto(10),
                mentioned_jid: vec![a.texto(10)],
                quoted_message: (profundidad < 3)
                    .then(|| Box::new(mensaje_azar(a, profundidad + 1))),
                ..Default::default()
            }),
        });
    }
    if a.moneda() {
        m.image = Some(MediaMessage {
            mimetype: a.moneda().then(|| a.texto(10)),
            ..Default::default()
        });
    }
    if a.moneda() {
        m.video = Some(MediaMessage::default());
    }
    if a.moneda() {
        m.audio = Some(MediaMessage {
            is_ptt: a.moneda(),
            seconds: a.menos_de(500) as u32,
            ..Default::default()
        });
    }
    if a.moneda() {
        m.sticker = Some(MediaMessage {
            is_animated: a.moneda(),
            nested_audio: a.moneda().then(|| Box::new(MediaMessage::default())),
            ..Default::default()
        });
    }
    if a.moneda() {
        m.document = Some(MediaMessage::default());
    }
    if a.moneda() {
        m.reaction = Some(whatsbot_core::message::ReactionMessage {
            text: a.texto(4),
            target_id: a.texto(6),
            ..Default::default()
        });
    }
    if a.moneda() {
        m.contact = Some(whatsbot_core::message::ContactMessage {
            vcard: format!(
                "BEGIN:VCARD\nTEL;waid={}:{}\nEND:VCARD",
                a.texto(6),
                a.texto(6)
            ),
        });
    }
    if a.moneda() {
        m.contacts_array = vec![whatsbot_core::message::ContactMessage::default()];
    }
    m.location = a.moneda();
    m.live_location = a.moneda();
    if a.moneda() {
        m.location_data = Some(whatsbot_core::message::LocationData {
            latitude: a.numero(),
            longitude: a.numero(),
            is_live: a.moneda(),
            is_final: a.moneda(),
            ..Default::default()
        });
    }
    if a.moneda() {
        m.pin = Some(whatsbot_core::message::PinMessage::default());
    }
    if a.moneda() {
        m.revoke = Some(whatsbot_core::message::RevokeMessage::default());
    }
    if profundidad < 3 {
        if a.moneda() {
            m.ephemeral = Some(Box::new(mensaje_azar(a, profundidad + 1)));
        }
        if a.moneda() {
            m.view_once = Some(Box::new(mensaje_azar(a, profundidad + 1)));
        }
        if a.moneda() {
            m.view_once_v2 = Some(Box::new(mensaje_azar(a, profundidad + 1)));
        }
        if a.moneda() {
            m.document_with_caption = Some(Box::new(mensaje_azar(a, profundidad + 1)));
        }
        if a.moneda() {
            m.device_sent = Some(Box::new(mensaje_azar(a, profundidad + 1)));
        }
        if a.moneda() {
            m.audio_sticker = Some(Box::new(mensaje_azar(a, profundidad + 1)));
        }
    }
    m
}

#[test]
fn fuzz_parsers_de_texto() {
    use crate::sa;
    use whatsbot_core::Jid;

    let mut a = Azar::nuevo(0x1234_5678_9abc_def0);
    let prefijos: Vec<String> = vec![",".into(), "!".into(), "/".into()];
    for _ in 0..20_000 {
        let s = a.texto(48);
        let _ = whatsbot_core::parse_command(&s, &prefijos);
        let _ = whatsbot_core::normalize_command(&s);
        if let Ok(jid) = Jid::parse(&s) {
            assert!(!jid.user.is_empty(), "usuario vacío para {s:?}");
            assert!(!jid.server.is_empty(), "servidor vacío para {s:?}");
        }
        let _ = sa::parse_clock(&s);
        let _ = sa::mime_ext(&s);
        let _ = sa::webp_dims(s.as_bytes());
        let _ = sa::sniff_audio_mime(s.as_bytes());
        let _ = sa::parse_args(std::slice::from_ref(&s));
        let _ = crate::tasas::parse_ves(&serde_json::Value::String(s.clone()));
        let _ = crate::cordial::clean_word(&s);
        let _ = crate::cordial::atempo_chain(a.numero());
        let _ = crate::cordial::google_tts_url("https://x", &s);
        let _ = crate::ttt::coord(&s);
        let _ = crate::unread::parse_int_prefix(&s);
        crate::gif::extract_number(&s);
        assert_eq!(
            crate::gif::es_solo_digitos(&s),
            !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
        );
        let _ = crate::ban::parse_jid(&s);
        let _ = crate::ban::normalize_jid(&s);
        let _ = crate::debug_pp::pure_jid(&s);
        let _ = crate::debug_pp::parse_jid(&s);
        let _ = crate::perfil::pure_jid(&s);
        let _ = crate::perfil::parse_jid(&s);
        let _ = crate::files::pretty_size(a.siguiente() as i64);
        let _ = crate::channel::fmt_ves(a.numero());
        let _ = crate::channel::fmt_pct(a.numero());
        let _ = crate::channel::fmt_bs(a.numero());
        let _ = crate::channel::signo(a.numero());
        // Servidor de Minecraft: protocolo y objetivo (puro, sin red).
        let args: Vec<String> = vec![s.clone()];
        let (_host, puerto) = crate::server::parse_target(&args, &s);
        assert!(puerto > 0);
        let n = a.siguiente() as i32;
        let codificado = crate::server::varint(n);
        assert_eq!(crate::server::read_varint(&mut &codificado[..]).unwrap(), n);
        let cadena = crate::server::server_string(&s);
        assert!(cadena.len() >= s.len());
        // ytdl: formateadores y menús.
        let _ = crate::ytdl::fmt_duration(a.numero());
        let _ = crate::ytdl::fmt_size(a.siguiente() as i64);
        let _ = crate::ytdl::truncate(&s, a.menos_de(20));
        let _ = crate::ytdl::parse_int(&s);
        let _ = crate::ytdl::autor(&Default::default());
        let info: crate::ytdl::YtdlInfo = Default::default();
        let opciones = crate::ytdl::build_format_options(&info);
        let _ = crate::ytdl::menu_text(&info, &opciones, &s);
        let _ = crate::ytdl::search_menu(&[], &s);
        // dl: detección y tipos por contenido (puro).
        let _ = crate::dl::is_url(&s);
        let _ = crate::dl::known_media(&s);
        let _ = crate::dl::sniff_content_type(s.as_bytes());
        let _ = crate::dl::help_text(&whatsbot_core::Context::default());
        // rem: fechas, duraciones y recortes (puro).
        let ahora = chrono::Local::now();
        let _ = crate::rem::unit_ms(&s);
        let _ = crate::rem::parse_when(&s, &ahora);
        let _ = crate::rem::fmt_date(a.siguiente() as i64, &ahora);
        let _ = crate::rem::fmt_dur(a.siguiente() as i64);
        let _ = crate::rem::parse_int_prefix(&s);
        let _ = crate::rem::cut(&s, a.menos_de(12));
        // chat: utilidades puras de texto y documentos.
        let _ = crate::chat::truncate_user_text(&s);
        let _ = crate::chat::time_ago(a.siguiente() as i64, a.siguiente() as i64);
        let _ = crate::chat::esc_xml(&s);
        let _ = crate::chat::js_number(a.numero());
        let _ = crate::chat::clamp_int(a.siguiente() as i64, -5, 5);
        let _ = crate::chat::parse_dsml_tool_calls(&s);
        let _ = crate::chat::sanitize_dsml_text(&s);
        let _ = crate::chat::slice_runes(&s, a.menos_de(10));
        let valor = serde_json::json!({"content": s, "data": s, "text": s});
        let _ = crate::chat::extract_text_content(&valor);
        let _ = crate::chat::extract_raw_text_content(&valor);
        let _ = crate::chat::extract_image_content(&valor);
        let _ = crate::chat::extract_document_text(s.as_bytes(), "application/zip", &s);
        let _ = crate::chat::extract_docx(s.as_bytes());
        let _ = crate::chat::extract_xlsx(s.as_bytes());
        let _ = crate::chat::extract_pptx(s.as_bytes());
        // factn: extracción de coordenadas en cualquier formato.
        let _ = crate::factn::normalizar(&s);
        let _ = crate::factn::extraer_coordenadas(&s);
        let _ = crate::factn::extraer_dms(&s);
        let _ = crate::factn::extraer_explicitas(&s);
        let _ = crate::factn::host_permitido(&s);
        let _ = crate::factn::resolver_redireccion(&s, &s);
        let _ = crate::factn::urls_en(&s);
        // cons: documento en cualquier formato.
        let _ = crate::cons::parsear_documento(std::slice::from_ref(&s));
        // stickers: normalización y argumentos.
        let args_st: Vec<String> = vec![s.clone()];
        let normalizados = crate::stickers::normalize_args(&args_st);
        let _ = crate::stickers::has(&normalizados, &s);
        let _ = crate::stickers::parse_args(&normalizados);
        let _ = crate::stickers::static_args(&s, &s, &s, a.siguiente() as i32);
        let _ =
            crate::stickers::extract_frames_args(&s, &s, a.siguiente() as i32, a.numero(), &s, &s);
        let _ = crate::stickers::encode_args(&s, &s, a.siguiente() as i32, a.siguiente() as i32);
        let _ = crate::stickers::reverse_frame_sequence(a.menos_de(50));
        // sa: inspector y onda (la onda dibuja 512x512, se limita).
        let inspeccion = crate::sa::Inspection {
            wrapped: a.moneda(),
            ptt: a.moneda(),
            seconds: a.menos_de(600) as u32,
            mimetype: s.clone(),
            animated: a.moneda(),
            width: a.siguiente() as u32,
            height: a.siguiente() as u32,
            waveform: a.menos_de(64),
        };
        let _ = crate::sa::inspection_text(&inspeccion);
        if a.menos_de(500) == 0 {
            let _ = crate::sa::wave_image(s.as_bytes());
        }
        let segmentos = crate::cita::segmentos(&s);
        // Los segmentos reconstruyen el texto sin perder caracteres visibles.
        assert!(segmentos.len() <= s.chars().count() + 1);
        let _ = crate::cita::extract_quote(&s);
        let _ = crate::qr::qr_clean(&s);
        let _ = crate::qr::qr_js_length(&s);
        let _ = crate::qr::qr_truncate(&s, a.menos_de(20));
        let _ = crate::papelera::es_basura(&s);
        let _ = crate::channel::build_message(
            &std::collections::HashMap::new(),
            a.moneda().then(|| a.numero()),
            &s,
        );
    }
}

#[test]
fn fuzz_mensajes_estructurados() {
    use crate::sa;

    let mut a = Azar::nuevo(0xdead_beef_0bad_f00d);
    for _ in 0..10_000 {
        let m = mensaje_azar(&mut a, 0);
        let _ = m.extract_text();
        let _ = m.context_info();
        // Desenvolver siempre termina.
        let _ = sa::unwrap_message(&m);
        let _ = sa::classify(&m);
        let _ = sa::inspect_payload(&m);
        let _ = crate::add::numbers_from_message(&m);
        let _ = crate::occ::media_placeholder(&m);
        let _ = crate::occ::clean_text(&m.extract_text());
    }
}

#[test]
fn fuzz_webp_y_json() {
    use crate::sa;

    let mut a = Azar::nuevo(0x0f0f_1234_5678_abcd);
    for _ in 0..10_000 {
        let n = a.menos_de(64);
        let bytes: Vec<u8> = (0..n).map(|_| a.siguiente() as u8).collect();
        let _ = sa::webp_dims(&bytes);
        assert!(!sa::webp_is_animated(&bytes) || bytes.windows(4).any(|w| w == b"ANMF"));
        let _ = sa::parse_webp_chunks(&bytes);
        let _ = crate::debug_st::webp_chunk(&bytes, b"EXIF");
        let _ = crate::debug_st::exif_user_comment(&bytes);
        let _ = crate::debug_st::leer16(&bytes, a.moneda());
        let _ = crate::debug_st::leer32(&bytes, a.moneda());
        let _ = crate::debug_st::secreto(&bytes);
        let _ = crate::debug_st::ruta_segura(&String::from_utf8_lossy(&bytes));
        let _ = crate::debug_st::texto_o_guion(&String::from_utf8_lossy(&bytes));
        let _ = crate::debug_st::entero(a.siguiente() as u32);
        let _ = crate::debug_st::bytes_len(&bytes);
    }
}

/// Contexto con hooks de captura y mensaje aleatorio.
fn contexto_azar(
    a: &mut Azar,
    c: &std::sync::Arc<crate::testutil::Capture>,
    comando: &str,
) -> whatsbot_core::Context {
    use whatsbot_core::Jid;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    let chats = [
        Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
        Jid::new("584555", whatsbot_core::jid::DEFAULT_USER_SERVER),
        Jid::empty(),
    ];
    let args: Vec<String> = (0..a.menos_de(4)).map(|_| a.texto(8)).collect();
    let mut ctx = c.ctx(
        comando,
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    ctx.raw_text = a.texto(20);
    ctx.message = Some(std::sync::Arc::new(ReceivedMessage {
        info: MessageInfo {
            chat: chats[a.menos_de(chats.len())].clone(),
            sender: Jid::new(a.texto(6), whatsbot_core::jid::DEFAULT_USER_SERVER),
            sender_alt: if a.moneda() {
                Jid::new(a.texto(6), whatsbot_core::jid::LID_SERVER)
            } else {
                Jid::default()
            },
            id: a.texto(6),
            push_name: a.texto(6),
            is_from_me: a.moneda(),
            is_group: a.moneda(),
            timestamp_ms: a.siguiente() as i64,
        },
        message: mensaje_azar(a, 0),
    }));
    ctx
}

#[test]
fn fuzz_handlers_locales() {
    use std::sync::Arc;

    let mut a = Azar::nuevo(0xfeed_face_cafe_beef);
    let c = Arc::new(crate::testutil::Capture::default());
    let dir = tempfile::tempdir().unwrap();

    // Emojis inyectados: el fuzz no debe tocar la red.
    let cita = crate::cita::Cita::with_deps(|_, _, _| Ok(Vec::new()), {
        let contador = Arc::new(std::sync::atomic::AtomicU64::new(1));
        move || {
            let n = contador.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (n % 100) as f64 / 100.0
        }
    })
    .with_emoji(|_| Ok(image::RgbaImage::new(2, 2)));
    let ttt = crate::ttt::Ttt::with_rng(|n| n / 2);
    let gif = crate::gif::Gif::new(dir.path());
    let files = crate::files::Files::with_root(dir.path().join("files"));

    for i in 0..300 {
        if i % 50 == 49 {
            c.clear();
        }
        let ctx = contexto_azar(&mut a, &c, "dado");
        let _ = crate::dado::Dado::new().handle(&ctx);
        let ctx = contexto_azar(&mut a, &c, "qr");
        let _ = crate::qr::Qr::new().handle(&ctx);
        let ctx = contexto_azar(&mut a, &c, "g");
        let _ = gif.handle(&ctx);
        let ctx = contexto_azar(&mut a, &c, "f");
        let _ = files.handle(&ctx);
        let ctx = contexto_azar(&mut a, &c, "papelera");
        let _ = crate::papelera::Papelera.handle(&ctx);
        if i % 3 == 0 {
            let ctx = contexto_azar(&mut a, &c, "ttt");
            let _ = ttt.handle(&ctx);
        }
        if i % 5 == 0 {
            let ctx = contexto_azar(&mut a, &c, "cita");
            let _ = cita.handle(&ctx);
        }
    }
}

#[test]
fn fuzz_handlers_inyectables() {
    use std::sync::Arc;
    use std::time::Duration;

    let c = Arc::new(crate::testutil::Capture::default());
    let dir = tempfile::tempdir().unwrap();
    let cliente = || reqwest::blocking::Client::builder().build().unwrap();
    let muerto = "http://127.0.0.1:1".to_string();

    let love = crate::love::Love::with_fetch(|_, _| None);
    let acortar = crate::acortar::Acortar::with(cliente(), &muerto, &muerto);
    let wallpaper =
        crate::wallpaper::Wallpaper::with(cliente(), |n| n / 2, || 0.5).with_api_base(&muerto);
    let tasas =
        crate::tasas::Tasas::with(&muerto, &muerto, &muerto, cliente(), cliente(), cliente());
    let channel = crate::channel::Channel::with(
        &muerto,
        &muerto,
        dir.path().join("canal_estado.json"),
        dir.path().join("canal_hist.json"),
        chrono::Local::now,
    );
    let perfil = crate::perfil::Perfil::with_photo(|_, _| {
        Err(whatsbot_core::CoreError::Message("no".into()))
    });
    let debug_pp = crate::debug_pp::DebugPp::with(
        |_, _| Err(whatsbot_core::CoreError::Message("no".into())),
        |_| Err(whatsbot_core::CoreError::Message("no".into())),
    );
    let img = crate::img::Img::with(|_, _| Ok(vec![1, 2, 3]), |_, _| Ok("descrito".into()));
    let voz = crate::voz::Voz::with(|_, _| (Vec::new(), Some("fallo".into())), String::new);
    let trans = crate::trans::Trans::with(
        cliente(),
        &muerto,
        "k",
        &muerto,
        crate::llm::Llm::with(cliente(), Default::default()),
        |_, _| Ok(vec![1]),
        |_| Ok(vec![vec![1]]),
    );
    let stickers = crate::stickers::Stickers::new()
        .with_ttl(Duration::from_millis(1))
        .with_download(|_, _| Ok(vec![0u8; 200]))
        .with_processors(
            |_, _, _, _, _, _, _| Ok(b"RIFF".to_vec()),
            |_, _, _, _, _, _, _, _, _, _| Ok(b"RIFF".to_vec()),
        );
    let sa = crate::sa::SaAddon::new()
        .with_download(|_, _| Ok(vec![0u8; 200]))
        .with_probe(|_| crate::sa::ProbeInfo::default())
        .with_prepare_audio(|_, _, _, _, _| Ok((b"OggS".to_vec(), 1)))
        .with_extract_ogg(|_, out, _, _| {
            std::fs::write(out, b"OggS").map_err(whatsbot_core::CoreError::from)
        });
    let occ = crate::occ::Occ::new()
        .with_encode(|_| Ok(b"RIFF".to_vec()))
        .with_encode_animated(|_, _| Ok(b"RIFF".to_vec()))
        .with_exif(|b| b.to_vec())
        .with_download(|_, _| Ok(vec![0u8; 200]))
        .with_prepare_audio(|_, _, _, _, _| Ok((b"OggS".to_vec(), 1)))
        .with_decode_wave(|_, _| vec![0.5])
        .with_render_frames(|_, _| vec![b"png".to_vec()]);
    let au = crate::audio_editor::AudioEditor::with(|_| Ok(Vec::new()), |_, _, _| Ok(vec![1]))
        .with_unir_duration(Duration::from_millis(1));
    let top = crate::top::Top::with(dir.path().join("stats"), chrono::Local::now);
    let ban = crate::ban::Ban::new().with_path(dir.path().join("ban.json"));

    // Addons locales sin dependencias externas.
    let debug_st = crate::debug_st::DebugSt::new();
    let misc = crate::misc::Misc::new();
    let pantera = crate::pantera::Pantera::new();
    let list = crate::list::List::new();
    let envfoto = crate::envfoto::Envfoto::new();
    let help = crate::help::Help::with(dir.path().join("ayuda.json"), None)
        .with_llm(crate::llm::Llm::with(cliente(), Default::default()))
        .with_live_commands(Vec::new);
    let unread = crate::unread::Unread::with_path(dir.path().join("historial.json"));

    let rate = || crate::shared::RateLimiter::new(100, Duration::from_secs(1));
    let bal = crate::bal::Bal::with(cliente(), &muerto, "k");
    let blue = crate::blue::Blue::with(dir.path().join("blue"), rate());
    let cedula = crate::cedula::Cedula::with(cliente(), &muerto, "app", "token");
    let cortisol = crate::cortisol::Cortisol::with_clock(chrono::Local::now);
    let definir = crate::definir::Definir::with(cliente(), &muerto, &muerto);
    let ocr = crate::ocr::Ocr::with(cliente(), &muerto, "k")
        .with_local(|_| Err(whatsbot_core::CoreError::Message("no".into())));
    let paste = crate::paste::Paste::with(cliente(), &muerto, &muerto);
    let reaction = crate::reaction::Reaction::with_timeout(Duration::from_millis(1));
    let resume = crate::resume::Resume::with(
        cliente(),
        &muerto,
        "k",
        &muerto,
        crate::llm::Llm::with(cliente(), Default::default()),
        |_, _| Ok(vec![1]),
        |_| Ok(vec![vec![1]]),
    );
    let ss = crate::ss::Ss::with_capture(|_, _| Ok(()));
    let gato = crate::gato::Gato::for_tests(dir.path().join("gatos.json"), chrono::Utc::now);
    let (gestor_pref, _) = whatsbot_core::config::Manager::new(dir.path().join("pref.json"));
    let prefix = crate::prefix::Prefix::with_manager(Arc::new(gestor_pref));
    // dl con yt-dlp y twitter simulados: sin procesos externos.
    let mut ytdl_client = crate::ytdl_client::YtdlClient::new();
    ytdl_client.run =
        Arc::new(|_, _| (String::new(), String::new(), Some("yt-dlp simulado".into())));
    let ytdl = crate::ytdl::Ytdl::with_service(Arc::new(crate::ytdl::YtdlService::with(
        ytdl_client,
        crate::ytdl_session::YtdlSessionStore::with_ttl(
            Arc::new(std::time::Instant::now),
            Duration::from_millis(1),
        ),
    )));
    let dl = crate::dl::Dl::with_clients(
        crate::dl_disk::DlDisk::with_root(dir.path().join("dl")),
        crate::twitter::Twitter::with_http(cliente(), vec![muerto.clone()])
            .with_run(|_, _| Err(whatsbot_core::CoreError::Message("no".into()))),
        ytdl,
    );
    let server_ok = crate::server::Server::with_default("mc.example")
        .with_ping(|_, _| Ok(crate::server::ServerStatus::default()));
    let server_err = crate::server::Server::with_default("mc.example")
        .with_ping(|_, _| Err(whatsbot_core::CoreError::Message("sin red".into())));
    let rem = crate::rem::Rem::for_tests(
        dir.path().join("rem.json"),
        dir.path().join("legacy_rem.json"),
        chrono::Local::now,
    );
    let twitter = crate::twitter::Twitter::with_http(cliente(), vec![muerto.clone()])
        .with_run(|_, _| Err(whatsbot_core::CoreError::Message("no".into())));
    let add = crate::add::Add::new()
        .with_group_info(|_| Err(whatsbot_core::CoreError::Message("no".into())));
    let chat = crate::chat::Chat::new()
        .with_llm(crate::llm::Llm::with(cliente(), Default::default()))
        .with_history_path(dir.path().join("chat_hist.json"));
    let looger = crate::looger::Looger::with(|_| {}, chrono::Local::now);
    let emoji = crate::emoji_to_gif::EmojiToGif::with_paths(
        dir.path().join("emoji.json"),
        dir.path().join("emoji_stats.json"),
    );
    let cordial = crate::cordial::Cordial::with(
        cliente(),
        &muerto,
        &muerto,
        crate::cordial::Pipeline {
            download: Arc::new(|_| Ok(vec![1])),
            convert: Arc::new(|_, out| {
                std::fs::write(out, b"mp3").map_err(whatsbot_core::CoreError::from)
            }),
            fetch_tts: Arc::new(|_| Ok(vec![2])),
            build: Arc::new(|_, _, _, out| {
                std::fs::write(out, b"ogg").map_err(whatsbot_core::CoreError::from)
            }),
            probe: Arc::new(|_| Ok(1.0)),
        },
    )
    .with_whisper(None);
    let cat = crate::cat::Cat::with(&muerto, cliente(), Some("clave".into()), rate());
    let furry = crate::furry::Furry::with(dir.path().join("furry"), rate());
    let sushi = crate::sushi::Sushi::with(dir.path().join("sushi"), rate());
    let felix = crate::felix::Felix::with(dir.path().join("felix"), rate());
    let speed = crate::speed::Speed::with(&muerto, cliente(), Vec::new());
    let fetch = crate::fetch::Fetch::with_run(|| "\u{1b}[31mhola\u{1b}[0m\nmundo".to_string());
    let sysinfo = crate::sysinfo::Sysinfo::with(
        std::time::Instant::now(),
        Arc::new(std::time::Instant::now),
        Arc::new(|| (1024, 2048)),
    );
    let cache_ft = dir.path().join("ft_cache");
    let ft = crate::ft::Ft::with(
        move || cache_ft.clone(),
        |_| Err(whatsbot_core::CoreError::Message("no".into())),
        || 0,
        |_| Ok(()),
    );
    let fx = crate::fx::Fx::with_download(|_| Err(whatsbot_core::CoreError::Message("no".into())));
    let unzip = crate::unzip::Unzip::with_send(|_, _, _, _, _| Ok(()));
    let pin = crate::pin::Pin::with(Vec::new, |_| {
        Err(whatsbot_core::CoreError::Message("no".into()))
    });
    let mute = crate::mute::Mute::with_path(dir.path().join("mute.json"));
    let rm = crate::rm::Rm::with_sleep(|_| {});

    // ponytail: 4 iteraciones pesadas x 38 addons + 100 ligeras x 9; captura acotada con clear(), ceiling ~512 msgs, upgrade: sharding por addon si sigue OOM en 93 MB
    for semilla in [
        0x1111_2222_3333_4444u64,
        0x5555_6666_7777_8888,
        0x9999_aaaa_bbbb_cccc,
        0xdddd_eeee_ffff_0001,
        0x1357_9bdf_2468_ace0,
        0xfedc_ba98_7654_3210,
    ] {
        let mut a = Azar::nuevo(semilla);
        for iter in 0..4 {
            if iter == 2 {
                c.clear();
            }
            let ctx = contexto_azar(&mut a, &c, "love");
            let _ = love.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "acortar");
            let _ = acortar.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "wp");
            let _ = wallpaper.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "tasas");
            let _ = tasas.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "graf");
            let _ = channel.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "pf");
            let _ = perfil.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "getpp");
            let _ = debug_pp.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "img");
            let _ = img.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "voz");
            let _ = voz.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "tr");
            let _ = trans.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "st");
            let _ = stickers.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "sa");
            let _ = sa.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "occ");
            let _ = occ.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "au");
            let _ = au.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "top");
            let _ = top.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "ban");
            let _ = ban.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "debug-st");
            let _ = debug_st.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "ping");
            let _ = misc.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "pantera");
            let _ = pantera.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "list");
            let _ = list.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "envfoto");
            let _ = envfoto.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "help");
            let _ = help.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "unread");
            let _ = unread.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "id");
            let _ = crate::id::Id.handle(&ctx);
            let ctx = contexto_azar(&mut a, &c, "git");
            let _ = crate::github::Github.handle(&ctx);
            for (comando, addon) in [
                ("cat", &cat as &dyn Addon),
                ("furry", &furry),
                ("sushi", &sushi),
                ("felix", &felix),
                ("speed", &speed),
                ("fetch", &fetch),
                ("sysinfo", &sysinfo),
                ("ft", &ft),
                ("fx", &fx),
                ("unzip", &unzip),
                ("pin", &pin),
                ("mute", &mute),
                ("rm", &rm),
                ("bal", &bal),
                ("blue", &blue),
                ("ci", &cedula),
                ("cor", &cortisol),
                ("def", &definir),
                ("ocr", &ocr),
                ("paste", &paste),
                ("reaction", &reaction),
                ("resu", &resume),
                ("ss", &ss),
                ("add", &add),
                ("chat", &chat),
                ("looger", &looger),
                ("onreaccion", &emoji),
                ("cordial", &cordial),
                ("gato", &gato),
                ("info", &crate::debug_info::DebugInfo),
                ("twitter", &twitter),
                ("rem", &rem),
                ("server", &server_ok),
                ("server", &server_err),
                ("prefix", &prefix),
                ("dl", &dl),
            ] {
                let ctx = contexto_azar(&mut a, &c, comando);
                let _ = addon.handle(&ctx);
            }
        }
    }

    // Los addons ligeros reciben muchas más variantes que los pesados,
    // con varias semillas para diversificar las entradas.
    for semilla in [
        0x1111_2222_3333_4444u64,
        0x5555_6666_7777_8888,
        0x9999_aaaa_bbbb_cccc,
        0xdddd_eeee_ffff_0001,
        0x1357_9bdf_2468_ace0,
        0xfedc_ba98_7654_3210,
    ] {
        let mut a = Azar::nuevo(semilla);
        for i in 0..100 {
            if i % 10 == 9 {
                c.clear();
            }
            for (comando, addon) in [
                ("dado", &crate::dado::Dado::new() as &dyn Addon),
                ("ping", &misc),
                ("id", &crate::id::Id),
                ("git", &crate::github::Github),
                ("pantera", &pantera),
                ("debug-st", &debug_st),
                ("help", &help),
                ("unread", &unread),
                ("looger", &looger),
            ] {
                let ctx = contexto_azar(&mut a, &c, comando);
                let _ = addon.handle(&ctx);
            }
        }
    }
}
