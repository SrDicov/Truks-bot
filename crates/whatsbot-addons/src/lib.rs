//! Comandos del bot, uno por módulo como en `internal/addons` de Go.

pub mod acortar;
pub mod add;
pub mod asr;
pub mod audio_editor;
pub mod bal;
pub mod ban;
pub mod blue;
pub mod cat;
pub mod cedula;
pub mod channel;
pub mod channel_chart;
pub mod chat;
pub mod cita;
pub mod cons;
pub mod cordial;
pub mod cortisol;
pub mod dado;
pub mod debug_info;
pub mod debug_pp;
pub mod debug_st;
pub mod definir;
pub mod dl;
pub mod dl_disk;
pub mod draw;
pub mod emoji_to_gif;
pub mod envfoto;
pub mod factn;
pub mod felix;
pub mod fetch;
pub mod files;
pub mod ft;
pub mod furry;
pub mod fx;
pub mod gato;
pub mod gif;
pub mod github;
pub mod help;
pub mod id;
pub mod img;
pub mod list;
pub mod llm;
pub mod looger;
pub mod love;
pub mod misc;
pub mod mute;
pub mod occ;
pub mod ocr;
pub mod pantera;
pub mod papelera;
pub mod paste;
pub mod perfil;
pub mod pin;
pub mod prefix;
pub mod qr;
pub mod reaction;
pub mod rem;
pub mod resume;
pub mod rm;
pub mod sa;
pub mod server;
pub mod shared;
pub mod speed;
pub mod ss;
pub mod stickers;
pub mod sushi;
pub mod sysinfo;
pub mod tasas;
#[cfg(test)]
pub mod testserver;
#[cfg(test)]
pub mod testutil;
pub mod top;
pub mod trans;
pub mod ttt;
pub mod twitter;
pub mod unread;
pub mod unzip;
pub mod voz;
pub mod wallpaper;
pub mod ytdl;
pub mod ytdl_client;
pub mod ytdl_mosaic;
pub mod ytdl_session;

use std::sync::Arc;

use whatsbot_core::Router;

/// Registra todos los addons portados en el router dado.
pub fn register_all(router: &Router) {
    // Historial compartido: `unread` lo alimenta en memoria y `chat` lo lee.
    let unread = Arc::new(unread::Unread::new());
    {
        let registrador = unread.clone();
        router.register_incoming(Arc::new(move |ctx, msg| {
            registrador.handle_incoming(ctx, msg);
        }));
    }
    router.register(Arc::new(add::Add::new()));
    router.register(Arc::new(acortar::Acortar::new()));
    router.register(Arc::new(audio_editor::AudioEditor::new()));
    router.register(Arc::new(bal::Bal::new()));
    router.register(Arc::new(ban::Ban::new()));
    router.register(Arc::new(blue::Blue::new()));
    router.register(Arc::new(cat::Cat::new()));
    router.register(Arc::new(cedula::Cedula::new()));
    router.register(Arc::new(channel::Channel::new()));
    {
        let historial = unread.clone();
        router.register(Arc::new(
            chat::Chat::new()
                .with_history(move |jid, n| {
                    historial
                        .get_recent(jid, n)
                        .into_iter()
                        .map(|e| chat::HistMsg {
                            text: e.text,
                            sender: e.sender,
                            t: e.t,
                        })
                        .collect()
                })
                .clone(),
        ));
        // `Chat::new()` ya carga assets/chatSummaries.json al construirse.
    }
    router.register(Arc::new(cita::Cita::new()));
    router.register(Arc::new(cortisol::Cortisol::new()));
    router.register(Arc::new(dado::Dado::new()));
    router.register(Arc::new(debug_info::DebugInfo));
    router.register(Arc::new(debug_st::DebugSt::new()));
    router.register(Arc::new(dl::Dl::new()));
    router.register(Arc::new(emoji_to_gif::EmojiToGif::new()));
    router.register(Arc::new(envfoto::Envfoto::new()));
    router.register(Arc::new(cordial::Cordial::new()));
    router.register(Arc::new(debug_pp::DebugPp::new()));
    router.register(Arc::new(definir::Definir::new()));
    router.register(Arc::new(fetch::Fetch::new()));
    router.register(Arc::new(felix::Felix::new()));
    router.register(Arc::new(factn::Factn::new()));
    router.register(Arc::new(cons::Cons::new()));
    router.register(Arc::new(files::Files::new()));
    router.register(Arc::new(ft::Ft::new()));
    router.register(Arc::new(furry::Furry::new()));
    router.register(Arc::new(fx::Fx::new()));
    router.register(Arc::new(gato::Gato::new()));
    router.register(Arc::new(gif::Gif::new(whatsbot_core::paths::data_path(&[
        "assets",
        "statistics",
    ]))));
    router.register(Arc::new(github::Github));
    router.register(Arc::new(help::Help::new().with_live_commands({
        // A tiempo de llamada: la lista completa de comandos registrados.
        let router = router.clone();
        move || router.commands()
    })));
    router.register(Arc::new(id::Id));
    router.register(Arc::new(img::Img::new()));
    router.register(Arc::new(list::List::new()));
    router.register(Arc::new(looger::Looger::new()));
    router.register(Arc::new(love::Love::new()));
    router.register(Arc::new(misc::Misc::new()));
    router.register(Arc::new(mute::Mute::new()));
    router.register(Arc::new(occ::Occ::new()));
    router.register(Arc::new(ocr::Ocr::new()));
    router.register(Arc::new(pantera::Pantera::new()));
    router.register(Arc::new(paste::Paste::new()));
    router.register(Arc::new(perfil::Perfil::new()));
    {
        let addon: Arc<dyn whatsbot_core::Addon> = unread.clone();
        router.register(addon);
    }
    router.register(Arc::new(unzip::Unzip::new()));
    router.register(Arc::new(wallpaper::Wallpaper::new()));
    router.register(Arc::new(ytdl::Ytdl::new()));
    router.register(Arc::new(pin::Pin::new()));
    router.register(Arc::new(prefix::Prefix::new()));
    router.register(Arc::new(qr::Qr::new()));
    router.register(Arc::new(reaction::Reaction::new()));
    router.register(Arc::new(rem::Rem::new()));
    router.register(Arc::new(resume::Resume::new()));
    router.register(Arc::new(rm::Rm::new()));
    router.register(Arc::new(server::Server::new()));
    router.register(Arc::new(speed::Speed::new()));
    router.register(Arc::new(sa::SaAddon::new()));
    router.register(Arc::new(ss::Ss::new()));
    router.register(Arc::new(stickers::Stickers::new()));
    router.register(Arc::new(sushi::Sushi::new()));
    router.register(Arc::new(sysinfo::Sysinfo::new()));
    router.register(Arc::new(tasas::Tasas::new()));
    router.register(Arc::new(top::Top::new()));
    router.register(Arc::new(ttt::Ttt::new()));
    router.register(Arc::new(voz::Voz::new()));
    router.register(Arc::new(trans::Trans::new()));
    router.register(Arc::new(twitter::Twitter::new()));
}

#[cfg(test)]
mod robustez_tests;
