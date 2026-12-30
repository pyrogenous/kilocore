//! Play state: Join Game, the flat world's chunks around the player, movement and
//! Keep-Alive, chat and commands. One task per player; the world itself is shared and
//! immutable, and [`crate::players`] shows players to each other.

use crate::config;
use crate::login::LoginSettings;
use crate::net::buf::Body;
use crate::net::chunk::FlatChunk;
use crate::net::compression::Prebuilt;
use crate::net::conn::Conn;
use crate::net::login::Profile;
use crate::net::nbt;
use crate::net::packets::split_id;
use crate::net::play::{self as pkt, GameMode, JoinGame, Move, Pose, Serverbound};
use crate::net::versions::{self, Version};
use crate::players::{MSG_SLOW, Membership};
use crate::text;
use bytes::Bytes;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Flush the send buffer once this much is queued while streaming chunks, so a
/// join does not grow the buffer to the size of every chunk at once.
const FLUSH_AT: usize = 64 * 1024;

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

const COMMANDS: [(&str, &str); 3] = [
    ("help", "show this list"),
    ("list", "show who is online"),
    ("ping", "show your connection's delay"),
];

pub struct PlaySettings {
    pub view_distance: i32,
    game_mode: GameMode,
    keep_alive_interval: Duration,
    keep_alive_timeout: Duration,
    pub max_players: i32,
    /// Per Play protocol, built on the first join with it.
    cache: [OnceLock<Cache>; versions::COUNT],
}

