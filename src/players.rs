//! Everyone who is in the world: the shared registry, and the hub task that shows
//! players to each other.
//!
//! A player's own task only touches its [`Handle`] (its pose, its outbox) and drops
//! rare [`Event`]s into an inbox. The [`Hub`] is one task that owns the tracking state,
//! so nothing on the movement path waits for a lock another player holds for long.
//! Each broadcast packet is encoded once per protocol, already framed and compressed,
//! into [`Bytes`]; recipients get references to it.

use crate::net::buf::Body;
use crate::net::conn;
use crate::net::login::Profile;
use crate::net::nbt;
use crate::net::play::{self as pkt, GameMode, Pose};
use crate::net::versions::{self, Version};
use bytes::Bytes;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

/// Movement is sent 10 times per second, as vanilla does for players. Clients
/// interpolate between updates.
const TICK: Duration = Duration::from_millis(100);
/// Ticks between updates of the ping bars in the player list (30 s).
const LATENCY_TICKS: u32 = 300;
/// Bytes that may wait for one client before it counts as too slow. The bytes are
/// shared with every other recipient, so slow clients do not add up.
const OUTBOX_LIMIT: usize = 512 * 1024;
/// What one queued frame costs on top of its bytes.
const FRAME_COST: usize = size_of::<Bytes>();
/// Names `/list` prints before it only counts.
const LIST_NAMES: usize = 100;

pub const MSG_FULL: &str = "The server is full!";
pub const MSG_SLOW: &str = "Your connection is too slow for this server";
const MSG_DUPLICATE: &str = "You logged in from another location";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The state behind these locks is valid after every statement.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Frames waiting for one client: bounded, and never blocks the sender.
pub struct Outbox {
    queue: Mutex<Queue>,
    ready: Notify,
    limit: usize,
}

#[derive(Default)]
struct Queue {
    frames: VecDeque<Bytes>,
    cost: usize,
    closed: Option<&'static str>,
}

impl Outbox {
    fn new(limit: usize) -> Self {
        Self {
            queue: Mutex::default(),
            ready: Notify::new(),
            limit,
        }
    }

    /// Queues a frame. A client that lets more than the limit pile up is closed.
    fn push(&self, frame: Bytes) {
        let mut q = lock(&self.queue);
        if q.closed.is_some() {
            return;
        }
        q.cost += frame.len() + FRAME_COST;
        if q.cost > self.limit {
            drop(q);
            return self.close(MSG_SLOW);
        }
        let first = q.frames.is_empty();
        q.frames.push_back(frame);
        drop(q);
        if first {
            self.ready.notify_one();
        }
    }

    /// Drops what is queued and tells the player's task to disconnect.
    fn close(&self, reason: &'static str) {
        let mut q = lock(&self.queue);
        q.closed.get_or_insert(reason);
        q.frames = VecDeque::new();
        q.cost = 0;
        drop(q);
        self.ready.notify_one();
    }

    /// Why the client must go, if it must.
    pub fn closed(&self) -> Option<&'static str> {
        lock(&self.queue).closed
    }

    /// Waits until there are frames or the outbox is closed. Can be cancelled.
    pub async fn wait(&self) {
        loop {
            {
                let q = lock(&self.queue);
                if q.closed.is_some() || !q.frames.is_empty() {
                    return;
                }
            }
            self.ready.notified().await;
        }
    }

    /// Waits until the outbox is closed, and says why. Can be cancelled.
    pub async fn wait_closed(&self) -> &'static str {
        loop {
            if let Some(reason) = self.closed() {
                return reason;
            }
            self.ready.notified().await;
        }
    }

    /// Swaps the queued frames with `into`, which must be empty.
    pub fn take(&self, into: &mut VecDeque<Bytes>) {
        let mut q = lock(&self.queue);
        q.cost = 0;
        std::mem::swap(&mut q.frames, into);
    }
}

