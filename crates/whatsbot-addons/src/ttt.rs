//! `.ttt`: tres en raya contra otra persona o el bot. Réplica de `addons/ttt.go`.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use whatsbot_core::{Addon, Context, Result};

type RngFn = Arc<dyn Fn(usize) -> usize + Send + Sync>;
type BotsFn = Arc<dyn Fn(&Context) -> Vec<String> + Send + Sync>;
type Games = Arc<Mutex<HashMap<String, Arc<Mutex<Juego>>>>>;

#[derive(Debug, Clone, Default)]
struct Espera {
    id: String,
    chat: String,
}

/// Partida de tres en raya.
#[derive(Debug, Clone, Default)]
pub struct Juego {
    chat_id: String,
    player_x: String,
    player_o: String,
    player_x_name: String,
    player_o_name: String,
    is_bot: bool,
    difficulty: String,
    board: [[String; 3]; 3],
    turn: String,
    msg_id: String,
    finished: bool,
}

fn simbolo(celda: &str) -> &'static str {
    match celda {
        "X" => "❌",
        "O" => "⭕",
        _ => "⬛",
    }
}

impl fmt::Display for Juego {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Hora de jugar ✨\n")?;
        writeln!(f, "    🅰️   🅱️   ©️")?;
        for (i, fila) in self.board.iter().enumerate() {
            let celdas: Vec<&str> = fila.iter().map(|c| simbolo(c)).collect();
            writeln!(f, "{}   {}", i + 1, celdas.join("  "))?;
        }
        writeln!(f, "\n❌ {}", self.player_x_name)?;
        if self.is_bot {
            writeln!(f, "⭕ Yo (Bot)")?;
        } else {
            writeln!(f, "⭕ {}", self.player_o_name)?;
        }
        if self.finished {
            write!(f, "\n\n🏁 Ya se terminó 🏁")
        } else {
            let mut nombre = self.player_x_name.clone();
            if self.turn == "O" {
                nombre = self.player_o_name.clone();
            }
            if self.is_bot && self.turn == "O" {
                nombre = "Yo (Bot)".to_string();
            }
            write!(
                f,
                "\n\n🎯 Le toca a: {nombre}\n📝 Dime la coordenada (ej: a1, b3)"
            )
        }
    }
}

impl Juego {
    fn play(&mut self, row: usize, col: usize) -> bool {
        if row > 2 || col > 2 || !self.board[row][col].is_empty() {
            return false;
        }
        self.board[row][col] = self.turn.clone();
        true
    }

    fn switch_turn(&mut self) {
        self.turn = if self.turn == "X" { "O" } else { "X" }.to_string();
    }

    fn winner(&self) -> String {
        let b = &self.board;
        let lineas: [[&str; 3]; 8] = [
            [&b[0][0], &b[0][1], &b[0][2]],
            [&b[1][0], &b[1][1], &b[1][2]],
            [&b[2][0], &b[2][1], &b[2][2]],
            [&b[0][0], &b[1][0], &b[2][0]],
            [&b[0][1], &b[1][1], &b[2][1]],
            [&b[0][2], &b[1][2], &b[2][2]],
            [&b[0][0], &b[1][1], &b[2][2]],
            [&b[0][2], &b[1][1], &b[2][0]],
        ];
        for linea in lineas {
            if !linea[0].is_empty() && linea[0] == linea[1] && linea[1] == linea[2] {
                return linea[0].to_string();
            }
        }
        let lleno = b.iter().all(|fila| fila.iter().all(|c| !c.is_empty()));
        if lleno {
            return "draw".to_string();
        }
        String::new()
    }

    fn evaluate_board(&self) -> i32 {
        let mut score = 0;
        if self.board[1][1] == "O" {
            score += 3;
        } else if self.board[1][1] == "X" {
            score -= 3;
        }
        for (r, c) in [(0, 0), (0, 2), (2, 0), (2, 2)] {
            if self.board[r][c] == "O" {
                score += 2;
            } else if self.board[r][c] == "X" {
                score -= 2;
            }
        }
        score
    }

    fn minimax_limited(&mut self, depth: i32, maximizing: bool, limit: i32) -> i32 {
        let winner = self.winner();
        if winner == "O" {
            return 10 - depth;
        }
        if winner == "X" {
            return depth - 10;
        }
        if winner == "draw" || depth == limit {
            return self.evaluate_board();
        }
        let mut mejor = if maximizing { i32::MIN } else { i32::MAX };
        let jugador = if maximizing { "O" } else { "X" };
        for r in 0..3 {
            for c in 0..3 {
                if self.board[r][c].is_empty() {
                    self.board[r][c] = jugador.to_string();
                    let score = self.minimax_limited(depth + 1, !maximizing, limit);
                    self.board[r][c].clear();
                    if maximizing {
                        mejor = mejor.max(score);
                    } else {
                        mejor = mejor.min(score);
                    }
                }
            }
        }
        mejor
    }

