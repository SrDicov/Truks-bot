//! Base de datos del tamagotchi `.gato`: jugadores, decaimiento, racha y
//! economía. Réplica de `addons/gato_db.go`.
//!
//! La interfaz interactiva (`gato.go`) se porta por fases; este módulo
//! contiene ya el estado persistente y sus reglas, con los tests Go
//! equivalentes.

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};

/// Decaimiento de hambre por hora.
pub const DECAY_HAMBRE: f64 = 4.0;
/// Decaimiento de felicidad por hora.
pub const DECAY_FELICIDAD: f64 = 3.0;
/// Decaimiento de energía por hora.
pub const DECAY_ENERGIA: f64 = 2.0;
/// Multiplicador por día de racha.
pub const MULT_POR_DIA_RACHA: f64 = 0.05;
/// Tope del multiplicador de racha.
pub const MULT_RACHA_MAX: f64 = 2.0;

/// Estado vital.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    /// Hambre 0-100.
    #[serde(default)]
    pub hambre: f64,
    /// Energía 0-100.
    #[serde(default)]
    pub energia: f64,
    /// Felicidad 0-100.
    #[serde(default)]
    pub felicidad: f64,
}

/// Monedero y nivel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Economia {
    /// Peces.
    #[serde(default)]
    pub peces: i64,
    /// Experiencia.
    #[serde(default)]
    pub xp: i64,
    /// Nivel.
    #[serde(default)]
    pub nivel: i64,
}

/// Racha diaria.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Racha {
    /// Días seguidos.
    #[serde(default)]
    pub dias: i64,
    /// Último día (YYYY-MM-DD).
    #[serde(rename = "ultimoDia", default, skip_serializing_if = "Option::is_none")]
    pub ultimo_dia: Option<String>,
}

/// Acciones diarias.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diario {
    /// Fecha (YYYY-MM-DD).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fecha: Option<String>,
    /// Comió.
    #[serde(default, skip_serializing_if = "is_false")]
    pub comida: bool,
    /// Recibió caricias.
    #[serde(default, skip_serializing_if = "is_false")]
    pub caricia: bool,
    /// Se bañó.
    #[serde(rename = "baño", default, skip_serializing_if = "is_false")]
    pub banio: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Siesta.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Siesta {
    /// Inicio (epoch ms).
    #[serde(default)]
    pub inicio: i64,
    /// Despertar (epoch ms).
    #[serde(default)]
    pub despierta: i64,
}

/// Gato de un usuario.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GatoCat {
    /// ID de usuario.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Nombre.
    #[serde(default)]
    pub name: String,
    /// Escena.
    #[serde(default)]
    pub scene: String,
    /// Creación (epoch ms).
    #[serde(rename = "createdAt", default)]
    pub created_at: i64,
    /// Última actualización (epoch ms).
    #[serde(rename = "lastUpdate", default)]
    pub last_update: i64,
    /// Estado.
    #[serde(default)]
    pub stats: Option<Stats>,
    /// Economía.
    #[serde(default)]
    pub economia: Option<Economia>,
    /// Racha.
    #[serde(default)]
    pub racha: Option<Racha>,
    /// Diario.
    #[serde(default)]
    pub diario: Option<Diario>,
    /// Siesta.
    #[serde(default)]
    pub siesta: Option<Siesta>,
    /// Última caricia (epoch ms).
    #[serde(rename = "ultimaCaricia", default)]
    pub ultima_caricia: i64,
    /// Último baño (epoch ms).
    #[serde(rename = "ultimaBanio", default)]
    pub ultima_banio: i64,
}

/// Recompensa de una interacción.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ganado {
    /// XP ganada.
    pub xp: i64,
    /// Peces ganados.
    pub peces: i64,
    /// Subió de nivel.
    pub subio: bool,
}

fn clamp(v: f64) -> f64 {
    v.clamp(0.0, 100.0)
}

fn now_ms(now: DateTime<Utc>) -> i64 {
    now.timestamp_millis()
}

/// Fecha de hoy en UTC (YYYY-MM-DD).
pub fn hoy_iso(now: DateTime<Utc>) -> String {
    now.format("%Y-%m-%d").to_string()
}

/// Fecha de ayer en UTC (YYYY-MM-DD).
pub fn ayer_iso(now: DateTime<Utc>) -> String {
    (now - ChronoDuration::hours(24))
        .format("%Y-%m-%d")
        .to_string()
}

/// Crea un gato nuevo con valores por defecto.
pub fn crear(id: &str, now: DateTime<Utc>) -> GatoCat {
    let ms = now_ms(now);
    GatoCat {
        id: id.to_string(),
        name: "Michi".into(),
        scene: "Sala Principal".into(),
        created_at: ms,
        last_update: ms,
        stats: Some(Stats {
            hambre: 50.0,
            energia: 100.0,
            felicidad: 50.0,
        }),
        economia: Some(Economia {
            peces: 0,
            xp: 0,
            nivel: 1,
        }),
        racha: Some(Racha::default()),
        diario: Some(Diario::default()),
        ..Default::default()
    }
}

/// Completa y acota los campos de un gato.
pub fn normalizar(cat: &mut GatoCat, now: DateTime<Utc>) {
    let ms = now_ms(now);
    if cat.name.is_empty() {
        cat.name = "Michi".into();
    }
    if cat.scene.is_empty() {
        cat.scene = "Sala Principal".into();
    }
    if cat.created_at == 0 {
        cat.created_at = ms;
    }
    if cat.last_update == 0 {
        cat.last_update = ms;
    }
    let stats = cat.stats.get_or_insert(Stats {
        hambre: 50.0,
        energia: 100.0,
        felicidad: 50.0,
    });
    stats.hambre = clamp(stats.hambre);
    stats.energia = clamp(stats.energia);
    stats.felicidad = clamp(stats.felicidad);
    if cat.economia.is_none() {
        cat.economia = Some(Economia {
            nivel: 1,
            ..Default::default()
        });
    }
    if cat.racha.is_none() {
        cat.racha = Some(Racha::default());
    }
    if cat.diario.is_none() {
        cat.diario = Some(Diario::default());
    }
}

/// Aplica el decaimiento por horas transcurridas.
pub fn aplicar_decay(cat: &mut GatoCat, now: DateTime<Utc>) {
    let ahora = now_ms(now);
    let mut horas = (ahora - cat.last_update) as f64 / 3_600_000.0;
    if horas < 0.0 {
        horas = 0.0;
    }
    if horas <= 0.0 {
        return;
    }
    let Some(stats) = cat.stats.as_mut() else {
        return;
    };
    let durmiendo = cat
        .siesta
        .as_ref()
        .map(|s| s.despierta > ahora)
        .unwrap_or(false);
    if durmiendo {
        stats.hambre = clamp(stats.hambre - DECAY_HAMBRE * horas * 0.5);
    } else {
        stats.hambre = clamp(stats.hambre - DECAY_HAMBRE * horas);
        stats.felicidad = clamp(stats.felicidad - DECAY_FELICIDAD * horas);
        stats.energia = clamp(stats.energia - DECAY_ENERGIA * horas);
    }
    cat.last_update = ahora;
}

