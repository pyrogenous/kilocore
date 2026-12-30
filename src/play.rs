//! Play state: Join Game, the flat world's chunks around the player, movement and
//! Keep-Alive. One task per player; the world itself is shared and immutable.

use crate::config;
use crate::net::buf::Body;
use crate::net::chunk::FlatChunk;
use crate::net::compression::Prebuilt;
use crate::net::conn::Conn;
use crate::net::login::Profile;
use crate::net::nbt;
use crate::net::packets::split_id;
use crate::net::play::{self as pkt, GameMode, JoinGame, Move, Serverbound};
use crate::net::versions::Version;
use crate::text;
use std::io;
use std::net::SocketAddr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

/// Flush the send buffer once this much is queued while streaming chunks, so a
/// join does not grow the buffer to the size of every chunk at once.
const FLUSH_AT: usize = 64 * 1024;

const MSG_TIMEOUT: &str = "Timed out";
const MSG_INVALID_MOVE: &str = "Invalid move player packet received";

static NEXT_ENTITY_ID: AtomicI32 = AtomicI32::new(1);

pub struct PlaySettings {
    pub view_distance: i32,
    game_mode: GameMode,
    keep_alive_interval: Duration,
    keep_alive_timeout: Duration,
    max_players: i32,
    /// Per Play protocol, built on the first join with it.
    cache: [OnceLock<Cache>; 3],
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
        let slot = match v.data.protocol {
            775 => 0,
            776 => 1,
            _ => 2,
        };
        self.cache[slot].get_or_init(|| {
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
}

fn wrap_degrees(a: f32) -> f32 {
    let w = (a + 180.0).rem_euclid(360.0) - 180.0;
    if w.is_finite() { w } else { 0.0 }
}

struct Session<'a> {
    conn: Conn,
    body: Body,
    v: &'static Version,
    s: &'a PlaySettings,
    world: &'a FlatChunk,
    name: String,
}

impl Session<'_> {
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
                        self.conn.flush().await?;
                    }
                }
            }
        }
        pkt::chunk_batch_finished(&mut self.body, self.v, sent);
        self.conn.send(self.body.as_bytes()).await
    }

    async fn disconnect(mut self, reason: &str) -> io::Result<()> {
        let mut nbt_reason = Vec::new();
        nbt::write_text(&text::to_component(reason), &mut nbt_reason);
        pkt::disconnect(&mut self.body, self.v, &nbt_reason);
        self.conn.queue(self.body.as_bytes());
        self.conn.close().await
    }
}

/// Runs the Play state until the player leaves. `Ok` also covers kicks.
pub async fn run(
    conn: Conn,
    peer: SocketAddr,
    profile: &Profile,
    v: &'static Version,
    s: &PlaySettings,
    online_mode: bool,
) -> io::Result<()> {
    let world = &s.cache(v).chunk;
    let dimension_type = v
        .data
        .registry("minecraft:dimension_type")
        .and_then(|r| r.index_of("minecraft:overworld"))
        .ok_or_else(|| invalid("no overworld dimension type"))?;
    let mut ses = Session {
        conn,
        body: Body::with_capacity(256),
        v,
        s,
        world,
        name: profile.name.clone(),
    };

    let join = JoinGame {
        entity_id: NEXT_ENTITY_ID.fetch_add(1, Ordering::Relaxed),
        max_players: s.max_players,
        view_distance: s.view_distance,
        game_mode: s.game_mode,
        dimension_type,
        dimension: "minecraft:overworld",
        sea_level: 63,
        online_mode,
    };
    pkt::login(&mut ses.body, v, &join);
    ses.conn.queue(ses.body.as_bytes());

    let mut player = Player {
        pos: [0.5, world.surface_y as f64, 0.5],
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
        ses.name,
        v.data.name,
        v.data.protocol,
        (2 * s.view_distance + 1).pow(2),
        started.elapsed()
    );

    let mut ticker = tokio::time::interval(s.keep_alive_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await; // the first tick is immediate
    let mut keep_alive: Option<(i64, Instant)> = None;
    let epoch = Instant::now();

    loop {
        tokio::select! {
            packet = ses.conn.read_packet() => {
                let packet = match packet {
                    // Closing the game window resets the connection: that is a leave.
                    Err(e) if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) => None,
                    other => other?,
                };
                let decoded = match packet {
                    None => break,
                    Some(frame) => {
                        let (id, r) = split_id(frame).map_err(invalid)?;
                        pkt::decode(v, id, r)
                    }
                };
                match decoded {
                    Err(pkt::MoveError::InvalidValue) => {
                        tracing::info!("{} sent an invalid position, kicking", ses.name);
                        return ses.disconnect(MSG_INVALID_MOVE).await;
                    }
                    Err(e) => return Err(invalid(e)),
                    Ok(Serverbound::AcceptTeleport(id)) => {
                        if teleport == Some(id) {
                            teleport = None;
                        }
                    }
                    Ok(Serverbound::KeepAlive(id)) => match keep_alive {
                        Some((want, _)) if want == id => keep_alive = None,
                        _ => {
                            tracing::info!("{} answered an unknown Keep-Alive", ses.name);
                            return ses.disconnect(MSG_TIMEOUT).await;
                        }
                    },
                    // Until the client confirms the spawn teleport, its movement still
                    // refers to where it was before: ignore it, like vanilla.
                    Ok(Serverbound::Move(m)) if teleport.is_none() => {
                        player.apply(&m);
                        let now = player.chunk();
                        if now != center {
                            ses.stream_chunks(Some(center), now).await?;
                            center = now;
                        }
                    }
                    Ok(Serverbound::Move(_) | Serverbound::Other(_)) => {}
                }
            }
            _ = ticker.tick() => {
                if let Some((_, sent)) = keep_alive {
                    if sent.elapsed() >= s.keep_alive_timeout {
                        tracing::info!("{} timed out", ses.name);
                        return ses.disconnect(MSG_TIMEOUT).await;
                    }
                    continue;
                }
                let id = epoch.elapsed().as_millis() as i64 + 1;
                pkt::keep_alive(&mut ses.body, v, id);
                ses.conn.send(ses.body.as_bytes()).await?;
                keep_alive = Some((id, Instant::now()));
            }
        }
    }
    tracing::info!(
        "{} left the world at {:.1} {:.1} {:.1}",
        ses.name,
        player.pos[0],
        player.pos[1],
        player.pos[2]
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