    fn available_moves(&self) -> Vec<(usize, usize)> {
        let mut moves = Vec::new();
        for (r, fila) in self.board.iter().enumerate() {
            for (c, celda) in fila.iter().enumerate() {
                if celda.is_empty() {
                    moves.push((r, c));
                }
            }
        }
        moves
    }

    fn easy_move(&self, rng: &dyn Fn(usize) -> usize) -> (usize, usize) {
        let moves = self.available_moves();
        moves[rng(moves.len())]
    }

    fn medium_move(&mut self, rng: &dyn Fn(usize) -> usize) -> (usize, usize) {
        let moves = self.available_moves();
        if (rng(100) as f64) / 100.0 < 0.7 {
            for jugador in ["O", "X"] {
                for &(r, c) in &moves {
                    self.board[r][c] = jugador.to_string();
                    if self.winner() == jugador {
                        self.board[r][c].clear();
                        return (r, c);
                    }
                    self.board[r][c].clear();
                }
            }
            let mut mejor = i32::MIN;
            let mut mejor_move = moves[0];
            let limite = if rng(2) == 0 { 2 } else { 3 };
            for &(r, c) in &moves {
                self.board[r][c] = "O".to_string();
                let score = self.minimax_limited(0, false, limite);
                self.board[r][c].clear();
                if score > mejor {
                    mejor = score;
                    mejor_move = (r, c);
                }
            }
            return mejor_move;
        }
        let preferidas: Vec<(usize, usize)> = moves
            .iter()
            .copied()
            .filter(|(r, c)| {
                (*r == 1 && *c == 1)
                    || (*r == 0 && *c == 0)
                    || (*r == 0 && *c == 2)
                    || (*r == 2 && *c == 0)
                    || (*r == 2 && *c == 2)
            })
            .collect();
        if !preferidas.is_empty() && rng(100) < 70 {
            return preferidas[rng(preferidas.len())];
        }
        moves[rng(moves.len())]
    }

    fn hard_move(&mut self) -> (usize, usize) {
        let mut mejor = i32::MIN;
        let mut mejor_move = (0, 0);
        for r in 0..3 {
            for c in 0..3 {
                if self.board[r][c].is_empty() {
                    self.board[r][c] = "O".to_string();
                    let score = self.minimax_limited(0, false, 9);
                    self.board[r][c].clear();
                    if score > mejor {
                        mejor = score;
                        mejor_move = (r, c);
                    }
                }
            }
        }
        mejor_move
    }

    fn make_bot_move(&mut self, rng: &dyn Fn(usize) -> usize) {
        let movida = match self.difficulty.as_str() {
            "facil" => self.easy_move(rng),
            "dificil" => self.hard_move(),
            _ => self.medium_move(rng),
        };
        self.play(movida.0, movida.1);
    }
}

/// Addon del juego.
pub struct Ttt {
    games: Games,
    waiting: Arc<Mutex<Option<Espera>>>,
    rng: RngFn,
    bots: BotsFn,
    bot_delay: Duration,
    game_timeout: Duration,
}

impl Ttt {
    /// Addon con aleatoriedad y entorno reales.
    pub fn new() -> Self {
        Self {
            games: Arc::new(Mutex::new(HashMap::new())),
            waiting: Arc::new(Mutex::new(None)),
            rng: Arc::new(|n| {
                use rand::Rng;
                if n == 0 {
                    0
                } else {
                    rand::rng().random_range(0..n)
                }
            }),
            bots: Arc::new(crate::shared::bot_identity_numbers),
            bot_delay: Duration::from_secs(1),
            game_timeout: Duration::from_secs(4 * 60),
        }
    }

    /// Addon con aleatoriedad inyectada (tests).
    pub fn with_rng(rng: impl Fn(usize) -> usize + Send + Sync + 'static) -> Self {
        let mut ttt = Self::new();
        ttt.rng = Arc::new(rng);
        ttt
    }

    /// Sustituye los números del bot.
    pub fn with_bots(
        mut self,
        bots: impl Fn(&Context) -> Vec<String> + Send + Sync + 'static,
    ) -> Self {
        self.bots = Arc::new(bots);
        self
    }

    fn editar(&self, ctx: &Context, msg_id: &str, texto: &str) {
        if msg_id.is_empty() {
            let _ = ctx.send_text(texto);
            return;
        }
        let _ = ctx.edit(msg_id, texto);
    }