/// Registra la racha del día y devuelve el multiplicador.
pub fn registrar_racha(cat: &mut GatoCat, now: DateTime<Utc>) -> f64 {
    let hoy = hoy_iso(now);
    let ayer = ayer_iso(now);
    let racha = cat.racha.get_or_insert_with(Racha::default);
    match racha.ultimo_dia.as_deref() {
        Some(dia) if dia == hoy => {}
        Some(dia) if dia == ayer => racha.dias += 1,
        Some(_) => racha.dias = 1,
        None => racha.dias = 1,
    }
    racha.ultimo_dia = Some(hoy);
    multiplicador(cat)
}

/// Multiplicador por racha, con tope.
pub fn multiplicador(cat: &GatoCat) -> f64 {
    let dias = cat.racha.as_ref().map(|r| r.dias).unwrap_or(0);
    let m = 1.0 + MULT_POR_DIA_RACHA * dias as f64;
    m.min(MULT_RACHA_MAX)
}

/// Marca una acción diaria; `true` la primera vez del día.
pub fn marcar_diario(cat: &mut GatoCat, tipo: &str, now: DateTime<Utc>) -> bool {
    let hoy = hoy_iso(now);
    let diario = cat.diario.get_or_insert_with(Diario::default);
    if diario.fecha.as_deref() != Some(hoy.as_str()) {
        *diario = Diario {
            fecha: Some(hoy),
            ..Default::default()
        };
    }
    match tipo {
        "comida" => {
            if diario.comida {
                return false;
            }
            diario.comida = true;
        }
        "caricia" => {
            if diario.caricia {
                return false;
            }
            diario.caricia = true;
        }
        "baño" => {
            if diario.banio {
                return false;
            }
            diario.banio = true;
        }
        _ => return false,
    }
    true
}

/// Otorga XP y peces, subiendo de nivel mientras alcance.
pub fn otorgar(cat: &mut GatoCat, xp: i64, peces: i64) -> Ganado {
    let mut ganado = Ganado {
        xp: (xp as f64 * multiplicador(cat)).round() as i64,
        peces,
        subio: false,
    };
    let economia = cat.economia.get_or_insert_with(|| Economia {
        nivel: 1,
        ..Default::default()
    });
    economia.xp += ganado.xp;
    economia.peces += peces;
    while economia.xp >= economia.nivel * 100 {
        economia.xp -= economia.nivel * 100;
        economia.nivel += 1;
        ganado.subio = true;
    }
    ganado
}

/// Ánimo actual (`""` si neutro).
pub fn animo(cat: &GatoCat) -> &'static str {
    let Some(s) = cat.stats.as_ref() else {
        return "";
    };
    if s.hambre < 25.0 {
        return "hambriento";
    }
    if s.felicidad < 25.0 {
        return "triste";
    }
    if s.felicidad >= 85.0 {
        return "feliz";
    }
    ""
}

/// Carga la base de datos normalizando todas las entradas.
pub fn cargar(path: &Path, now: DateTime<Utc>) -> HashMap<String, GatoCat> {
    let Ok(raw) = std::fs::read(path) else {
        return HashMap::new();
    };
    if raw.is_empty() {
        return HashMap::new();
    }
    let Ok(mut db) = serde_json::from_slice::<HashMap<String, GatoCat>>(&raw) else {
        return HashMap::new();
    };
    for cat in db.values_mut() {
        normalizar(cat, now);
    }
    db
}

/// Guarda la base de datos con indentación de 2 espacios.
pub fn guardar(path: &Path, db: &HashMap<String, GatoCat>) {
    let Ok(raw) = serde_json::to_vec_pretty(db) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, raw);
}