/// What a player's task shares with the hub.
pub struct Handle {
    pub entity_id: i32,
    profile: Profile,
    version: &'static Version,
    game_mode: GameMode,
    /// Smoothed round trip in ms.
    pub latency: AtomicI32,
    pose: Mutex<Pose>,
    pub outbox: Outbox,
}

impl Handle {
    pub fn set_pose(&self, pose: Pose) {
        *lock(&self.pose) = pose;
    }
}

enum Event {
    Join(Arc<Handle>),
    Leave(Arc<Handle>),
    Chat(Arc<Handle>, String),
    List(Arc<Handle>),
}

/// The registry shared by all connections.
pub struct Players {
    pub max: usize,
    /// One permit per player from login until they are gone.
    slots: Arc<Semaphore>,
    online: AtomicUsize,
    next_id: AtomicI32,
    /// Joins, leaves and chat for the hub. Bounded by `max` and the chat rate limit.
    inbox: Mutex<Vec<Event>>,
    wake: Notify,
    compression: Option<usize>,
    view_distance: i32,
    outbox_limit: usize,
}

/// A player's place in the world. Dropping it, however the connection ended, takes
/// them out of the count, the player list and everyone's view.
pub struct Membership {
    players: Arc<Players>,
    handle: Arc<Handle>,
}

impl std::ops::Deref for Membership {
    type Target = Handle;

    fn deref(&self) -> &Handle {
        &self.handle
    }
}

impl Membership {
    pub fn chat(&self, message: String) {
        self.players.send(Event::Chat(self.handle.clone(), message));
    }

    /// Asks for the list of online players, sent as a chat line.
    pub fn list(&self) {
        self.players.send(Event::List(self.handle.clone()));
    }
}

impl Drop for Membership {
    fn drop(&mut self) {
        self.players.online.fetch_sub(1, Ordering::Relaxed);
        self.players.send(Event::Leave(self.handle.clone()));
    }
}

impl Players {
    pub fn new(max: i32, compression: Option<usize>, view_distance: i32) -> Self {
        let max = (max.max(0) as usize).min(Semaphore::MAX_PERMITS);
        Self {
            max,
            slots: Arc::new(Semaphore::new(max)),
            online: AtomicUsize::new(0),
            next_id: AtomicI32::new(0),
            inbox: Mutex::default(),
            wake: Notify::new(),
            compression,
            view_distance,
            outbox_limit: OUTBOX_LIMIT,
        }
    }

    /// Players in the world right now.
    pub fn online(&self) -> usize {
        self.online.load(Ordering::Relaxed)
    }

    /// Takes one of the `max` places, or `None` when the server is full.
    pub fn reserve(&self) -> Option<OwnedSemaphorePermit> {
        self.slots.clone().try_acquire_owned().ok()
    }

    /// A new entity id, always positive.
    pub fn next_entity_id(&self) -> i32 {
        loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if id > 0 {
                return id;
            }
            // Two billion joins later: start over.
            self.next_id.store(0, Ordering::Relaxed);
        }
    }

    /// Adds a player whose client is ready to be told about the others.
    pub fn join(
        self: &Arc<Self>,
        entity_id: i32,
        profile: Profile,
        version: &'static Version,
        game_mode: GameMode,
        pose: Pose,
    ) -> Membership {
        let handle = Arc::new(Handle {
            entity_id,
            profile,
            version,
            game_mode,
            latency: AtomicI32::new(0),
            pose: Mutex::new(pose),
            outbox: Outbox::new(self.outbox_limit),
        });
        self.online.fetch_add(1, Ordering::Relaxed);
        self.send(Event::Join(handle.clone()));
        Membership {
            players: self.clone(),
            handle,
        }
    }

    fn send(&self, e: Event) {
        lock(&self.inbox).push(e);
        self.wake.notify_one();
    }

    /// Runs the hub. Without players it sleeps until the first one joins.
    pub async fn run(self: Arc<Self>) {
        let mut hub = Hub::new(&self);
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = self.wake.notified() => hub.handle_events(&self),
                _ = ticker.tick(), if !hub.entries.is_empty() => {
                    hub.handle_events(&self);
                    hub.tick();
                }
            }
        }
    }
}

