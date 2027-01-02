//! Play state: Join Game, the chunks around the player, movement and Keep-Alive, chat
//! and commands. One task per player. It reads packets and streams chunks; what a
//! player does to the world and to others goes to the hub in [`crate::players`].

use crate::config;
use crate::login::LoginSettings;
use crate::mechanics::survival;
use crate::net::buf::Body;
use crate::net::compression::Prebuilt;
use crate::net::conn::Conn;
use crate::net::game::{self, Action};
use crate::net::login::Profile;
use crate::net::nbt;
use crate::net::packets::split_id;
use crate::net::play::{self as pkt, GameMode, JoinGame, Move, Pose, Serverbound};
use crate::net::versions::{self, Version};
use crate::players::{MSG_SLOW, Membership};
use crate::text;
use crate::world::{ChunkPos, Encoded, Maker, SEA_LEVEL, World};
use bytes::Bytes;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Flush the send buffer once this much is queued while streaming chunks, so a
/// join does not grow the buffer to the size of every chunk at once.
const FLUSH_AT: usize = 8 * 1024;

/// Missing chunks that are made before it is their turn.
const AHEAD: usize = 64;
/// How far around someone who arrives chunks are sent before they can do anything.
const FIRST: i32 = 3;

/// Chunks this much further than the view distance stay with the client, so walking
/// back and forth does not send them again. The client has room for a ring of 3, and
/// ignores a request to forget a chunk outside of that: with 2, one that is left behind
/// by a step is still inside.
pub const KEPT_RING: i32 = 2;

/// How long a kicked client gets to receive the reason.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

const MSG_TIMEOUT: &str = "Timed out";
const MSG_INVALID_MOVE: &str = "Invalid move player packet received";
const MSG_ILLEGAL_CHAT: &str = "Illegal characters in chat";
const MSG_SPAM: &str = "Kicked for spamming";

/// Chat lines and commands a player can send at once; one more is allowed per second.
const CHAT_BURST: f32 = 10.0;
/// Lines dropped in a row for being too fast before the player is kicked.
const CHAT_STRIKES: u32 = 20;

/// Name, words that can follow, explanation.
const COMMANDS: [(&str, &[&str], &str); 4] = [
    ("help", &[], "show this list"),
    ("list", &[], "show who is online"),
    ("ping", &[], "show your connection's delay"),
    // For operators only: last, so the others are the ones before it.
    (
        "gamemode",
        &["survival", "creative", "adventure", "spectator"],
        "change your game mode, or that of the player named after it",
    ),
];

/// The commands a player can use.
pub fn commands(
    operator: bool,
) -> &'static [(&'static str, &'static [&'static str], &'static str)] {
    &COMMANDS[..COMMANDS.len() - !operator as usize]
}

pub struct PlaySettings {
    pub view_distance: i32,
    game_mode: GameMode,
    keep_alive_interval: Duration,
    keep_alive_timeout: Duration,
    pub max_players: i32,
    /// Per Play protocol, built on the first join with it.
    tags: [OnceLock<Prebuilt>; versions::COUNT],
}

impl PlaySettings {
    pub fn new(world: &config::World, max_players: i32) -> Self {
        Self {
            view_distance: world.view_distance(),
            game_mode: match world.game_mode {
                config::GameMode::Survival => GameMode::Survival,
                config::GameMode::Creative => GameMode::Creative,
                config::GameMode::Adventure => GameMode::Adventure,
                config::GameMode::Spectator => GameMode::Spectator,
            },
            keep_alive_interval: Duration::from_millis(world.keep_alive_interval_ms.max(1000)),
            keep_alive_timeout: Duration::from_millis(world.keep_alive_timeout_ms.max(2000)),
            max_players,
            tags: Default::default(),
        }
    }

    /// Update Tags (Configuration) for this protocol; its packet id goes in the head.
    pub fn tags(&self, v: &Version) -> &Prebuilt {
        self.tags[v.index()].get_or_init(|| Prebuilt::new(v.data.tags.to_vec()))
    }

    #[cfg(test)]
    pub fn for_tests(view_distance: i32, keep_alive_interval: Duration) -> Self {
        Self {
            view_distance,
            game_mode: GameMode::Creative,
            keep_alive_interval,
            keep_alive_timeout: keep_alive_interval * 3,
            max_players: 20,
            tags: Default::default(),
        }
    }