/// Limpia el nombre: quita markdown, deja letras/números/espacios y recorta a 10.
pub fn sanitizar_nombre(texto: &str) -> String {
    let mut out = String::new();
    for r in texto.chars() {
        if matches!(r, '\\' | '*' | '_' | '`' | '~' | '[' | ']' | '\n') {
            continue;
        }
        if r.is_alphabetic() || r.is_numeric() || r == ' ' {
            out.push(r);
        }
    }
    let limpio = out.split_whitespace().collect::<Vec<_>>().join(" ");
    limpio.chars().take(10).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;
    use chrono::TimeZone;
    use whatsbot_core::message::ReceivedMessage;

    fn ahora() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 24, 12, 0, 0).unwrap()
    }

    #[test]
    fn gato_crear_y_normalizar() {
        let cat = crear("u1", ahora());
        assert_eq!(cat.name, "Michi");
        assert_eq!(cat.scene, "Sala Principal");
        let stats = cat.stats.unwrap();
        assert_eq!(
            (stats.hambre, stats.energia, stats.felicidad),
            (50.0, 100.0, 50.0)
        );
        assert_eq!(cat.economia.unwrap().nivel, 1);

        let mut raro = GatoCat {
            stats: Some(Stats {
                hambre: 999.0,
                energia: -5.0,
                felicidad: 101.0,
            }),
            ..Default::default()
        };
        normalizar(&mut raro, ahora());
        let stats = raro.stats.unwrap();
        assert_eq!(
            (stats.hambre, stats.energia, stats.felicidad),
            (100.0, 0.0, 100.0)
        );
        assert_eq!(raro.name, "Michi");
        assert!(raro.economia.is_some());
        assert!(raro.racha.is_some());
        assert!(raro.diario.is_some());
    }

    #[test]
    fn gato_aplicar_decay() {
        let now = ahora();
        let mut cat = crear("u1", now);
        cat.stats = Some(Stats {
            hambre: 80.0,
            energia: 80.0,
            felicidad: 80.0,
        });
        cat.last_update = (now - ChronoDuration::hours(4)).timestamp_millis();
        aplicar_decay(&mut cat, now);
        let stats = cat.stats.unwrap();
        assert_eq!(stats.hambre, 64.0);
        assert_eq!(stats.felicidad, 68.0);
        assert_eq!(stats.energia, 72.0);
        assert_eq!(cat.last_update, now.timestamp_millis());

        let mut dormido = crear("u2", now);
        dormido.stats = Some(Stats {
            hambre: 80.0,
            energia: 80.0,
            felicidad: 80.0,
        });
        dormido.last_update = (now - ChronoDuration::hours(24)).timestamp_millis();
        dormido.siesta = Some(Siesta {
            despierta: (now + ChronoDuration::hours(2)).timestamp_millis(),
            ..Default::default()
        });
        aplicar_decay(&mut dormido, now);
        let stats = dormido.stats.unwrap();
        assert_eq!(stats.hambre, 32.0);
        assert_eq!(stats.energia, 80.0);
        assert_eq!(stats.felicidad, 80.0);
    }

    #[test]
    fn gato_racha_y_multiplicador() {
        let now = ahora();
        let mut cat = crear("u1", now);
        assert_eq!(registrar_racha(&mut cat, now), 1.05);

        cat.racha.as_mut().unwrap().ultimo_dia = Some(ayer_iso(now));
        cat.racha.as_mut().unwrap().dias = 2;
        assert_eq!(registrar_racha(&mut cat, now), 1.15);

        cat.racha.as_mut().unwrap().dias = 1000;
        assert_eq!(multiplicador(&cat), 2.0);
    }

    #[test]
    fn gato_marcar_diario() {
        let now = ahora();
        let mut cat = crear("u1", now);
        assert!(marcar_diario(&mut cat, "comida", now));
        assert!(!marcar_diario(&mut cat, "comida", now));
        assert!(marcar_diario(&mut cat, "caricia", now));
        assert!(marcar_diario(&mut cat, "baño", now));
        assert!(!marcar_diario(&mut cat, "otro", now));
    }

    #[test]
    fn gato_otorgar_y_subir_nivel() {
        let mut cat = crear("u1", ahora());
        cat.racha.as_mut().unwrap().dias = 0;
        let ganado = otorgar(&mut cat, 250, 5);
        assert!(ganado.subio);
        let economia = cat.economia.unwrap();
        assert_eq!(economia.xp, 150);
        assert_eq!(economia.nivel, 2);
        assert_eq!(economia.peces, 5);
    }

    #[test]
    fn gato_animo() {
        let casos = [
            (
                Stats {
                    hambre: 10.0,
                    felicidad: 90.0,
                    ..Default::default()
                },
                "hambriento",
            ),
            (
                Stats {
                    hambre: 50.0,
                    felicidad: 10.0,
                    ..Default::default()
                },
                "triste",
            ),
            (
                Stats {
                    hambre: 50.0,
                    felicidad: 90.0,
                    ..Default::default()
                },
                "feliz",
            ),
            (
                Stats {
                    hambre: 50.0,
                    felicidad: 50.0,
                    ..Default::default()
                },
                "",
            ),
        ];
        for (stats, want) in casos {
            let debug = format!("{stats:?}");
            let mut cat = crear("u", ahora());
            cat.stats = Some(stats);
            assert_eq!(animo(&cat), want, "stats={debug}");
        }
    }

    #[test]
    fn gato_guardar_y_cargar() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("assets/gatos_data.json");
        let mut db = HashMap::new();
        let mut cat = crear("u1", ahora());
        cat.name = "Bigotes".into();
        db.insert("u1".to_string(), cat);
        guardar(&path, &db);

        let raw = std::fs::read(&path).unwrap();
        assert_eq!(raw.first(), Some(&b'{'));
        let cargado = cargar(&path, ahora());
        assert_eq!(cargado.len(), 1);
        assert_eq!(cargado["u1"].name, "Bigotes");
    }

    #[test]
    fn render_muestra_siesta_y_acciones() {
        let mut cat = crear("u", ahora());
        cat.scene = "Cocina".into();
        let texto = render_screen(&cat, COCINA_REPOSO, "nota");
        assert!(texto.contains("🍖 50%"), "{texto}");
        assert!(
            texto.contains("Acciones: 👍(Sala) | ❤️(Alimentar)"),
            "{texto}"
        );
        assert!(texto.contains("nota"), "{texto}");
        assert!(texto.contains("│"), "{texto}");

        cat.siesta = Some(Siesta {
            despierta: ahora().timestamp_millis() + 3_600_000,
            ..Default::default()
        });
        let texto = render_screen(&cat, &dormir_reposo(0), "");
        assert!(texto.contains("💤 Duerme hasta"), "{texto}");
        assert!(!texto.contains("Acciones:"), "{texto}");
    }

    #[test]
    fn arte_actual_variantes() {
        let mut cat = crear("u", ahora());
        assert_eq!(arte_actual(&cat), SALA_REPOSO);
        cat.stats = Some(Stats {
            hambre: 50.0,
            felicidad: 90.0,
            ..Default::default()
        });
        assert_eq!(arte_actual(&cat), SALA_FELIZ);
        cat.scene = "Cocina".into();
        assert_eq!(arte_actual(&cat), COCINA_REPOSO);
        cat.siesta = Some(Siesta::default());
        assert_eq!(arte_actual(&cat), dormir_reposo(0));
        assert_eq!(sala_arte("triste"), Some(SALA_TRISTE));
        assert_eq!(sala_arte("otro"), None);
        assert_eq!(fmt_mult(1.05), "×1.05");
    }

    #[test]
    fn renombrar_guarda_nombre() {
        let dir = tempfile::tempdir().unwrap();
        let gato = Gato::for_tests(dir.path().join("gatos.json"), ahora);
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("gato", &["Bigotes"]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        gato.handle(&ctx).unwrap();
        let textos = c.texts();
        assert!(textos[0].contains("ahora se llama"), "{textos:?}");
        assert_eq!(gato.db()["1"].name, "Bigotes");
    }

    #[test]
    fn reaccion_acaricia_actualiza_stats_y_pantalla() {
        let dir = tempfile::tempdir().unwrap();
        let mut gato = Gato::for_tests(dir.path().join("gatos.json"), ahora);
        // RNG alto: nunca toca la rama del arañazo (10 % aleatorio).
        gato.rng = Arc::new(|_| 99);
        let mut db = HashMap::new();
        let mut cat = crear("1", ahora());
        cat.ultima_caricia = 0;
        db.insert("1".to_string(), cat);
        gato.guardar_db(&db);

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("gato", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        let editado = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = editado.clone();
        ctx.edit_hook = Some(Arc::new(move |_id: &str, texto: &str| {
            registro.lock().unwrap().push(texto.to_string());
            Ok(())
        }));

        let juego = Arc::new(Juego {
            user_id: "1".into(),
            display_id: Mutex::new("DISP".into()),
            animando: AtomicBool::new(false),
            last_text: Mutex::new(String::new()),
            ctx: ctx.clone(),
            generacion: AtomicU64::new(0),
            cerrado: AtomicBool::new(false),
        });
        gato.juegos
            .lock()
            .unwrap()
            .insert("CTRL".to_string(), juego);

        let reaccion = whatsbot_core::message::ReactionMessage {
            text: "😂".into(),
            target_id: "CTRL".into(),
            participant: "1@s.whatsapp.net".into(),
            ..Default::default()
        };
        let reactor = Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER);
        gato.procesar_reaccion(&reaccion, &reactor);

        let db = gato.db();
        assert!(db["1"].stats.as_ref().unwrap().felicidad >= 50.0);
        assert!(
            !editado.lock().unwrap().is_empty(),
            "debía editar la pantalla"
        );
    }

    #[test]
    fn bordes_de_base_de_datos() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gatos.json");
        let now = ahora();

        // Archivo corrupto → base vacía.
        std::fs::write(&path, b"{roto").unwrap();
        assert!(cargar(&path, now).is_empty());

        // Ruta inválida al guardar → no revienta.
        guardar(&dir.path().join("sub").join("gatos.json"), &HashMap::new());
        guardar(dir.path(), &HashMap::new());

        // Normalización de fechas cero y valores negativos.
        let mut cat = GatoCat {
            created_at: -5,
            last_update: 0,
            stats: Some(Stats {
                hambre: -10.0,
                felicidad: 200.0,
                energia: 50.0,
            }),
            ..Default::default()
        };
        normalizar(&mut cat, now);
        assert_eq!(cat.last_update, now.timestamp_millis());
        assert_eq!(cat.created_at, -5);
        assert_eq!(cat.stats.as_ref().unwrap().hambre, 0.0);
        assert_eq!(cat.stats.as_ref().unwrap().felicidad, 100.0);

        // Misma racha el mismo día no incrementa.
        let mut cat = crear("u", now);
        registrar_racha(&mut cat, now);
        registrar_racha(&mut cat, now);
        assert_eq!(cat.racha.as_ref().unwrap().dias, 1);

        // Varias subidas de nivel de golpe.
        let mut cat = crear("u", now);
        cat.racha.as_mut().unwrap().dias = 0;
        let ganado = otorgar(&mut cat, 1000, 0);
        assert!(ganado.subio);
        assert!(cat.economia.as_ref().unwrap().nivel > 2);

        // Día nuevo reinicia el diario.
        let mut cat = crear("u", now);
        assert!(marcar_diario(&mut cat, "comida", now));
        assert!(marcar_diario(
            &mut cat,
            "comida",
            now + ChronoDuration::days(1)
        ));

        // Sin stats no hay ánimo.
        let sin_stats = GatoCat::default();
        assert_eq!(animo(&sin_stats), "");

        // Letras unicode se conservan.
        assert_eq!(sanitizar_nombre("Ñandú año"), "Ñandú año");
    }

    #[test]
    fn inicia_juego_y_muestra_pantalla() {
        let dir = tempfile::tempdir().unwrap();
        let gato = Gato::for_tests(dir.path().join("gatos.json"), ahora);
        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("gato", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        gato.handle(&ctx).unwrap();
        let textos = c.texts();
        assert_eq!(textos.len(), 2, "{textos:?}");
        assert!(
            textos[0].contains("Hora de jugar") || textos[0].contains("🐾"),
            "{textos:?}"
        );
        assert!(textos[1].contains("Reacciona con"), "{textos:?}");
        // El gato quedó persistido con la racha del día.
        let db = gato.db();
        assert_eq!(db["1"].racha.as_ref().unwrap().dias, 1);
    }

    #[test]
    fn acciones_por_reaccion() {
        let dir = tempfile::tempdir().unwrap();
        let mut gato = Gato::for_tests(dir.path().join("gatos.json"), ahora);
        // Índice siempre válido y sin arañazo aleatorio.
        gato.rng = Arc::new(|n| n.saturating_sub(1));
        let mut db = HashMap::new();
        db.insert("1".to_string(), crear("1", ahora()));
        gato.guardar_db(&db);

        let c = Arc::new(Capture::default());
        let mut ctx = c.ctx("gato", &[]);
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: whatsbot_core::message::MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx.edit_hook = Some(Arc::new(|_, _| Ok(())));
        let juego = Arc::new(Juego {
            user_id: "1".into(),
            display_id: Mutex::new("DISP".into()),
            animando: AtomicBool::new(false),
            last_text: Mutex::new(String::new()),
            ctx: ctx.clone(),
            generacion: AtomicU64::new(0),
            cerrado: AtomicBool::new(false),
        });
        gato.juegos
            .lock()
            .unwrap()
            .insert("CTRL".to_string(), juego);
        let reaccionar = |emoji: &str| {
            gato.procesar_reaccion(
                &whatsbot_core::message::ReactionMessage {
                    text: emoji.into(),
                    target_id: "CTRL".into(),
                    ..Default::default()
                },
                &Jid::new("1", whatsbot_core::jid::DEFAULT_USER_SERVER),
            )
        };

        // Baño: menos energía, más felicidad.
        reaccionar("😮");
        let cat = gato.db()["1"].clone();
        assert_eq!(cat.stats.as_ref().unwrap().energia, 90.0);
        assert_eq!(cat.stats.as_ref().unwrap().felicidad, 55.0);

        // Siesta y despertar.
        reaccionar("😢");
        assert!(gato.db()["1"].siesta.is_some());
        reaccionar("👍");
        assert!(gato.db()["1"].siesta.is_none());

        // Ir a la cocina, comer y volver.
        reaccionar("❤️");
        assert_eq!(gato.db()["1"].scene, "Cocina");
        let hambre_antes = gato.db()["1"].stats.as_ref().unwrap().hambre;
        reaccionar("❤️");
        assert!(gato.db()["1"].stats.as_ref().unwrap().hambre >= hambre_antes);
        reaccionar("👍");
        assert_eq!(gato.db()["1"].scene, "Sala Principal");
    }

    #[test]
    fn gato_commands() {
        assert_eq!(Gato::new().commands(), vec!["gato".to_string()]);
    }

    #[test]
    fn gato_sanitizar_nombre() {
        let casos = [
            ("  Bigotes  ", "Bigotes"),
            ("a*b_c`d~e[f]g\n", "abcdefg"),
            ("Michi 123", "Michi 123"),
            ("", ""),
            ("NombreMuyLargoYa", "NombreMuyL"),
        ];
        for (entrada, want) in casos {
            assert_eq!(sanitizar_nombre(entrada), want, "entrada={entrada:?}");
        }
    }
}