/// One broadcast packet (or a few in a row), encoded on first use for each protocol.
#[derive(Default)]
struct Shared([Option<Bytes>; versions::COUNT]);

impl Shared {
    fn get(&mut self, v: &Version, encode: impl FnOnce() -> Bytes) -> Bytes {
        self.0[v.index()].get_or_insert_with(encode).clone()
    }
}

/// Encodes and frames packets; the buffers are reused.
struct Encoder {
    body: Body,
    out: Vec<u8>,
    compression: Option<usize>,
}

impl Encoder {
    fn add(&mut self, write: impl FnOnce(&mut Body)) -> &mut Self {
        write(&mut self.body);
        conn::frame(self.body.as_bytes(), self.compression, &mut self.out);
        self
    }

    /// Everything added since the last call, in memory of exactly that size.
    fn finish(&mut self) -> Bytes {
        let b = Bytes::copy_from_slice(&self.out);
        self.out.clear();
        b
    }

    fn chat(&mut self, v: &Version, text: &Value) -> Bytes {
        let mut nbt = Vec::new();
        nbt::write_text(text, &mut nbt);
        self.add(|b| pkt::system_chat(b, v, &nbt)).finish()
    }
}

struct Entry {
    handle: Arc<Handle>,
    /// The pose every client that sees this player knows.
    known: Pose,
    /// The pose this tick moves them to.
    next: Pose,
    /// Player Info with this player, for those who join later.
    info: Shared,
}

type Chunk = (i32, i32);

fn chunk(p: &Pose) -> Chunk {
    // 4096 units per block, 16 blocks per chunk.
    ((p.pos[0] >> 16) as i32, (p.pos[2] >> 16) as i32)
}

impl Entry {
    fn version(&self) -> &'static Version {
        self.handle.version
    }

    fn info(&mut self, v: &Version, enc: &mut Encoder) -> Bytes {
        let h = &self.handle;
        self.info.get(v, || {
            enc.add(|b| pkt::player_info_add(b, v, &h.profile, h.game_mode, 0))
                .finish()
        })
    }

    /// The packets that show this player to someone, at the pose everyone else knows.
    fn spawn(&self, v: &Version, enc: &mut Encoder) -> Bytes {
        let h = &self.handle;
        enc.add(|b| pkt::add_player(b, v, h.entity_id, h.profile.uuid, &self.known))
            .add(|b| pkt::show_skin_layers(b, v, h.entity_id))
            .finish()
    }
}

/// Owns who sees whom. Two players see each other when their chunks are at most the
/// view distance apart, which is symmetric, so there is no list of viewers to keep.
struct Hub {
    entries: Vec<Entry>,
    enc: Encoder,
    range: i32,
    max: usize,
    ticks: u32,
    /// Reused by `send_moves`: entry indices ordered by chunk.
    order: Vec<usize>,
}

impl Hub {
    fn new(p: &Players) -> Self {
        Self {
            entries: Vec::new(),
            enc: Encoder {
                body: Body::default(),
                out: Vec::new(),
                compression: p.compression,
            },
            range: p.view_distance,
            max: p.max,
            ticks: 0,
            order: Vec::new(),
        }
    }

    fn handle_events(&mut self, p: &Players) {
        let events = std::mem::take(&mut *lock(&p.inbox));
        for e in events {
            match e {
                Event::Join(h) => self.join(h),
                Event::Leave(h) => self.leave(&h),
                Event::Chat(from, message) => {
                    tracing::info!("<{}> {message}", from.profile.name);
                    self.say(&json!(format!("<{}> {message}", from.profile.name)));
                }
                Event::List(h) => self.list(&h),
            }
        }
    }