    #[cfg(test)]
    pub fn set_game_mode(&mut self, mode: GameMode) {
        self.game_mode = mode;
    }
}

fn chunk_of(x: f64) -> i32 {
    (x / 16.0).floor() as i32
}

fn invalid(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// The player's state as last reported by the client.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Player {
    pub pos: [f64; 3],
    pub rot: [f32; 2],
    pub on_ground: bool,
}

impl Player {
    fn at(pos: [f64; 3]) -> Self {
        Self {
            pos,
            rot: [0.0, 0.0],
            on_ground: true,
        }
    }

    pub fn apply(&mut self, m: &Move) {
        if let Some(p) = m.pos {
            self.pos = p;
        }
        if let Some(r) = m.rot {
            // Yaw is unbounded on the wire; keep it in [-180, 180). Pitch is clamped
            // to straight up/down like the vanilla server does.
            self.rot = [wrap_degrees(r[0]), r[1].clamp(-90.0, 90.0)];
        }
        self.on_ground = m.on_ground;
    }

    pub fn chunk(&self) -> (i32, i32) {
        (chunk_of(self.pos[0]), chunk_of(self.pos[2]))
    }

    fn pose(&self) -> Pose {
        Pose {
            pos: pkt::to_fixed(self.pos),
            yaw: pkt::angle(self.rot[0]),
            pitch: pkt::angle(self.rot[1]),
            on_ground: self.on_ground,
        }
    }
}

fn wrap_degrees(a: f32) -> f32 {
    let w = (a + 180.0).rem_euclid(360.0) - 180.0;
    if w.is_finite() { w } else { 0.0 }
}

/// An error that ends the session with a message on the player's screen.
#[derive(Debug)]
struct Kick(Cow<'static, str>);

impl std::fmt::Display for Kick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Kick {}

fn kick(reason: impl Into<Cow<'static, str>>) -> io::Error {
    io::Error::other(Kick(reason.into()))
}

/// Slows down players who send chat lines too fast.
struct ChatLimit {
    tokens: f32,
    last: Instant,
    strikes: u32,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Allow,
    /// Dropped; the first one in a row deserves an explanation.
    Drop {
        first: bool,
    },
    Kick,
}

impl ChatLimit {
    fn new(now: Instant) -> Self {
        Self {
            tokens: CHAT_BURST,
            last: now,
            strikes: 0,
        }
    }

    fn check(&mut self, now: Instant) -> Verdict {
        let refill = now.duration_since(self.last).as_secs_f32();
        self.tokens = (self.tokens + refill).min(CHAT_BURST);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            self.strikes = 0;
            return Verdict::Allow;
        }
        self.strikes += 1;
        if self.strikes > CHAT_STRIKES {
            return Verdict::Kick;
        }
        Verdict::Drop {
            first: self.strikes == 1,
        }
    }
}

/// The message with outer and repeated spaces removed, `None` if nothing is left.
/// `Err` for characters no vanilla client sends: control characters and the
/// formatting sign.
fn clean_chat(message: &str) -> Result<Option<String>, ()> {
    if message
        .chars()
        .any(|c| c < ' ' || c == '\x7f' || c == '\u{a7}')
    {
        return Err(());
    }
    let mut out = String::with_capacity(message.len());
    for word in message.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    Ok((!out.is_empty()).then_some(out))
}

struct Session<'a> {
    conn: Conn,
    body: Body,
    v: &'static Version,
    s: &'a PlaySettings,
    world: Arc<World>,
    maker: Arc<Maker>,
    /// Set once the player is in the world with the others.
    member: Option<Membership>,
    /// The last teleport, and the one the client has not confirmed yet.
    teleports: i32,
    teleport: Option<i32>,
    /// Chunks in view that the client does not have yet, nearest first.
    missing: VecDeque<ChunkPos>,
    /// Chunks the client still has outside of the view: see [`KEPT_RING`].
    kept: Vec<ChunkPos>,
}