// ─── Sprites (ASCII) ───────────────────────────────────────────────────────

pub const COCINA_REPOSO: &str = " ╱|_\n(•  •7\n 、 ˜〵\n じしˍ,)ノ";
pub const COCINA_PARPADEO: &str = " ╱|_\n(-  -7\n 、 ˜〵\n じしˍ,)ノ";
pub const SALA_REPOSO: &str = "     へ   ♡\n ૮ - ‸՛)   \n  / ⁻ ៸|   \n乀 (ˍ,لل   ";
pub const SALA_PARPADEO: &str = "     へ   ♡\n ૮  > <)   \n  / ⁻ ៸|   \n乀 (ˍ,لل   ";
pub const SALA_FELIZ: &str = "   へ  ♡♡\n ૮ ^ ^)   \n  / ⁻ ៸|   \n乀 (ˍ,لل   ";
pub const SALA_TRISTE: &str = "     へ    \n ૮  ‸ ｡)~ \n  / ⁻ ៸|   \n乀 (ˍ,لل   ";
pub const SALA_HAMBRIENTO: &str = "     へ  〜\n ૮ ▽  )~  \n  / ⁻ ៸|   \n乀 (ˍ,لل   ";
pub const SALA_ENFADADO: &str = "     へ  ‼\n ૮ >Д<)つ \n  / ⁻ ៸|   \n乀 (ˍ,لل   ";