    /// Sends one packet to everyone, encoded once per protocol.
    fn broadcast(&mut self, encode: impl Fn(&mut Encoder, &Version) -> Bytes) {
        let mut packet = Shared::default();
        for e in &self.entries {
            let v = e.version();
            let frame = packet.get(v, || encode(&mut self.enc, v));
            e.handle.outbox.push(frame);
        }
    }

    fn say(&mut self, text: &Value) {
        self.broadcast(|enc, v| enc.chat(v, text));
    }

    fn in_range(&self, a: Chunk, b: Chunk) -> bool {
        (a.0 - b.0).abs() <= self.range && (a.1 - b.1).abs() <= self.range
    }

    fn join(&mut self, h: Arc<Handle>) {
        // The same account again: the new connection wins, as in vanilla.
        let old = self
            .entries
            .iter()
            .find(|e| e.handle.profile.uuid == h.profile.uuid)
            .map(|e| e.handle.clone());
        if let Some(old) = old {
            old.outbox.close(MSG_DUPLICATE);
            self.leave(&old);
        }

        let pose = *lock(&h.pose);
        let mut new = Entry {
            handle: h,
            known: pose,
            next: pose,
            info: Shared::default(),
        };
        let v = new.version();
        let mut spawn = Shared::default();
        // The client must know a player from the list before the entity appears.
        for e in &mut self.entries {
            new.handle.outbox.push(e.info(v, &mut self.enc));
            let info = new.info(e.version(), &mut self.enc);
            e.handle.outbox.push(info);
        }
        let own = new.info(v, &mut self.enc);
        new.handle.outbox.push(own);
        for e in &self.entries {
            if self.in_range(chunk(&e.known), chunk(&new.known)) {
                new.handle.outbox.push(e.spawn(v, &mut self.enc));
                let ev = e.version();
                let frame = spawn.get(ev, || new.spawn(ev, &mut self.enc));
                e.handle.outbox.push(frame);
            }
        }
        let text = json!({"text": format!("{} joined the game", new.handle.profile.name), "color": "yellow"});
        self.entries.push(new);
        self.say(&text);
    }

    fn leave(&mut self, h: &Arc<Handle>) {
        // Already gone if the same account joined again.
        let Some(i) = self.entries.iter().position(|e| Arc::ptr_eq(&e.handle, h)) else {
            return;
        };
        let gone = self.entries.swap_remove(i);
        let (id, uuid) = (h.entity_id, h.profile.uuid);
        // Removing an entity a client does not have is harmless.
        self.broadcast(|enc, v| {
            enc.add(|b| pkt::remove_entity(b, v, id))
                .add(|b| pkt::player_info_remove(b, v, uuid))
                .finish()
        });
        let name = &gone.handle.profile.name;
        self.say(&json!({"text": format!("{name} left the game"), "color": "yellow"}));
        if self.entries.is_empty() {
            // Back to the footprint of a server nobody has joined yet.
            self.entries = Vec::new();
            self.order = Vec::new();
            self.enc.out = Vec::new();
        }
    }

    fn list(&mut self, to: &Handle) {
        let names: Vec<&str> = self
            .entries
            .iter()
            .take(LIST_NAMES)
            .map(|e| e.handle.profile.name.as_str())
            .collect();
        let more = self.entries.len() - names.len();
        let mut line = format!(
            "There are {} of a max of {} players online: {}",
            self.entries.len(),
            self.max,
            names.join(", ")
        );
        if more > 0 {
            line += &format!(" and {more} more");
        }
        to.outbox.push(self.enc.chat(to.version, &json!(line)));
    }

    fn tick(&mut self) {
        for e in &mut self.entries {
            e.next = *lock(&e.handle.pose);
        }
        self.update_visibility();
        self.send_moves();
        for e in &mut self.entries {
            e.known = e.next;
        }

        self.ticks += 1;
        if self.ticks >= LATENCY_TICKS {
            self.ticks = 0;
            let all: Vec<(u128, i32)> = self
                .entries
                .iter()
                .map(|e| {
                    let h = &e.handle;
                    (h.profile.uuid, h.latency.load(Ordering::Relaxed))
                })
                .collect();
            self.broadcast(|enc, v| {
                enc.add(|b| pkt::player_info_latency(b, v, all.iter().copied()))
                    .finish()
            });
        }
    }