    fn finish(&self, ctx: &Context, juego: &Arc<Mutex<Juego>>, resultado: &str) {
        let texto = {
            let mut g = juego.lock().unwrap();
            g.finished = true;
            let mut texto = g.to_string();
            match resultado {
                "draw" => texto.push_str("\n\n🤝 Quedamos iguales... empate ✨"),
                "O" if g.is_bot => texto.push_str("\n\n🤖 Gané...! fue muy divertido"),
                "X" if g.is_bot => texto.push_str("\n\n🎉 ¡Me ganaste!... Eres super listo 💕"),
                _ => {
                    let ganador = if resultado == "O" {
                        g.player_o_name.clone()
                    } else {
                        g.player_x_name.clone()
                    };
                    texto.push_str(&format!("\n\n🎉 Ganó {ganador}, felicidades"));
                }
            }
            texto
        };
        let msg_id = juego.lock().unwrap().msg_id.clone();
        self.editar(ctx, &msg_id, &texto);
        self.games
            .lock()
            .unwrap()
            .remove(&juego.lock().unwrap().chat_id);
    }

    fn handle_move(
        &self,
        ctx: &Context,
        juego: &Arc<Mutex<Juego>>,
        (row, col): (usize, usize),
    ) -> Result<()> {
        let sender = ctx.sender_jid().to_string();
        {
            let g = juego.lock().unwrap();
            let actual = if g.turn == "O" {
                &g.player_o
            } else {
                &g.player_x
            };
            if *actual != sender {
                if g.is_bot && g.turn == "O" {
                    drop(g);
                    return ctx.react("😖");
                }
                drop(g);
                let _ = ctx.react("❌");
                return ctx.reply("Nu, todavía no te toca... estoy pensando");
            }
        }

        let jugada = {
            let mut g = juego.lock().unwrap();
            g.play(row, col)
        };
        if !jugada {
            let _ = ctx.react("🚫");
            return ctx.reply("Ahí no se puede, ya está ocupado...");
        }

        let winner = juego.lock().unwrap().winner();
        if !winner.is_empty() {
            let _ = ctx.react("✅");
            self.finish(ctx, juego, &winner);
            return Ok(());
        }

        {
            let mut g = juego.lock().unwrap();
            g.switch_turn();
        }
        let (texto, msg_id, is_bot, turn, finished) = {
            let g = juego.lock().unwrap();
            (
                g.to_string(),
                g.msg_id.clone(),
                g.is_bot,
                g.turn.clone(),
                g.finished,
            )
        };
        self.editar(ctx, &msg_id, &texto);
        ctx.react("✅")?;

        if is_bot && !finished && turn == "O" {
            let games = self.games.clone();
            let game = juego.clone();
            let chat_id = ctx.chat_jid().to_string();
            let rng = self.rng.clone();
            let ctx = ctx.clone();
            let delay = self.bot_delay;
            thread::spawn(move || {
                thread::sleep(delay);
                let actual = games.lock().unwrap().get(&chat_id).cloned();
                let Some(actual) = actual else { return };
                if !Arc::ptr_eq(&actual, &game) {
                    return;
                }
                {
                    let mut g = actual.lock().unwrap();
                    if g.turn != "O" || g.finished {
                        return;
                    }
                    g.make_bot_move(&*rng);
                }
                let winner = actual.lock().unwrap().winner();
                if !winner.is_empty() {
                    let ttt = Ttt::new();
                    ttt.finish(&ctx, &actual, &winner);
                    return;
                }
                let (texto, msg_id) = {
                    let mut g = actual.lock().unwrap();
                    g.switch_turn();
                    (g.to_string(), g.msg_id.clone())
                };
                if !msg_id.is_empty() {
                    let _ = ctx.edit(&msg_id, &texto);
                } else {
                    let _ = ctx.send_text(&texto);
                }
            });
        }
        Ok(())
    }
}

impl Default for Ttt {
    fn default() -> Self {
        Self::new()
    }
}

/// Coordenada `a1`/`1a` (con espacios opcionales) → (fila, columna).
pub fn coord(texto: &str) -> Option<(usize, usize)> {
    let limpio: Vec<char> = texto
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if limpio.len() != 2 {
        return None;
    }
    let col = |c: char| match c {
        'a' => Some(0),
        'b' => Some(1),
        'c' => Some(2),
        _ => None,
    };
    let row = |c: char| match c {
        '1' => Some(0),
        '2' => Some(1),
        '3' => Some(2),
        _ => None,
    };
    if let (Some(col), Some(row)) = (col(limpio[0]), row(limpio[1])) {
        return Some((row, col));
    }
    if let (Some(row), Some(col)) = (row(limpio[0]), col(limpio[1])) {
        return Some((row, col));
    }
    None
}