pub const COMIDAS: [&str; 6] = ["🍤", "🍗", "🍣", "🥩", "🍉", "🍋"];

/// Arte de sala para un ánimo.
pub fn sala_arte(animo: &str) -> Option<&'static str> {
    match animo {
        "feliz" => Some(SALA_FELIZ),
        "triste" => Some(SALA_TRISTE),
        "hambriento" => Some(SALA_HAMBRIENTO),
        "enfadado" => Some(SALA_ENFADADO),
        _ => None,
    }
}

fn cocina_comer1(food: &str) -> String {
    format!(" ╱|_\n(•  •7\n 、 ˜〵\n {food}しˍ,)ノ")
}
fn cocina_comer2(food: &str) -> String {
    format!(" ╱|_\n(•  •7\n {food}૮〵\n  | ˍ,)ノ")
}
fn cocina_masticar(m: &str) -> String {
    format!(" ╱|__\n(• {m} •7\n ꪒ  ꪒ〵\n じしˍ,)ノ")
}
fn cocina_limon(m: &str, t: &str) -> String {
    format!(" ╱| _\n( >{m}< 7\n 、 ˜〵\n じしˍ,){t}")
}
fn sala_caricia(i: usize) -> String {
    let corazon = if i % 2 != 0 { "♡" } else { "  ♡" };
    format!("{corazon}  へ  \n ૮ ᵕ  )   \n  / ⁻ ៸|   \n乀 (ˍ,لل   ")
}
fn dormir_reposo(i: usize) -> String {
    let z1 = ["z", "Z", "ᶻ"][i % 3];
    let z2 = ["Z", "z", "z"][i % 3];
    let z3 = ["ᶻ", "Z", "z"][i % 3];
    format!("      へ {z1} \n ૮  -  ) {z2}\n  / ⁻ ៸| {z3}\n乀 (ˍ,لل      ")
}
fn banio_burbujas(i: usize) -> String {
    let b = match i % 4 {
        0 => ["○", "°", "o"],
        1 => ["°", "*", "○"],
        2 => ["o", "○", "*"],
        _ => ["*", "o", "°"],
    };
    format!(
        "  {} へ {}\n ( ˘ ˰ )  \n ¤ ⁻ ៸| {} \n乀(ˍ,لل     ",
        b[0], b[1], b[2]
    )
}

// ─── Interfaz interactiva ─────────────────────────────────────────────────

use chrono::TimeZone;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use whatsbot_core::message::ReactionMessage;
use whatsbot_core::{Addon, Context, Jid, Result};

type DelayFn = Arc<dyn Fn(Duration) + Send + Sync>;
type NowFnUi = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;
type PathFn = Arc<dyn Fn() -> PathBuf + Send + Sync>;
type RngFn = Arc<dyn Fn(usize) -> usize + Send + Sync>;

const INACTIVIDAD: Duration = Duration::from_millis(40_000);
const PARPADEO: Duration = Duration::from_millis(7_000);
const SIESTA_MS: i64 = 3 * 3_600_000;
const COOLDOWN_CARICIA_MS: i64 = 60_000;
const COOLDOWN_BANIO_MS: i64 = 300_000;
const ENERGIA_BANIO: f64 = 10.0;
const RAZON_INACTIVIDAD: &str = "/ᐠ - ˕ -マ Ⳋ n/ > Mucha inactividad, me aburrí.";
const RAZON_OTRO_CHAT: &str =
    "/ᐠ - ˕ -マ Ⳋ n/ > Me llamaste desde otro chat. Cerrando esta pantalla.";
const TEXTO_CONTROL: &str = "> ✨ Reacciona con 👍 ❤️ 😂 😮 😢 🙌 para interactuar";

struct Juego {
    user_id: String,
    display_id: Mutex<String>,
    animando: AtomicBool,
    last_text: Mutex<String>,
    ctx: Context,
    generacion: AtomicU64,
    cerrado: AtomicBool,
}

impl Juego {
    fn animando(&self) -> bool {
        self.animando.load(Ordering::SeqCst)
    }

    fn set_animando(&self, v: bool) {
        self.animando.store(v, Ordering::SeqCst);
    }
}

/// Addon del tamagotchi.
#[derive(Clone)]
pub struct Gato {
    db_path: PathFn,
    now: NowFnUi,
    delay: DelayFn,
    rng: RngFn,
    juegos: Arc<Mutex<HashMap<String, Arc<Juego>>>>,
}

impl Gato {
    /// Addon con valores reales.
    pub fn new() -> Self {
        Self {
            db_path: Arc::new(|| whatsbot_core::paths::data_path(&["assets", "gatos_data.json"])),
            now: Arc::new(Utc::now),
            delay: Arc::new(|d: Duration| std::thread::sleep(d)),
            rng: Arc::new(|n| {
                use rand::Rng;
                if n == 0 {
                    0
                } else {
                    rand::rng().random_range(0..n)
                }
            }),
            juegos: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Addon con ruta y reloj inyectados (tests).
    pub fn for_tests(
        path: impl Into<PathBuf>,
        now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static,
    ) -> Self {
        let path = path.into();
        let mut addon = Self::new();
        addon.db_path = Arc::new(move || path.clone());
        addon.now = Arc::new(now);
        addon.delay = Arc::new(|_| {});
        addon
    }

    fn db(&self) -> HashMap<String, GatoCat> {
        cargar(&(self.db_path)(), (self.now)())
    }

    fn guardar_db(&self, db: &HashMap<String, GatoCat>) {
        guardar(&(self.db_path)(), db);
    }

    fn juego(&self, id: &str) -> Option<Arc<Juego>> {
        whatsbot_core::lock(&self.juegos).get(id).cloned()
    }

    fn cerrar_juego(&self, id: &str, razon: &str) {
        let juego = whatsbot_core::lock(&self.juegos).remove(id);
        let Some(juego) = juego else {
            return;
        };
        juego.cerrado.store(true, Ordering::SeqCst);
        let display = juego.display_id.lock().unwrap().clone();
        if !display.is_empty() {
            let _ = juego.ctx.edit(&display, razon);
        } else {
            let _ = juego.ctx.send_text(razon);
        }
    }

    fn cerrar_juegos_de(&self, user_id: &str, razon: &str) {
        let ids: Vec<String> = self
            .juegos
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, juego)| juego.user_id == user_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.cerrar_juego(&id, razon);
        }
    }