    /// Spawns and removes entities for pairs of players that came into or went out of
    /// range. Only players who changed chunk can have, so a quiet tick costs nothing.
    fn update_visibility(&mut self) {
        for i in 0..self.entries.len() {
            let a = &self.entries[i];
            let (from, to) = (chunk(&a.known), chunk(&a.next));
            if from == to {
                continue;
            }
            let (mut spawn, mut remove) = (Shared::default(), Shared::default());
            for (j, b) in self.entries.iter().enumerate() {
                let (b_from, b_to) = (chunk(&b.known), chunk(&b.next));
                // A pair that both changed chunk is handled once, from its first half.
                if i == j || (j < i && b_from != b_to) {
                    continue;
                }
                let before = self.in_range(from, b_from);
                let after = self.in_range(to, b_to);
                if before == after {
                    continue;
                }
                let (av, bv) = (a.version(), b.version());
                if after {
                    // At the known pose: this tick's movement brings them up to date.
                    let frame = spawn.get(bv, || a.spawn(bv, &mut self.enc));
                    b.handle.outbox.push(frame);
                    a.handle.outbox.push(b.spawn(av, &mut self.enc));
                } else {
                    let mut gone = |v: &Version, id: i32| {
                        self.enc.add(|p| pkt::remove_entity(p, v, id)).finish()
                    };
                    let frame = remove.get(bv, || gone(bv, a.handle.entity_id));
                    b.handle.outbox.push(frame);
                    a.handle.outbox.push(gone(av, b.handle.entity_id));
                }
            }
        }
    }

    /// Encodes the movement of everyone in a chunk into one buffer per protocol, and
    /// gives it to every player in range. Players in that chunk get the parts before
    /// and after their own movement, which their client must not receive.
    fn send_moves(&mut self) {
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        order.extend((0..self.entries.len()).filter(|&i| {
            let e = &self.entries[i];
            e.known != e.next
        }));
        order.sort_unstable_by_key(|&i| chunk(&self.entries[i].next));
        let mut own: Vec<[Range<usize>; versions::COUNT]> = Vec::new();

        for group in
            order.chunk_by(|&a, &b| chunk(&self.entries[a].next) == chunk(&self.entries[b].next))
        {
            let at = chunk(&self.entries[group[0]].next);
            let mut moves = Shared::default();
            own.clear();
            own.resize(group.len(), Default::default());
            for (viewer, e) in self.entries.iter().enumerate() {
                if !self.in_range(at, chunk(&e.next)) {
                    continue;
                }
                let v = e.version();
                let frame = moves.get(v, || {
                    for (&i, own) in group.iter().zip(&mut own) {
                        let m = &self.entries[i];
                        let (id, from, to) = (m.handle.entity_id, &m.known, &m.next);
                        let start = self.enc.out.len();
                        self.enc.add(|b| pkt::move_entity(b, v, id, from, to));
                        if from.yaw != to.yaw {
                            self.enc.add(|b| pkt::rotate_head(b, v, id, to.yaw));
                        }
                        own[v.index()] = start..self.enc.out.len();
                    }
                    self.enc.finish()
                });
                match group.iter().position(|&i| i == viewer) {
                    None => e.handle.outbox.push(frame),
                    Some(k) => {
                        let Range { start, end } = own[k][v.index()];
                        for part in [frame.slice(..start), frame.slice(end..)] {
                            if !part.is_empty() {
                                e.handle.outbox.push(part);
                            }
                        }
                    }
                }
            }
        }
        self.order = order;
    }
}

#[cfg(test)]
mod tests;