fn bot_literal(cuerpo: &str) -> bool {
    let mut start = 0;
    while let Some(idx) = cuerpo[start..].find("@bot") {
        let pos = start + idx;
        let antes_ok = pos == 0
            || cuerpo[..pos]
                .chars()
                .last()
                .map(|c| c.is_whitespace())
                .unwrap_or(false);
        let despues = &cuerpo[pos + 4..];
        let despues_ok = despues.is_empty()
            || despues
                .chars()
                .next()
                .map(|c| c.is_whitespace() || c.is_ascii_punctuation())
                .unwrap_or(false);
        if antes_ok && despues_ok {
            return true;
        }
        start = pos + 4;
    }
    false
}

/// Acepta menciones reales, el número escrito a mano y el literal `@bot`.
pub fn menciona_bot(
    parts: &[String],
    raw_text: &str,
    mencionados: &[String],
    bot_nums: &[String],
) -> bool {
    for jid in mencionados {
        let user = jid.split('@').next().unwrap_or("");
        if bot_nums.contains(&user.to_string()) {
            return true;
        }
    }
    let cuerpo = raw_text.to_lowercase();
    for num in bot_nums {
        if !num.is_empty() && cuerpo.contains(&format!("@{num}")) {
            return true;
        }
    }
    if bot_literal(&cuerpo) {
        return true;
    }
    for part in parts {
        if part
            .trim_matches(|c: char| ".,!?¿¡:;".contains(c))
            .eq_ignore_ascii_case("@bot")
        {
            return true;
        }
    }
    false
}

fn difficulty(part: &str) -> Option<&'static str> {
    Some(match part {
        "facil" | "1" | "easy" => "facil",
        "medio" | "2" => "medio",
        "dificil" | "3" | "hard" => "dificil",
        _ => return None,
    })
}

impl Addon for Ttt {
    fn commands(&self) -> Vec<String> {
        vec!["ttt".into()]
    }