    fn reiniciar_timer(&self, id: &str) {
        let Some(juego) = self.juego(id) else {
            return;
        };
        let generacion = juego.generacion.fetch_add(1, Ordering::SeqCst) + 1;
        let juegos = self.juegos.clone();
        let id = id.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(INACTIVIDAD);
            let juego = juegos.lock().unwrap().get(&id).cloned();
            if let Some(juego) = juego {
                if juego.generacion.load(Ordering::SeqCst) == generacion {
                    juegos.lock().unwrap().remove(&id);
                    juego.cerrado.store(true, Ordering::SeqCst);
                    let display = juego.display_id.lock().unwrap().clone();
                    if !display.is_empty() {
                        let _ = juego.ctx.edit(&display, RAZON_INACTIVIDAD);
                    }
                }
            }
        });
    }

    fn pantalla(&self, juego: &Juego, cat: &GatoCat, arte: &str, nota: &str) {
        let texto = render_screen(cat, arte, nota);
        if *juego.last_text.lock().unwrap() == texto {
            return;
        }
        let display = juego.display_id.lock().unwrap().clone();
        if display.is_empty() {
            return;
        }
        if juego.ctx.edit(&display, &texto).is_ok() {
            *juego.last_text.lock().unwrap() = texto;
        }
    }

    fn iniciar_juego(&self, ctx: &Context) -> Result<()> {
        let chat = ctx.chat_jid();
        let user_id = user_id_of(ctx);
        self.cerrar_juegos_de(&user_id, RAZON_OTRO_CHAT);

        let mut db = self.db();
        let now = (self.now)();
        let cat = db
            .entry(user_id.clone())
            .or_insert_with(|| crear(&user_id, now));
        normalizar(cat, now);
        aplicar_decay(cat, now);
        registrar_racha(cat, now);
        cat.last_update = now.timestamp_millis();
        self.guardar_db(&db);
        let cat = db.get(&user_id).cloned().unwrap_or_default();

        let display_text = render_screen(&cat, &arte_actual(&cat), "");
        let display_id = ctx.send_text_id(&display_text).unwrap_or_default();
        let control_id = ctx.send_text_id(TEXTO_CONTROL).unwrap_or_default();

        let _ = chat;
        let juego = Arc::new(Juego {
            user_id,
            display_id: Mutex::new(display_id),
            animando: AtomicBool::new(false),
            last_text: Mutex::new(String::new()),
            ctx: ctx.clone(),
            generacion: AtomicU64::new(0),
            cerrado: AtomicBool::new(false),
        });
        self.juegos
            .lock()
            .unwrap()
            .insert(control_id.clone(), juego.clone());
        self.reiniciar_timer(&control_id);

        let gato = self.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(PARPADEO);
                let Some(juego) = gato.juego(&control_id) else {
                    return;
                };
                if juego.cerrado.load(Ordering::SeqCst) {
                    return;
                }
                gato.idle_tick(&juego);
            }
        });
        Ok(())
    }

    fn renombrar(&self, ctx: &Context, args: &[String]) -> Result<()> {
        let user_id = user_id_of(ctx);
        let nombre = sanitizar_nombre(&args.join(" "));
        if nombre.is_empty() {
            return ctx.react("⚠️");
        }
        let mut db = self.db();
        let now = (self.now)();
        let cat = db
            .entry(user_id.clone())
            .or_insert_with(|| crear(&user_id, now));
        normalizar(cat, now);
        cat.name = nombre.clone();
        self.guardar_db(&db);

        let tiene_sesion = self
            .juegos
            .lock()
            .unwrap()
            .values()
            .any(|juego| juego.user_id == user_id);
        if tiene_sesion {
            return ctx.react("✅");
        }
        ctx.reply(&format!("🐾 Tu michi ahora se llama *{nombre}*."))
    }
}

impl Default for Gato {
    fn default() -> Self {
        Self::new()
    }
}

fn user_id_of(ctx: &Context) -> String {
    let sender = ctx.sender_jid();
    let sender = if sender.is_empty() {
        ctx.chat_jid()
    } else {
        sender
    };
    sender
        .to_string()
        .split('@')
        .next()
        .unwrap_or("")
        .to_string()
}

/// `true` si el gato está durmiendo.
pub fn esta_durmiendo(cat: &GatoCat, now: DateTime<Utc>) -> bool {
    cat.siesta
        .as_ref()
        .map(|s| s.despierta > now.timestamp_millis())
        .unwrap_or(false)
}

fn arte_actual(cat: &GatoCat) -> String {
    if cat.siesta.is_some() {
        return dormir_reposo(0);
    }
    if cat.scene == "Cocina" {
        return COCINA_REPOSO.to_string();
    }
    sala_arte(animo(cat))
        .map(str::to_string)
        .unwrap_or_else(|| SALA_REPOSO.to_string())
}

fn pad_end(s: &str, width: usize) -> String {
    let n: usize = s.chars().map(|c| c.len_utf16()).sum();
    if n >= width {
        return s.to_string();
    }
    format!("{s}{}", " ".repeat(width - n))
}

fn fmt_mult(m: f64) -> String {
    format!("×{}", (m * 100.0).round() / 100.0)
}

fn acciones_de(scene: &str) -> &'static [(&'static str, &'static str)] {
    const SALA: &[(&str, &str)] = &[
        ("👍", "Estado"),
        ("❤️", "Cocina"),
        ("😂", "Caricias"),
        ("😮", "Baño"),
        ("😢", "Siesta 3h"),
        ("🙌", "Nombre"),
    ];
    const COCINA: &[(&str, &str)] = &[("👍", "Sala"), ("❤️", "Alimentar")];
    if scene == "Cocina" { COCINA } else { SALA }
}