impl Session<'_> {
    /// Sends what is queued. A client that does not read within the Keep-Alive
    /// timeout, or lets its outbox fill up meanwhile, is kicked.
    async fn flush(&mut self) -> io::Result<()> {
        let closed = async {
            match &self.member {
                Some(m) => m.outbox.wait_closed().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            r = self.conn.flush() => r,
            reason = closed => Err(kick(reason)),
            () = tokio::time::sleep(self.s.keep_alive_timeout) => Err(kick(MSG_SLOW)),
        }
    }

    /// Sends everything the hub queued for this player. `batch` is only a buffer.
    async fn send_outbox(&mut self, batch: &mut VecDeque<Bytes>) -> io::Result<()> {
        if let Some(m) = &self.member {
            if let Some(reason) = m.outbox.closed() {
                return Err(kick(reason));
            }
            m.outbox.take(batch);
        }
        while let Some(frame) = batch.pop_front() {
            self.conn.queue_framed(&frame);
            if self.conn.pending() >= FLUSH_AT {
                self.flush().await?;
            }
        }
        self.flush().await
    }

    /// Queues a chat line only this player sees.
    fn tell(&mut self, text: &Value) {
        let mut line = Vec::new();
        nbt::write_text(text, &mut line);
        pkt::system_chat(&mut self.body, self.v, &line);
        self.conn.queue(self.body.as_bytes());
    }

    /// A chat message or a command, both under the same rate limit.
    async fn say(&mut self, line: String, command: bool, limit: &mut ChatLimit) -> io::Result<()> {
        let Ok(line) = clean_chat(&line) else {
            return Err(kick(MSG_ILLEGAL_CHAT));
        };
        let (Some(line), Some(m)) = (line, &self.member) else {
            return Ok(());
        };
        match limit.check(Instant::now()) {
            Verdict::Kick => return Err(kick(MSG_SPAM)),
            Verdict::Drop { first: false } => return Ok(()),
            Verdict::Drop { first: true } => self.tell(
                &json!({"text": "You are sending messages too fast. Wait a moment.", "color": "red"}),
            ),
            Verdict::Allow if !command => m.chat(line),
            Verdict::Allow => match line.split(' ').next().unwrap_or_default() {
                "list" => m.list(),
                "ping" => {
                    let text = match m.latency.load(Ordering::Relaxed) {
                        0 => "Pong! Your delay has not been measured yet.".to_owned(),
                        ms => format!("Pong! Your delay is {ms} ms."),
                    };
                    self.tell(&json!(text));
                }
                "help" => {
                    for (name, _, what) in commands(m.is_operator()) {
                        self.tell(&json!(format!("/{name}: {what}")));
                    }
                }
                "gamemode" if m.is_operator() => {
                    let mut words = line.split(' ').skip(1);
                    let mode = words.next().and_then(GameMode::by_name);
                    match (mode, words.next(), words.next()) {
                        (Some(mode), target, None) => {
                            m.game_mode_command(mode, target.map(str::to_owned));
                        }
                        _ => self.tell(&json!({
                            "text": "Usage: /gamemode survival|creative|adventure|spectator [player]",
                            "color": "red"
                        })),
                    }
                }
                _ => self.tell(
                    &json!({"text": "Unknown command. Type /help for a list.", "color": "red"}),
                ),
            },
        }
        self.flush().await
    }

    /// Queues a chunk's packet. While it is being made, what the others do goes out.
    async fn queue_chunk(&mut self, at: ChunkPos, batch: &mut VecDeque<Bytes>) -> io::Result<()> {
        // Asked again each time: a block may have changed while the packet was made.
        while !self.queue_ready(at) {
            let done = self.maker.request(self.v, at);
            loop {
                let outbox = async {
                    match &self.member {
                        Some(m) => m.outbox.wait().await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    _ = done.acquire() => break,
                    () = outbox => self.send_outbox(batch).await?,
                }
            }
        }
        Ok(())
    }

    fn queue_ready(&mut self, at: ChunkPos) -> bool {
        match self.world.ready(self.v, at) {
            Some(Encoded::Shared(c)) => {
                let (head, n) = c.head(at);
                self.conn.queue_prebuilt(&head[..n], c.body());
            }
            Some(Encoded::Framed(f)) => self.conn.queue_framed(&f),
            None => return false,
        }
        true
    }

    /// Puts the player somewhere; their movement is ignored until they confirm.
    fn teleport(&mut self, player: &Player) {
        self.teleports = self.teleports.wrapping_add(1);
        self.teleport = Some(self.teleports);
        let [yaw, pitch] = player.rot;
        pkt::player_position(
            &mut self.body,
            self.v,
            self.teleports,
            player.pos,
            yaw,
            pitch,
        );
        self.conn.queue(self.body.as_bytes());
    }

    /// Moves the view to the square around `center` from the one around `old`, if there
    /// was one: forgets the chunks that are too far away now and puts the ones the client
    /// does not have on the list.
    fn look_at(&mut self, old: Option<ChunkPos>, center: ChunkPos) {
        let r = self.s.view_distance;
        let away = |c: ChunkPos, (x, z): ChunkPos| (x - c.0).abs().max((z - c.1).abs());
        let inside = |c: ChunkPos, at: ChunkPos| away(c, at) <= r;

        pkt::chunk_center(&mut self.body, self.v, center.0, center.1);
        self.conn.queue(self.body.as_bytes());
        let square = |c: ChunkPos| {
            (c.0 - r..=c.0 + r).flat_map(move |x| (c.1 - r..=c.1 + r).map(move |z| (x, z)))
        };
        let mut kept = std::mem::take(&mut self.kept);
        if let Some(old) = old {
            let left = square(old).filter(|at| !inside(center, *at));
            // The client never got the ones that are still missing.
            kept.extend(left.filter(|at| !self.missing.contains(at)));
            kept.retain(|&(x, z)| {
                let near = away(center, (x, z)) <= r + KEPT_RING;
                if !near {
                    pkt::forget_chunk(&mut self.body, self.v, x, z);
                    self.conn.queue(self.body.as_bytes());
                }
                near
            });
        } else {
            self.missing.clear();
            kept.clear();
        }

        self.missing.retain(|at| inside(center, *at));
        let new =
            square(center).filter(|at| !old.is_some_and(|o| inside(o, *at)) && !kept.contains(at));
        self.missing.extend(new);
        kept.retain(|at| !inside(center, *at));
        self.kept = kept;
        // Rings of growing distance: the player's own chunk first.
        let missing = self.missing.make_contiguous();
        missing.sort_by_key(|at| away(center, *at));
        for i in 0..AHEAD {
            self.prepare(i);
        }
    }

    /// Has the missing chunk with this number made. Not all at once: those made long
    /// before they are sent would be forgotten again, and made for nothing if the
    /// player goes elsewhere.
    fn prepare(&self, i: usize) {
        if let Some(&at) = self.missing.get(i)
            && self.world.ready(self.v, at).is_none()
        {
            self.maker.request(self.v, at);
        }
    }

    /// Takes the next missing chunk from the list, and has one more made.
    fn take_missing(&mut self) -> Option<ChunkPos> {
        let at = self.missing.pop_front()?;
        self.prepare(AHEAD - 1);
        Some(at)
    }

    /// Waits until the next missing chunk can be sent; forever if there is none.
    fn next_chunk(&self) -> impl Future<Output = ()> + use<> {
        let next = self.missing.front().map(|&at| {
            let ready = self.world.ready(self.v, at).is_some();
            (!ready).then(|| self.maker.request(self.v, at))
        });
        async move {
            match next {
                // Closed when the packet is made.
                Some(Some(done)) => drop(done.acquire().await),
                Some(None) => {}
                None => std::future::pending().await,
            }
        }
    }

    /// Sends the missing chunks that are ready, up to the first that is not.
    async fn send_chunks(&mut self, batch: &mut VecDeque<Bytes>) -> io::Result<()> {
        pkt::chunk_batch_start(&mut self.body, self.v);
        self.conn.queue(self.body.as_bytes());
        let mut sent = 0;
        while let Some(&at) = self.missing.front() {
            if !self.queue_ready(at) {
                break;
            }
            self.take_missing();
            sent += 1;
            if self.conn.pending() >= FLUSH_AT {
                // What the others do in the meantime must not pile up. A change to a
                // chunk not sent yet is part of it by the time it is queued.
                self.send_outbox(batch).await?;
            }
        }
        pkt::chunk_batch_finished(&mut self.body, self.v, sent);
        self.conn.queue(self.body.as_bytes());
        self.flush().await
    }

    /// Sends the chunks next to `center`, for someone who just got there. The others
    /// come while they already play.
    async fn stream_chunks(&mut self, center: ChunkPos) -> io::Result<()> {
        self.look_at(None, center);
        pkt::chunk_batch_start(&mut self.body, self.v);
        self.conn.queue(self.body.as_bytes());
        let (mut sent, mut batch) = (0, VecDeque::new());
        let near = |(x, z): &ChunkPos| (x - center.0).abs().max((z - center.1).abs()) <= FIRST;
        while self.missing.front().is_some_and(near)
            && let Some(at) = self.take_missing()
        {
            self.queue_chunk(at, &mut batch).await?;
            sent += 1;
            if self.conn.pending() >= FLUSH_AT {
                self.send_outbox(&mut batch).await?;
            }
        }
        pkt::chunk_batch_finished(&mut self.body, self.v, sent);
        self.conn.queue(self.body.as_bytes());
        self.flush().await
    }

    async fn disconnect(mut self, reason: &str) -> io::Result<()> {
        let mut nbt_reason = Vec::new();
        nbt::write_text(&text::to_component(reason), &mut nbt_reason);
        pkt::disconnect(&mut self.body, self.v, &nbt_reason);
        self.conn.queue(self.body.as_bytes());
        // A stalled client may never take the message.
        tokio::time::timeout(CLOSE_TIMEOUT, self.conn.close())
            .await
            .unwrap_or(Ok(()))
    }
}

/// Runs the Play state until the player leaves. `Ok` also covers kicks.
pub async fn run(
    conn: Conn,
    peer: SocketAddr,
    profile: Profile,
    v: &'static Version,
    settings: &LoginSettings,
) -> io::Result<()> {
    let s = &settings.play;
    let name = profile.name.clone();
    let mut ses = Session {
        conn,
        body: Body::with_capacity(256),
        v,
        s,
        world: settings.players.world.clone(),
        maker: settings.players.maker.clone(),
        member: None,
        teleports: 0,
        teleport: None,
        missing: VecDeque::new(),
        kept: Vec::new(),
    };
    let result = play(&mut ses, peer, profile, settings).await;
    // Off the player list at once, not after waiting for the client to hang up.
    drop(ses.member.take());
    match result {
        Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<Kick>()) {
            Some(Kick(reason)) => {
                tracing::info!("{name} was kicked: {reason}");
                ses.disconnect(reason).await
            }
            None => {
                tracing::info!("{name} lost connection: {e}");
                Err(e)
            }
        },
        Ok(player) => {
            let [x, y, z] = player.pos;
            tracing::info!("{name} left the world at {x:.1} {y:.1} {z:.1}");
            Ok(())
        }
    }
}