    fn handle(&self, ctx: &Context) -> Result<()> {
        let Some(message) = &ctx.message else {
            return Ok(());
        };
        let chat_id = ctx.chat_jid().to_string();
        let sender = ctx.sender_jid().to_string();
        let mut sender_name = message.info.push_name.clone();
        if sender_name.is_empty() {
            sender_name = ctx.sender_jid().user;
        }

        let existente = whatsbot_core::lock(&self.games).get(&chat_id).cloned();
        if let Some(juego) = existente {
            let as_coord = ctx.args.join(" ").to_lowercase();
            if let Some(coord) = coord(&as_coord) {
                return self.handle_move(ctx, &juego, coord);
            }
            return ctx.reply("⚠️ Ya estamos jugando... dime una coordenada (ej: a1) 💕");
        }

        let mut p1 = sender.clone();
        let mut p2 = String::new();
        let mut is_bot = false;
        let mut dificultad = "medio".to_string();
        let player_x_name = sender_name.clone();
        let mut player_o_name = String::new();

        let parts: Vec<String> = ctx.args.iter().map(|a| a.to_lowercase()).collect();
        let mencionados = ctx
            .context_info()
            .map(|ci| ci.mentioned_jid.clone())
            .unwrap_or_default();
        let bot_nums = (self.bots)(ctx);
        let bot_mencionado = menciona_bot(&parts, &ctx.raw_text, &mencionados, &bot_nums);

        if bot_mencionado {
            p2 = "BOT".to_string();
            is_bot = true;
            player_o_name = "Bot".to_string();
            for part in &parts {
                if let Some(value) = difficulty(part) {
                    dificultad = value.to_string();
                    break;
                }
            }
        } else if !mencionados.is_empty() {
            p2 = mencionados[0].clone();
            if p2 == p1 {
                return ctx.reply("Eh? no puedes jugar solito 😿");
            }
            player_o_name = p2.split('@').next().unwrap_or(&p2).to_string();
        } else {
            let mut waiting = whatsbot_core::lock(&self.waiting);
            let emparejado = match waiting.as_ref() {
                Some(w) if w.chat == chat_id && w.id != p1 => {
                    p2 = p1.clone();
                    p1 = w.id.clone();
                    player_o_name = p2.split('@').next().unwrap_or(&p2).to_string();
                    true
                }
                _ => false,
            };
            if emparejado {
                *waiting = None;
            } else {
                *waiting = Some(Espera {
                    id: p1.clone(),
                    chat: chat_id.clone(),
                });
                drop(waiting);
                return ctx.reply(
                    "Buscando a alguien que quiera jugar... 🐢\n\nO si quieres juego yo: .ttt @bot [facil(1)|medio(2)|dificil(3)]",
                );
            }
        }

        let juego = Arc::new(Mutex::new(Juego {
            chat_id: chat_id.clone(),
            player_x: p1,
            player_o: p2,
            player_x_name,
            player_o_name,
            is_bot,
            difficulty: dificultad.clone(),
            board: Default::default(),
            turn: "X".to_string(),
            msg_id: String::new(),
            finished: false,
        }));

        // Timeout de partida.
        {
            let juegos = self.games.clone();
            let juego_timer = juego.clone();
            let chat_timer = chat_id.clone();
            let ctx_timer = ctx.clone();
            let timeout = self.game_timeout;
            thread::spawn(move || {
                thread::sleep(timeout);
                let actual = juegos.lock().unwrap().get(&chat_timer).cloned();
                let Some(actual) = actual else { return };
                if !Arc::ptr_eq(&actual, &juego_timer) {
                    return;
                }
                juegos.lock().unwrap().remove(&chat_timer);
                let msg_id = actual.lock().unwrap().msg_id.clone();
                if !msg_id.is_empty() {
                    let _ = ctx_timer.edit(&msg_id, "Se acabó el tiempo, perdón 😿 se cancela.");
                } else {
                    let _ = ctx_timer.send_text("Se acabó el tiempo, perdón 😿 se cancela.");
                }
            });
        }

        let texto = juego.lock().unwrap().to_string();
        let msg_id = if ctx.send_hook.is_some() {
            let _ = ctx.send_text(&texto);
            String::new()
        } else if ctx.transport.is_some() {
            ctx.send_text_id(&texto).unwrap_or_default()
        } else {
            String::new()
        };
        juego.lock().unwrap().msg_id = msg_id;

        whatsbot_core::lock(&self.games).insert(chat_id, juego);

        if is_bot {
            return ctx.reply(&format!(
                "Sii, jugaré contigo 🫡\nDificultad: {dificultad}\n\n¡Haré mi mejor esfuerzo!"
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Capture;
    use whatsbot_core::Jid;
    use whatsbot_core::message::{MessageInfo, ReceivedMessage};

    fn juego_vacio() -> Juego {
        Juego {
            player_x_name: "Ana".into(),
            player_o_name: "Luis".into(),
            turn: "X".into(),
            ..Default::default()
        }
    }

    fn ctx_ttt(c: &Arc<Capture>, args: &[&str], texto: &str) -> Context {
        let mut ctx = c.ctx("ttt", args);
        ctx.raw_text = texto.into();
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ctx
    }

    #[test]
    fn ttt_commands() {
        assert_eq!(Ttt::new().commands(), vec!["ttt".to_string()]);
    }

    #[test]
    fn ttt_board_vacio() {
        let texto = juego_vacio().to_string();
        for want in [
            "Hora de jugar",
            "🅰️",
            "❌ Ana",
            "⭕ Luis",
            "Le toca a: Ana",
            "coordenada",
        ] {
            assert!(texto.contains(want), "tablero sin {want:?}:\n{texto}");
        }
    }

    #[test]
    fn ttt_play_y_turnos() {
        let mut g = Juego {
            turn: "X".into(),
            ..Default::default()
        };
        assert!(g.play(0, 0));
        assert!(!g.play(0, 0));
        assert_eq!(g.board[0][0], "X");
        g.switch_turn();
        assert_eq!(g.turn, "O");
    }

    #[test]
    fn ttt_winner() {
        let con = |filas: [[&str; 3]; 3]| Juego {
            board: filas.map(|fila| fila.map(str::to_string)),
            ..Default::default()
        };
        assert_eq!(
            con([["X", "X", "X"], ["", "", ""], ["", "", ""]]).winner(),
            "X"
        );
        assert_eq!(
            con([["O", "", ""], ["O", "", ""], ["O", "", ""]]).winner(),
            "O"
        );
        assert_eq!(
            con([["X", "", "O"], ["", "X", ""], ["O", "", "X"]]).winner(),
            "X"
        );
        assert_eq!(
            con([["X", "O", "X"], ["X", "O", "O"], ["O", "X", "X"]]).winner(),
            "draw"
        );
    }

    #[test]
    fn ttt_bot_moves() {
        for dificultad in ["facil", "medio", "dificil"] {
            let mut g = Juego {
                difficulty: dificultad.into(),
                turn: "O".into(),
                ..Default::default()
            };
            g.make_bot_move(&|n| if n == 0 { 0 } else { n - 1 });
            let movidas = g
                .board
                .iter()
                .flatten()
                .filter(|celda| *celda == "O")
                .count();
            assert_eq!(movidas, 1, "dificultad {dificultad}");
        }
    }

    #[test]
    fn ttt_coord_regex() {
        for valida in ["a1", "b3", "1a", "3 c"] {
            assert!(coord(valida).is_some(), "{valida:?} debía ser válida");
        }
        for invalida in ["d1", "a4", "a", ""] {
            assert!(coord(invalida).is_none(), "{invalida:?} debía ser inválida");
        }
    }

    #[test]
    fn ttt_handle_crea_partida() {
        let ttt = Ttt::with_rng(|_| 0).with_bots(|_| vec!["584999999999".to_string()]);
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_ttt(&c, &["@584999999999", "facil"], "ttt @584999999999 facil");
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: whatsbot_core::Message::text("ttt @584999999999 facil"),
        }));
        ttt.handle(&ctx).unwrap();

        let juegos = ttt.games.lock().unwrap();
        let juego = juegos.get("1205@g.us").expect("no se creó la partida");
        let g = juego.lock().unwrap();
        assert!(g.is_bot);
        assert_eq!(g.difficulty, "facil");
        let tablero = c.texts().join("\n");
        assert!(tablero.contains("Hora de jugar"), "tablero={tablero:?}");
    }

    #[test]
    fn ttt_handle_movimiento() {
        let ttt = Ttt::with_rng(|_| 0);
        let juego = Arc::new(Mutex::new(Juego {
            chat_id: "1205@g.us".into(),
            player_x: "58412345678@s.whatsapp.net".into(),
            player_o: "584999999999@s.whatsapp.net".into(),
            player_x_name: "Ana".into(),
            player_o_name: "Luis".into(),
            turn: "X".into(),
            ..Default::default()
        }));
        ttt.games
            .lock()
            .unwrap()
            .insert("1205@g.us".to_string(), juego.clone());

        let c = Arc::new(Capture::default());
        ttt.handle(&ctx_ttt(&c, &["a1"], "ttt a1")).unwrap();
        let g = juego.lock().unwrap();
        assert_eq!(g.board[0][0], "X");
        assert_eq!(g.turn, "O");
        drop(g);
        ttt.games.lock().unwrap().remove("1205@g.us");
    }

    #[test]
    fn ttt_menciona_bot_literal() {
        let casos: Vec<(Vec<&str>, &str, bool)> = vec![
            (vec!["@bot"], "!ttt @bot", true),
            (vec!["@BOT", "facil"], "!ttt @BOT facil", true),
            (vec!["@bot,"], "!ttt @bot, dificil", true),
            (vec!["ana"], "!ttt ana", false),
        ];
        for (parts, raw, want) in casos {
            let parts: Vec<String> = parts.iter().map(|s| s.to_string()).collect();
            assert_eq!(
                menciona_bot(&parts, raw, &[], &[]),
                want,
                "parts={parts:?} raw={raw:?}"
            );
        }
    }

    #[test]
    fn ttt_handle_bot_literal() {
        let ttt = Ttt::with_rng(|_| 0).with_bots(|_| vec!["584000000000".to_string()]);
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_ttt(&c, &["@bot", "dificil"], "!ttt @bot dificil");
        ctx.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("58412345678", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            message: whatsbot_core::Message::text("!ttt @bot dificil"),
        }));
        ttt.handle(&ctx).unwrap();