/// Pinta la pantalla del gato.
pub fn render_screen(cat: &GatoCat, ascii_art: &str, nota: &str) -> String {
    let stats = cat.stats.clone().unwrap_or_default();
    let economia = cat.economia.clone().unwrap_or_default();
    let racha = cat.racha.clone().unwrap_or_default();
    let dormido = cat.siesta.is_some();
    let nivel = economia.nivel;

    let mut text = String::new();
    text.push_str(&format!(
        "🐾 *{}* · Lv.{nivel} · 📍 *{}*\n",
        cat.name, cat.scene
    ));
    text.push_str(&format!(
        "🍖 {}% ⚡ {}% 💖 {}%\n",
        stats.hambre.round() as i64,
        stats.energia.round() as i64,
        stats.felicidad.round() as i64
    ));
    if dormido {
        let hora = cat
            .siesta
            .as_ref()
            .and_then(|s| chrono::Local.timestamp_millis_opt(s.despierta).single())
            .map(|d| d.format("%H:%M").to_string())
            .unwrap_or_default();
        text.push_str(&format!("💤 Duerme hasta {hora}\n"));
    } else {
        text.push_str(&format!(
            "⭐ {}/{} · 🐟 {} · 🔥 {}d {}\n",
            economia.xp,
            nivel * 100,
            economia.peces,
            racha.dias,
            fmt_mult(multiplicador(cat))
        ));
    }
    if !nota.is_empty() {
        text.push_str(nota);
        text.push('\n');
    }
    if !dormido {
        let partes: Vec<String> = acciones_de(&cat.scene)
            .iter()
            .map(|(emoji, nombre)| format!("{emoji}({nombre})"))
            .collect();
        text.push_str(&format!("Acciones: {}\n", partes.join(" | ")));
    }

    text.push_str("\n```\n");
    text.push_str(&format!("◈{}◈\n", "―".repeat(20)));
    let art_lines: Vec<&str> = ascii_art.split('\n').collect();
    let start_row = 10i64 - art_lines.len() as i64;
    for i in 0..10i64 {
        if i >= start_row && !ascii_art.is_empty() {
            text.push_str(&format!(
                "│{}│\n",
                pad_end(art_lines[(i - start_row) as usize], 20)
            ));
        } else {
            text.push_str(&format!("│{}│\n", " ".repeat(20)));
        }
    }
    text.push_str(&format!("◇{}◇\n```", "―".repeat(20)));
    text
}

impl Gato {
    fn idle_tick(&self, juego: &Arc<Juego>) {
        if juego.animando() {
            return;
        }
        let db = self.db();
        let Some(cat) = db.get(&juego.user_id).cloned() else {
            return;
        };
        let now = (self.now)();
        if esta_durmiendo(&cat, now) {
            for i in 0..3 {
                if juego.animando() || juego.cerrado.load(Ordering::SeqCst) {
                    return;
                }
                self.pantalla(juego, &cat, &dormir_reposo(i), "");
                (self.delay)(Duration::from_millis(1800));
            }
            return;
        }
        if !animo(&cat).is_empty() {
            return;
        }
        let (reposo, parpadeo) = if cat.scene == "Cocina" {
            (COCINA_REPOSO, COCINA_PARPADEO)
        } else {
            (SALA_REPOSO, SALA_PARPADEO)
        };
        let _ = reposo;
        self.pantalla(juego, &cat, parpadeo, "");
        (self.delay)(Duration::from_millis(500));
        if let Some(c2) = self.db().get(&juego.user_id).cloned() {
            self.pantalla(juego, &c2, &arte_actual(&c2), "");
        }
    }

    /// Procesa una reacción sobre la pantalla del juego.
    pub fn procesar_reaccion(&self, reaction: &ReactionMessage, reactor: &Jid) {
        let target = &reaction.target_id;
        let Some(juego) = self.juego(target) else {
            return;
        };
        if user_id_of_jid(reactor) != juego.user_id || juego.animando() {
            return;
        }
        let emoji = &reaction.text;
        if emoji.is_empty() {
            return;
        }
        self.reiniciar_timer(target);

        let mut db = self.db();
        let now = (self.now)();
        let Some(cat) = db.get_mut(&juego.user_id) else {
            self.cerrar_juego(target, RAZON_INACTIVIDAD);
            return;
        };
        aplicar_decay(cat, now);
        self.guardar_db(&db);

        if esta_durmiendo(&db[&juego.user_id], now) {
            if emoji != "👍" {
                return;
            }
            return self.despertar(&juego, &mut db);
        }

        let scene = db[&juego.user_id].scene.clone();
        match (scene.as_str(), emoji.as_str()) {
            ("Sala Principal", "👍") => self.pantalla(
                &juego,
                &db[&juego.user_id],
                &arte_actual(&db[&juego.user_id]),
                "",
            ),
            ("Sala Principal", "❤️") => self.ir_a(&juego, &mut db, "Cocina"),
            ("Sala Principal", "😂") => self.acariciar(&juego, &mut db),
            ("Sala Principal", "😮") => self.bañar(&juego, &mut db),
            ("Sala Principal", "😢") => self.dormir(&juego, &mut db),
            ("Sala Principal", "🙌") => {
                let cat = db[&juego.user_id].clone();
                self.pantalla(
                    &juego,
                    &cat,
                    &arte_actual(&cat),
                    "✏️ Escribe ,gato <nombre> para renombrarlo (máx 10 caracteres).",
                );
                (self.delay)(Duration::from_secs(6));
                self.pantalla(
                    &juego,
                    &db[&juego.user_id],
                    &arte_actual(&db[&juego.user_id]),
                    "",
                );
            }
            ("Cocina", "👍") => self.ir_a(&juego, &mut db, "Sala Principal"),
            ("Cocina", "❤️") => self.alimentar(&juego, &mut db),
            _ => {}
        }
    }

    fn ir_a(&self, juego: &Juego, db: &mut HashMap<String, GatoCat>, scene: &str) {
        let Some(cat) = db.get_mut(&juego.user_id) else {
            return;
        };
        if cat.scene == scene {
            return;
        }
        cat.scene = scene.to_string();
        self.guardar_db(db);
        let cat = db[&juego.user_id].clone();
        self.pantalla(juego, &cat, &arte_actual(&cat), "");
    }

    fn alimentar(&self, juego: &Juego, db: &mut HashMap<String, GatoCat>) {
        juego.set_animando(true);
        let food = COMIDAS[(self.rng)(COMIDAS.len())];
        {
            let cat = db.get_mut(&juego.user_id).unwrap();
            cat.scene = "Comiendo...".into();
            self.pantalla(juego, cat, &cocina_comer1(food), "");
            (self.delay)(Duration::from_secs(1));
            self.pantalla(juego, cat, &cocina_comer2(food), "");
            (self.delay)(Duration::from_secs(1));
            if food == "🍋" {
                cat.stats.as_mut().unwrap().hambre =
                    clamp(cat.stats.as_ref().unwrap().hambre + 1.0);
                let bocas = ["༝", "△", "ᯅ", "Д", "‸"];
                for i in 0..6 {
                    let boca = bocas[(self.rng)(bocas.len())];
                    let cola = if i % 2 == 0 { "/" } else { "ノ" };
                    self.pantalla(juego, cat, &cocina_limon(boca, cola), "");
                    (self.delay)(Duration::from_millis(500));
                }
            } else {
                cat.stats.as_mut().unwrap().hambre =
                    clamp(cat.stats.as_ref().unwrap().hambre + 20.0);
                let bocas = ["⤙", "~", "-"];
                for i in 0..10 {
                    self.pantalla(juego, cat, &cocina_masticar(bocas[i % 3]), "");
                    (self.delay)(Duration::from_millis(500));
                }
            }
            cat.scene = "Cocina".into();
            cat.last_update = (self.now)().timestamp_millis();
        }
        let now = (self.now)();
        let ganado = if marcar_diario(db.get_mut(&juego.user_id).unwrap(), "comida", now) {
            Some(otorgar(db.get_mut(&juego.user_id).unwrap(), 10, 2))
        } else {
            None
        };
        self.guardar_db(db);
        self.celebrar(juego, db, ganado);
        let cat = db[&juego.user_id].clone();
        self.pantalla(juego, &cat, COCINA_REPOSO, "");
        juego.set_animando(false);
    }