/// Packets that are the same for every player of one protocol.
struct Cache {
    chunk: FlatChunk,
    tags: Prebuilt,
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
            cache: Default::default(),
        }
    }

    fn cache(&self, v: &Version) -> &Cache {
        self.cache[v.index()].get_or_init(|| {
            let b = v.data.blocks;
            let biomes = v.data.registry("minecraft:worldgen/biome");
            let plains = biomes
                .and_then(|r| r.index_of("minecraft:plains"))
                .unwrap_or(0);
            Cache {
                chunk: FlatChunk::new(
                    v.data.ids.chunk,
                    &[b.bedrock, b.dirt, b.dirt, b.grass_block],
                    b.air,
                    plains,
                    v.layout.bitset_as_bytes,
                ),
                tags: Prebuilt::new(v.data.tags.to_vec()),
            }
        })
    }

    /// Update Tags (Configuration) for this protocol; its packet id goes in the head.
    pub fn tags(&self, v: &Version) -> &Prebuilt {
        &self.cache(v).tags
    }

    #[cfg(test)]
    pub fn for_tests(view_distance: i32, keep_alive_interval: Duration) -> Self {
        Self {
            view_distance,
            game_mode: GameMode::Creative,
            keep_alive_interval,
            keep_alive_timeout: keep_alive_interval * 3,
            max_players: 20,
            cache: Default::default(),
        }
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
struct Kick(&'static str);

impl std::fmt::Display for Kick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Kick {}

fn kick(reason: &'static str) -> io::Error {
    io::Error::other(Kick(reason))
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
    world: &'a FlatChunk,
    /// Set once the player is in the world with the others.
    member: Option<Membership>,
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
                    for (name, what) in COMMANDS {
                        self.tell(&json!(format!("/{name}: {what}")));
                    }
                }
                _ => self.tell(
                    &json!({"text": "Unknown command. Type /help for a list.", "color": "red"}),
                ),
            },
        }
        self.flush().await
    }

    fn queue_chunk(&mut self, x: i32, z: i32) {
        let (head, n) = self.world.head(x, z);
        self.conn.queue_prebuilt(&head[..n], self.world.body());
    }

    /// Sends the chunks of the square around `center` that are not in the square
    /// around `old` (all of them when `old` is `None`), nearest first, and forgets
    /// the ones that left the view.
    async fn stream_chunks(
        &mut self,
        old: Option<(i32, i32)>,
        center: (i32, i32),
    ) -> io::Result<()> {
        let r = self.s.view_distance;
        let inside =
            |c: (i32, i32), (x, z): (i32, i32)| (x - c.0).abs() <= r && (z - c.1).abs() <= r;

        pkt::chunk_center(&mut self.body, self.v, center.0, center.1);
        self.conn.queue(self.body.as_bytes());
        if let Some(old) = old {
            for x in old.0 - r..=old.0 + r {
                for z in old.1 - r..=old.1 + r {
                    if !inside(center, (x, z)) {
                        pkt::forget_chunk(&mut self.body, self.v, x, z);
                        self.conn.queue(self.body.as_bytes());
                    }
                }
            }
        }

        pkt::chunk_batch_start(&mut self.body, self.v);
        self.conn.queue(self.body.as_bytes());
        let mut sent = 0;
        // Rings of growing distance: the player's own chunk first.
        for ring in 0..=r {
            for x in center.0 - ring..=center.0 + ring {
                for z in center.1 - ring..=center.1 + ring {
                    let on_ring = (x - center.0).abs() == ring || (z - center.1).abs() == ring;
                    if !on_ring || old.is_some_and(|o| inside(o, (x, z))) {
                        continue;
                    }
                    self.queue_chunk(x, z);
                    sent += 1;
                    if self.conn.pending() >= FLUSH_AT {
                        self.flush().await?;
                    }
                }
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
        world: &s.cache(v).chunk,
        member: None,
    };
    let result = play(&mut ses, peer, profile, settings).await;
    // Off the player list at once, not after waiting for the client to hang up.
    drop(ses.member.take());
    match result {
        Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<Kick>()) {
            Some(&Kick(reason)) => {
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
    let join = JoinGame {
        entity_id,
        max_players: s.max_players,
        view_distance: s.view_distance,
        game_mode: s.game_mode,
        dimension_type,
        dimension: "minecraft:overworld",
        sea_level: 63,
        online_mode: settings.online_mode,
    };
    pkt::login(&mut ses.body, v, &join);
    ses.conn.queue(ses.body.as_bytes());
    pkt::commands(&mut ses.body, v, &COMMANDS.map(|(name, _)| name));
    ses.conn.queue(ses.body.as_bytes());

    let mut player = Player {
        pos: [0.5, ses.world.surface_y as f64, 0.5],
        rot: [0.0, 0.0],
        on_ground: true,
    };
    let mut teleport: Option<i32> = Some(1);
    pkt::player_position(&mut ses.body, v, 1, player.pos, 0.0, 0.0);
    ses.conn.queue(ses.body.as_bytes());
    pkt::game_event(&mut ses.body, v, pkt::EVENT_LEVEL_CHUNKS_LOAD_START, 0.0);
    ses.conn.queue(ses.body.as_bytes());
    let started = Instant::now();
    let mut center = player.chunk();
    ses.stream_chunks(None, center).await?;
    tracing::info!(
        "{} joined the world from {peer} ({} / protocol {}, {} chunks in {:?})",
        profile.name,
        v.data.name,
        v.data.protocol,
        (2 * s.view_distance + 1).pow(2),
        started.elapsed()
    );
    ses.member = Some(
        settings
            .players
            .join(entity_id, profile, v, s.game_mode, player.pose()),
    );

    let mut ticker = tokio::time::interval(s.keep_alive_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await; // the first tick is immediate
    let mut keep_alive: Option<(i64, Instant)> = None;
    let epoch = Instant::now();
    let mut limit = ChatLimit::new(epoch);
    let mut batch = VecDeque::new();

    loop {
        let Session { conn, member, .. } = &mut *ses;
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
                        if teleport == Some(id) {
                            teleport = None;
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
                    Ok(Serverbound::Move(m)) if teleport.is_none() => {
                        player.apply(&m);
                        member.set_pose(player.pose());
                        let now = player.chunk();
                        if now != center {
                            ses.stream_chunks(Some(center), now).await?;
                            center = now;
                        }
                    }
                    Ok(Serverbound::Chat(line)) => ses.say(line, false, &mut limit).await?,
                    Ok(Serverbound::Command(line)) => ses.say(line, true, &mut limit).await?,
                    Ok(Serverbound::Move(_) | Serverbound::Other(_)) => {}
                }
            }
            () = member.outbox.wait() => ses.send_outbox(&mut batch).await?,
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