        let juegos = ttt.games.lock().unwrap();
        let juego = juegos
            .get("1205@g.us")
            .expect("no se creó la partida con @bot literal");
        let g = juego.lock().unwrap();
        assert!(g.is_bot);
        assert_eq!(g.difficulty, "dificil");
    }

    #[test]
    fn ttt_display_ramas() {
        let g = Juego {
            board: [
                ["X".into(), "O".into(), String::new()],
                Default::default(),
                Default::default(),
            ],
            player_x_name: "Ana".into(),
            is_bot: true,
            turn: "O".into(),
            ..Default::default()
        };
        let texto = g.to_string();
        assert!(texto.contains("❌"), "{texto}");
        assert!(texto.contains("⭕"), "{texto}");
        assert!(texto.contains("⬛"), "{texto}");
        assert!(texto.contains("Yo (Bot)"), "{texto}");

        let terminado = Juego {
            finished: true,
            ..Default::default()
        };
        assert!(terminado.to_string().contains("Ya se terminó"));
    }

    #[test]
    fn ttt_eval_moves_y_dificultades() {
        let g = Juego {
            board: [
                ["X".into(), String::new(), "O".into()],
                [String::new(), "X".into(), String::new()],
                [String::new(), String::new(), String::new()],
            ],
            turn: "O".into(),
            ..Default::default()
        };
        // Centro y esquina para X: puntuación negativa.
        assert!(g.evaluate_board() < 0);
        assert_eq!(g.available_moves().len(), 6);

        // easy_move elige según el rng.
        assert_eq!(g.easy_move(&|_| 0), g.available_moves()[0]);

        // medium_move: rng bajo entra en la rama "inteligente".
        let mut g = Juego {
            turn: "O".into(),
            ..Default::default()
        };
        let _ = g.medium_move(&|n| if n == 0 { 0 } else { n - 1 });
        // rng alto: rama de casillas preferidas.
        let mut g = Juego {
            turn: "O".into(),
            ..Default::default()
        };
        let _ = g.medium_move(&|n| if n == 100 { 99 } else { n - 1 });
        // hard_move no entra en bucle infinito.
        let mut g = Juego {
            turn: "O".into(),
            ..Default::default()
        };
        let _ = g.hard_move();

        assert_eq!(difficulty("imposible"), None);
        assert_eq!(difficulty("hard"), Some("dificil"));
        assert_eq!(difficulty("2"), Some("medio"));
    }

    #[test]
    fn ttt_rng_real_y_editar() {
        let ttt = Ttt::new();
        assert_eq!((ttt.rng)(0), 0);
        assert!((ttt.rng)(10) < 10);
        let _ = Ttt::default().commands();

        let c = Arc::new(Capture::default());
        let ctx = ctx_ttt(&c, &[], "ttt");
        ttt.editar(&ctx, "", "texto nuevo");
        assert_eq!(c.texts(), vec!["texto nuevo".to_string()]);
        ttt.editar(&ctx, "ID", "editado"); // sin transporte ni hook: se ignora
    }

    #[test]
    fn ttt_finish_resultados() {
        let ttt = Ttt::with_rng(|_| 0);
        let c = Arc::new(Capture::default());
        let ctx = ctx_ttt(&c, &[], "ttt");

        for (resultado, want) in [("draw", "empate"), ("O", "Ganó Luis"), ("X", "Ganó Ana")] {
            let juego = Arc::new(Mutex::new(Juego {
                chat_id: "1205@g.us".into(),
                player_x_name: "Ana".into(),
                player_o_name: "Luis".into(),
                ..Default::default()
            }));
            ttt.games
                .lock()
                .unwrap()
                .insert("1205@g.us".into(), juego.clone());
            ttt.finish(&ctx, &juego, resultado);
            assert!(ttt.games.lock().unwrap().get("1205@g.us").is_none());
            let texto = c.texts().last().unwrap().clone();
            assert!(texto.contains(want), "resultado={resultado} texto={texto}");
        }

        // Con bot: gana el bot y gana el jugador.
        for (resultado, want) in [("O", "Gané"), ("X", "Me ganaste")] {
            let juego = Arc::new(Mutex::new(Juego {
                chat_id: "bot@g.us".into(),
                is_bot: true,
                player_o_name: "Bot".into(),
                ..Default::default()
            }));
            ttt.games
                .lock()
                .unwrap()
                .insert("bot@g.us".into(), juego.clone());
            ttt.finish(&ctx, &juego, resultado);
            assert!(c.texts().last().unwrap().contains(want), "{:?}", c.texts());
        }
    }

    #[test]
    fn ttt_handle_movimiento_bordes() {
        let ttt = Ttt::with_rng(|_| 0);
        let c = Arc::new(Capture::default());

        // Sin mensaje.
        ttt.handle(&c.ctx("ttt", &[])).unwrap();

        // Partida existente sin coordenada.
        let juego = Arc::new(Mutex::new(Juego {
            chat_id: "1205@g.us".into(),
            ..Default::default()
        }));
        ttt.games
            .lock()
            .unwrap()
            .insert("1205@g.us".into(), juego.clone());
        ttt.handle(&ctx_ttt(&c, &["hola"], "ttt hola")).unwrap();
        assert!(c.texts().last().unwrap().contains("Ya estamos jugando"));

        // No es tu turno.
        {
            let mut g = juego.lock().unwrap();
            g.player_x = "otro@s.whatsapp.net".into();
            g.turn = "X".into();
        }
        ttt.handle(&ctx_ttt(&c, &["a1"], "ttt a1")).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("❌"));

        // Turno del bot: no se puede mover por él.
        {
            let mut g = juego.lock().unwrap();
            g.is_bot = true;
            g.turn = "O".into();
        }
        ttt.handle(&ctx_ttt(&c, &["a1"], "ttt a1")).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("😖"));

        // Casilla ocupada.
        {
            let mut g = juego.lock().unwrap();
            g.is_bot = false;
            g.turn = "X".into();
            g.player_x = "58412345678@s.whatsapp.net".into();
            g.board[0][0] = "X".into();
        }
        ttt.handle(&ctx_ttt(&c, &["a1"], "ttt a1")).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("🚫"));

        // Jugada ganadora.
        {
            let mut g = juego.lock().unwrap();
            g.board[0][1] = "X".into();
            g.board[0][2] = String::new();
        }
        ttt.handle(&ctx_ttt(&c, &["c1"], "ttt c1")).unwrap();
        assert_eq!(c.reactions().last().map(String::as_str), Some("✅"));
        assert!(ttt.games.lock().unwrap().get("1205@g.us").is_none());
    }

    #[test]
    fn ttt_handle_bot_mueve_en_hilo() {
        let mut ttt = Ttt::with_rng(|_| 0);
        ttt.bot_delay = Duration::from_millis(10);
        let c = Arc::new(Capture::default());
        let juego = Arc::new(Mutex::new(Juego {
            chat_id: "1205@g.us".into(),
            player_x: "58412345678@s.whatsapp.net".into(),
            player_o: "BOT".into(),
            player_x_name: "Ana".into(),
            player_o_name: "Bot".into(),
            is_bot: true,
            difficulty: "facil".into(),
            turn: "X".into(),
            ..Default::default()
        }));
        ttt.games
            .lock()
            .unwrap()
            .insert("1205@g.us".into(), juego.clone());
        ttt.handle(&ctx_ttt(&c, &["a1"], "ttt a1")).unwrap();
        let limite = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < limite
            && juego
                .lock()
                .unwrap()
                .board
                .iter()
                .flatten()
                .all(|c| *c != "O")
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let g = juego.lock().unwrap();
        assert_eq!(
            g.board.iter().flatten().filter(|c| *c == "O").count(),
            1,
            "el bot debía mover"
        );
        assert_eq!(g.turn, "X");
    }

    #[test]
    fn ttt_handle_empareja_jugadores() {
        let ttt = Ttt::with_rng(|_| 0);
        let c = Arc::new(Capture::default());
        ttt.handle(&ctx_ttt(&c, &[], "ttt")).unwrap();
        assert!(c.texts().last().unwrap().contains("Buscando"));

        let mut ctx2 = ctx_ttt(&c, &[], "ttt");
        ctx2.message = Some(Arc::new(ReceivedMessage {
            info: MessageInfo {
                chat: Jid::new("1205", whatsbot_core::jid::GROUP_SERVER),
                sender: Jid::new("58499999999", whatsbot_core::jid::DEFAULT_USER_SERVER),
                ..Default::default()
            },
            ..Default::default()
        }));
        ttt.handle(&ctx2).unwrap();
        let juegos = ttt.games.lock().unwrap();
        let g = juegos.get("1205@g.us").unwrap().lock().unwrap();
        assert_eq!(g.player_x, "58412345678@s.whatsapp.net");
        assert_eq!(g.player_o, "58499999999@s.whatsapp.net");
    }

    #[test]
    fn ttt_timeout_cancela() {
        let mut ttt = Ttt::with_rng(|_| 0).with_bots(|_| vec!["584000000000".to_string()]);
        ttt.game_timeout = Duration::from_millis(20);

        // Con transporte: el mensaje tiene id y se edita al cancelar.
        let c = Arc::new(Capture::default());
        let mut ctx = ctx_ttt(&c, &["@bot"], "ttt @bot");
        ctx.transport = Some(Arc::new(crate::testutil::RecordingTransport::new(None)));
        ttt.handle(&ctx).unwrap();
        assert!(ttt.games.lock().unwrap().contains_key("1205@g.us"));
        let limite = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < limite
            && ttt.games.lock().unwrap().contains_key("1205@g.us")
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!ttt.games.lock().unwrap().contains_key("1205@g.us"));

        // Sin transporte: se envía el aviso como texto.
        let c = Arc::new(Capture::default());
        ttt.handle(&ctx_ttt(&c, &["@bot"], "ttt @bot")).unwrap();
        let limite = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < limite
            && !c.texts().iter().any(|t| t.contains("Se acabó el tiempo"))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            c.texts().iter().any(|t| t.contains("Se acabó el tiempo")),
            "{:?}",
            c.texts()
        );
    }

    #[test]
    fn ttt_bot_literal_y_menciones() {
        assert!(!bot_literal("x@bot"));
        assert!(!bot_literal("@botx"));
        assert!(bot_literal("x@bot @bot"));

        assert!(menciona_bot(
            &[],
            "",
            &["584999999999@s.whatsapp.net".into()],
            &["584999999999".into()]
        ));
        assert!(!menciona_bot(
            &[],
            "",
            &["1@s.whatsapp.net".into()],
            &["584999999999".into()]
        ));
        assert!(menciona_bot(
            &[],
            "hola @584999999999",
            &[],
            &["584999999999".into()]
        ));
        assert!(!menciona_bot(&[], "", &[], &[]));
    }
}