    fn acariciar(&self, juego: &Juego, db: &mut HashMap<String, GatoCat>) {
        let ahora = (self.now)().timestamp_millis();
        if ahora - db[&juego.user_id].ultima_caricia < COOLDOWN_CARICIA_MS {
            return self.aviso(juego, db, SALA_FELIZ, "🫶 Aún está lleno de mimos...");
        }
        juego.set_animando(true);
        db.get_mut(&juego.user_id).unwrap().ultima_caricia = ahora;
        self.pantalla(juego, &db[&juego.user_id], &sala_caricia(0), "");
        (self.delay)(Duration::from_millis(800));
        self.pantalla(juego, &db[&juego.user_id], &sala_caricia(1), "");
        (self.delay)(Duration::from_millis(800));

        let mut ganado = None;
        let felicidad = db[&juego.user_id].stats.as_ref().unwrap().felicidad;
        if felicidad >= 98.0 || (self.rng)(100) < 10 {
            let cat = db.get_mut(&juego.user_id).unwrap();
            cat.stats.as_mut().unwrap().felicidad =
                clamp(cat.stats.as_ref().unwrap().felicidad - 3.0);
            self.guardar_db(db);
            self.pantalla(
                juego,
                &db[&juego.user_id],
                SALA_ENFADADO,
                "💢 ¡Te arañó! Ya tenía suficientes mimos.",
            );
            (self.delay)(Duration::from_millis(1800));
        } else {
            let now = (self.now)();
            let cat = db.get_mut(&juego.user_id).unwrap();
            cat.stats.as_mut().unwrap().felicidad =
                clamp(cat.stats.as_ref().unwrap().felicidad + 4.0);
            if marcar_diario(cat, "caricia", now) {
                ganado = Some(otorgar(cat, 6, 1));
            }
            self.guardar_db(db);
        }
        self.celebrar(juego, db, ganado);
        juego.set_animando(false);
    }

    fn bañar(&self, juego: &Juego, db: &mut HashMap<String, GatoCat>) {
        if db[&juego.user_id].stats.as_ref().unwrap().energia < ENERGIA_BANIO {
            return self.aviso(
                juego,
                db,
                SALA_TRISTE,
                &format!(
                    "⚡ Demasiado cansado para bañarse (necesita {ENERGIA_BANIO}% de energía)."
                ),
            );
        }
        let ahora = (self.now)().timestamp_millis();
        if ahora - db[&juego.user_id].ultima_banio < COOLDOWN_BANIO_MS {
            return self.aviso(
                juego,
                db,
                SALA_ENFADADO,
                "🛁 Recién bañado, déjalo un rato.",
            );
        }
        juego.set_animando(true);
        db.get_mut(&juego.user_id).unwrap().ultima_banio = ahora;
        for i in 0..5 {
            self.pantalla(juego, &db[&juego.user_id], &banio_burbujas(i), "");
            (self.delay)(Duration::from_millis(650));
        }
        let now = (self.now)();
        let cat = db.get_mut(&juego.user_id).unwrap();
        cat.stats.as_mut().unwrap().energia =
            clamp(cat.stats.as_ref().unwrap().energia - ENERGIA_BANIO);
        cat.stats.as_mut().unwrap().felicidad = clamp(cat.stats.as_ref().unwrap().felicidad + 5.0);
        cat.last_update = now.timestamp_millis();
        let ganado = if marcar_diario(cat, "baño", now) {
            Some(otorgar(cat, 8, 2))
        } else {
            None
        };
        self.guardar_db(db);
        self.celebrar(juego, db, ganado);
        juego.set_animando(false);
    }

    fn dormir(&self, juego: &Juego, db: &mut HashMap<String, GatoCat>) {
        let ahora = (self.now)().timestamp_millis();
        let cat = db.get_mut(&juego.user_id).unwrap();
        if cat.siesta.is_some() {
            return;
        }
        cat.siesta = Some(Siesta {
            inicio: ahora,
            despierta: ahora + SIESTA_MS,
        });
        self.guardar_db(db);
        self.pantalla(juego, &db[&juego.user_id], &dormir_reposo(0), "");
    }

    fn despertar(&self, juego: &Juego, db: &mut HashMap<String, GatoCat>) {
        let now = (self.now)();
        let cat = db.get_mut(&juego.user_id).unwrap();
        let Some(siesta) = cat.siesta.clone() else {
            return;
        };
        let inicio = if siesta.inicio == 0 {
            siesta.despierta - SIESTA_MS
        } else {
            siesta.inicio
        };
        let fraccion =
            (((now.timestamp_millis() - inicio) as f64) / SIESTA_MS as f64).clamp(0.0, 1.0);
        cat.stats.as_mut().unwrap().energia =
            clamp(cat.stats.as_ref().unwrap().energia + fraccion * 100.0);
        cat.siesta = None;
        cat.last_update = now.timestamp_millis();
        self.guardar_db(db);
        let cat = db[&juego.user_id].clone();
        self.pantalla(juego, &cat, &arte_actual(&cat), "");
    }

    fn aviso(&self, juego: &Juego, db: &HashMap<String, GatoCat>, arte: &str, texto: &str) {
        juego.set_animando(true);
        let cat = db[&juego.user_id].clone();
        self.pantalla(juego, &cat, arte, texto);
        (self.delay)(Duration::from_millis(2200));
        self.pantalla(juego, &cat, &arte_actual(&cat), "");
        juego.set_animando(false);
    }

    fn celebrar(&self, juego: &Juego, db: &HashMap<String, GatoCat>, ganado: Option<Ganado>) {
        let cat = db[&juego.user_id].clone();
        if let Some(g) = ganado {
            if g.subio {
                let nivel = cat.economia.as_ref().map(|e| e.nivel).unwrap_or(1);
                self.pantalla(
                    juego,
                    &cat,
                    &arte_actual(&cat),
                    &format!("🎉 ¡{} subió a Lv.{nivel}!", cat.name),
                );
                (self.delay)(Duration::from_millis(2500));
            }
        }
        self.pantalla(juego, &cat, &arte_actual(&cat), "");
    }
}

fn user_id_of_jid(jid: &Jid) -> String {
    jid.to_string().split('@').next().unwrap_or("").to_string()
}

impl Addon for Gato {
    fn commands(&self) -> Vec<String> {
        vec!["gato".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        if !ctx.args.is_empty() {
            return self.renombrar(ctx, &ctx.args);
        }
        self.iniciar_juego(ctx)
    }
}