/// Returns where the player was when they left.
async fn play(
    ses: &mut Session<'_>,
    peer: SocketAddr,
    profile: Profile,
    settings: &LoginSettings,
) -> io::Result<Player> {
    let (v, s) = (ses.v, ses.s);
    let dimension_type = v
        .data
        .registry("minecraft:dimension_type")
        .and_then(|r| r.index_of("minecraft:overworld"))
        .ok_or_else(|| invalid("no overworld dimension type"))?;
    let entity_id = settings.players.next_entity_id();
    let saved = settings.players.returning(profile.uuid).await;
    let game_mode = saved.as_ref().map_or(s.game_mode, |p| p.mode);
    let mut join = JoinGame {
        entity_id,
        max_players: s.max_players,
        view_distance: s.view_distance,
        game_mode,
        dimension_type,
        dimension: "minecraft:overworld",
        sea_level: SEA_LEVEL,
        flat: ses.world.is_flat(),
        online_mode: settings.online_mode,
    };
    pkt::login(&mut ses.body, v, &join);
    ses.conn.queue(ses.body.as_bytes());

    // Looking for a place to stand takes a moment the first time.
    let world = ses.world.clone();
    let spawn = tokio::task::spawn_blocking(move || world.spawn()).await?;
    let mut player = Player::at(spawn);
    if let Some(p) = &saved
        && let Some(pos) = p.pos
    {
        (player.pos, player.rot) = (pos, p.rot);
    }
    ses.teleport(&player);
    // Changes from here on may be missing in the chunks sent below; the hub looks.
    let seen = ses.world.revision();
    pkt::game_event(&mut ses.body, v, pkt::EVENT_LEVEL_CHUNKS_LOAD_START, 0.0);
    ses.conn.queue(ses.body.as_bytes());
    let started = Instant::now();
    let mut center = player.chunk();
    ses.stream_chunks(center).await?;
    tracing::info!(
        "{} joined the world from {peer} ({} / protocol {}, first {} chunks in {:?})",
        profile.name,
        v.data.name,
        v.data.protocol,
        (2 * s.view_distance.min(FIRST) + 1).pow(2),
        started.elapsed()
    );
    ses.member =
        Some(
            settings
                .players
                .join(entity_id, profile, v, game_mode, player.pose(), seen, saved),
        );
    // Blocks fallen since the last time on the ground.
    let mut fallen = 0.0f64;

    let mut ticker = tokio::time::interval(s.keep_alive_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await; // the first tick is immediate
    let mut keep_alive: Option<(i64, Instant)> = None;
    let epoch = Instant::now();
    let mut limit = ChatLimit::new(epoch);
    let mut batch = VecDeque::new();

    loop {
        let next_chunk = ses.next_chunk();
        let Session {
            conn,
            member,
            world,
            teleport,
            ..
        } = &mut *ses;
        let Some(member) = member else {
            return Ok(player);
        };
        tokio::select! {
            packet = conn.read_packet() => {
                let packet = match packet {
                    // Closing the game window resets the connection: that is a leave.
                    Err(e) if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) => None,
                    other => other?,
                };
                let Some(frame) = packet else {
                    return Ok(player);
                };
                let (id, r) = split_id(frame).map_err(invalid)?;
                match pkt::decode(v, id, r) {
                    Err(pkt::MoveError::InvalidValue) => return Err(kick(MSG_INVALID_MOVE)),
                    Err(e) => return Err(invalid(e)),
                    Ok(Serverbound::AcceptTeleport(id)) => {
                        if *teleport == Some(id) {
                            *teleport = None;
                        }
                    }
                    Ok(Serverbound::KeepAlive(id)) => match keep_alive.take() {
                        Some((want, sent)) if want == id => {
                            let ms = (sent.elapsed().as_millis() as i32).max(1);
                            let smoothed = match member.latency.load(Ordering::Relaxed) {
                                0 => ms,
                                old => (old.saturating_mul(3).saturating_add(ms)) / 4,
                            };
                            member.latency.store(smoothed.max(1), Ordering::Relaxed);
                        }
                        _ => return Err(kick(MSG_TIMEOUT)),
                    },
                    // Until the client confirms the spawn teleport, its movement still
                    // refers to where it was before: ignore it, like vanilla.
                    Ok(Serverbound::Move(m)) if teleport.is_none() && !member.is_dead() => {
                        let was = player;
                        player.apply(&m);
                        if member.game_mode().is_mortal() {
                            if survival::is_too_fast(was.pos, player.pos) {
                                player = was;
                                ses.teleport(&player);
                                ses.flush().await?;
                                continue;
                            }
                            fallen = (fallen + was.pos[1] - player.pos[1]).max(0.0);
                            if fallen > 0.0 && survival::breaks_fall(world, player.pos) {
                                fallen = 0.0;
                            }
                        } else {
                            fallen = 0.0;
                        }
                        member.set_pose(player.pose());
                        if player.on_ground && fallen > 0.0 {
                            if fallen > 1.0 {
                                member.landed(fallen as f32);
                            }
                            fallen = 0.0;
                        }
                        let now = player.chunk();
                        if now != center {
                            // They come while the player goes on.
                            ses.look_at(Some(center), now);
                            center = now;
                            ses.flush().await?;
                        }
                    }
                    Ok(Serverbound::Chat(line)) => ses.say(line, false, &mut limit).await?,
                    Ok(Serverbound::Command(line)) => ses.say(line, true, &mut limit).await?,
                    Ok(Serverbound::Act(Action::Respawn)) => {
                        if member.is_dead() {
                            // It may have changed since they joined.
                            join.game_mode = member.game_mode();
                            game::respawn(&mut ses.body, v, &join);
                            ses.conn.queue(ses.body.as_bytes());
                            player = Player::at(spawn);
                            fallen = 0.0;
                            ses.teleport(&player);
                            let start = pkt::EVENT_LEVEL_CHUNKS_LOAD_START;
                            pkt::game_event(&mut ses.body, v, start, 0.0);
                            ses.conn.queue(ses.body.as_bytes());
                            if let Some(m) = &ses.member {
                                // Block changes near the new place count from now on.
                                m.set_pose(player.pose());
                            }
                            center = player.chunk();
                            ses.stream_chunks(center).await?;
                            if let Some(m) = &ses.member {
                                m.set_dead(false);
                                m.act(Action::Respawn).await;
                            }
                        }
                    }
                    Ok(Serverbound::Act(action)) => member.act(action).await,
                    Ok(Serverbound::Move(_) | Serverbound::Other(_)) => {}
                }
            }
            () = member.outbox.wait() => ses.send_outbox(&mut batch).await?,
            () = next_chunk => ses.send_chunks(&mut batch).await?,
            _ = ticker.tick() => {
                if let Some((_, sent)) = keep_alive {
                    if sent.elapsed() >= s.keep_alive_timeout {
                        return Err(kick(MSG_TIMEOUT));
                    }
                    continue;
                }
                let id = epoch.elapsed().as_millis() as i64 + 1;
                pkt::keep_alive(&mut ses.body, v, id);
                ses.conn.queue(ses.body.as_bytes());
                keep_alive = Some((id, Instant::now()));
                ses.flush().await?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_is_cleaned_and_checked() {
        assert_eq!(clean_chat("  hi   there "), Ok(Some("hi there".into())));
        assert_eq!(
            clean_chat("ciao è 😀 <b>&a"),
            Ok(Some("ciao è 😀 <b>&a".into()))
        );
        assert_eq!(clean_chat("   "), Ok(None));
        assert_eq!(clean_chat(""), Ok(None));
        for bad in ["a\nb", "\u{a7}cred", "a\x7f", "\0"] {
            assert_eq!(clean_chat(bad), Err(()), "{bad:?}");
        }
    }

    #[test]
    fn chat_rate_limit() {
        let t0 = Instant::now();
        let mut l = ChatLimit::new(t0);
        for _ in 0..CHAT_BURST as u32 {
            assert_eq!(l.check(t0), Verdict::Allow);
        }
        assert_eq!(l.check(t0), Verdict::Drop { first: true });
        assert_eq!(l.check(t0), Verdict::Drop { first: false });
        // A second later one line fits again, and the strikes start over.
        let t1 = t0 + Duration::from_millis(1001);
        assert_eq!(l.check(t1), Verdict::Allow);
        assert_eq!(l.check(t1), Verdict::Drop { first: true });
        for _ in 1..CHAT_STRIKES {
            assert_eq!(l.check(t1), Verdict::Drop { first: false });
        }
        assert_eq!(l.check(t1), Verdict::Kick);
        // Waiting never saves up more than the burst.
        let mut l = ChatLimit::new(t0);
        let later = t0 + Duration::from_secs(3600);
        let allowed = (0..50).filter(|_| l.check(later) == Verdict::Allow).count();
        assert_eq!(allowed, CHAT_BURST as usize);
    }

    #[test]
    fn player_state_and_chunks() {
        let mut p = Player {
            pos: [0.5, -60.0, 0.5],
            rot: [0.0, 0.0],
            on_ground: true,
        };
        assert_eq!(p.chunk(), (0, 0));
        p.apply(&Move {
            pos: Some([-0.1, -60.0, 31.9]),
            rot: None,
            on_ground: false,
        });
        assert_eq!(p.chunk(), (-1, 1));
        assert!(!p.on_ground);
        p.apply(&Move {
            pos: None,
            rot: Some([540.0, 120.0]),
            on_ground: true,
        });
        assert_eq!(p.rot, [-180.0, 90.0]);
        assert_eq!(p.pos, [-0.1, -60.0, 31.9]);
        assert_eq!(chunk_of(-16.0), -1);
        assert_eq!(chunk_of(-16.01), -2);
        assert_eq!(chunk_of(pkt::MAX_COORDINATE), 1_875_000);
        assert_eq!(wrap_degrees(-190.0), 170.0);
    }
}
