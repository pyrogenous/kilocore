//! Everyone who is in the world: the shared registry, and the hub task that runs the
//! game and shows players and items to each other.
//!
//! A player's own task only touches its [`Handle`] (its pose, its outbox) and drops
//! [`Event`]s into an inbox. The [`Hub`] is one task that owns the game's state, so
//! nothing on the movement path waits for a lock another player holds for long. What
//! the events do to the world is in [`crate::mechanics`].
//! Each broadcast packet is encoded once per protocol, already framed and compressed,
//! into [`Bytes`]; recipients get references to it.

use crate::config::Features;
use crate::console::HubCommand;
use crate::data::mob;
use crate::entities::arrows::{Arrow, Arrows};
use crate::entities::mobs::{self, Creature, Mobs, is_cube};
use crate::entities::{Items, SavedItem, chunk_of};
use crate::inventory::ItemStack;
use crate::mechanics::{State, Vitals};
use crate::net::buf::Body;
use crate::net::conn;
use crate::net::game::{self, Action, Field};
use crate::net::login::Profile;
use crate::net::nbt;
use crate::net::play::{self as pkt, GameMode, Pose};
use crate::net::versions::{self, Version};
use crate::play::{KEPT_RING, commands};
use crate::save::PlayerData;
use crate::save::nbt::Compound;
use crate::text;
use crate::world::{BlockPos, Chunk, ChunkPos, Light, Maker, World};
use bytes::Bytes;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, oneshot};

/// The game runs at vanilla's 20 ticks per second.
const TICK: Duration = Duration::from_millis(50);
/// Movement is sent every second tick, as vanilla does for players. Clients
/// interpolate between updates.
const TRACK_TICKS: u32 = 2;
/// How often to look which chunks are in use.
const KEEP_TICKS: u32 = 10;
/// How often to forget what the world only needed to make new land (30 s).
const FORGET_TICKS: u32 = 600;
/// How far from a player blocks are in use: what they can reach, and how far they get
/// until the next look.
const REACH: f64 = 12.0;
/// Movement updates between two of the ping bars in the player list (30 s).
const LATENCY_TRACKS: u32 = 300;
/// Actions of one player that may wait for the hub before their task pauses.
const MAX_PENDING: u32 = 256;
/// Mobs move on the clients this often, as in vanilla.
const MOB_TICKS: u32 = 3;
/// Clients know how fast time goes; they are told what it is once a minute.
const TIME_TICKS: u32 = 1200;
const NOON: i64 = 6000;
/// In the newest version's entity type registry.
const ARROW: u16 = 6;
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
const MSG_KICKED: &str = "Kicked by an operator";
const MSG_CLOSED: &str = "Server closed";
/// How long the players get to leave when the server stops.
const SHUT_DOWN: Duration = Duration::from_secs(5);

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
    closed: Option<Cow<'static, str>>,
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
    pub fn push(&self, frame: Bytes) {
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
    fn close(&self, reason: impl Into<Cow<'static, str>>) {
        let mut q = lock(&self.queue);
        q.closed.get_or_insert(reason.into());
        q.frames = VecDeque::new();
        q.cost = 0;
        drop(q);
        self.ready.notify_one();
    }

    /// Why the client must go, if it must.
    pub fn closed(&self) -> Option<Cow<'static, str>> {
        lock(&self.queue).closed.clone()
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
    pub async fn wait_closed(&self) -> Cow<'static, str> {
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
    /// May change game modes. Set by the hub.
    operator: AtomicBool,
    game_mode: AtomicU8,
    /// Waiting on the death screen.
    dead: AtomicBool,
    /// Actions sent to the hub and not handled yet.
    pending: AtomicU32,
    /// The world's revision before the client got its first chunks.
    seen: u64,
    /// Smoothed round trip in ms.
    pub latency: AtomicI32,
    pose: Mutex<Pose>,
    pub outbox: Outbox,
}

impl Handle {
    pub fn set_pose(&self, pose: Pose) {
        *lock(&self.pose) = pose;
    }

    pub fn pose(&self) -> Pose {
        *lock(&self.pose)
    }

    pub fn name(&self) -> &str {
        &self.profile.name
    }

    pub fn uuid(&self) -> u128 {
        self.profile.uuid
    }

    pub fn game_mode(&self) -> GameMode {
        GameMode::ALL[self.game_mode.load(Ordering::Relaxed) as usize & 3]
    }

    pub fn set_game_mode(&self, mode: GameMode) {
        self.game_mode.store(mode as u8, Ordering::Relaxed);
    }

    pub fn is_operator(&self) -> bool {
        self.operator.load(Ordering::Relaxed)
    }

    pub fn is_dead(&self) -> bool {
        self.dead.load(Ordering::Acquire)
    }

    pub fn set_dead(&self, dead: bool) {
        self.dead.store(dead, Ordering::Release);
    }
}

enum Event {
    /// With what was saved of the player, if they have been here before.
    Join(Arc<Handle>, Option<Box<PlayerData>>),
    /// Before a player comes in: if the same account is still here, it goes, so that
    /// what it has is known to [`crate::save`].
    Expect(u128, oneshot::Sender<()>),
    Leave(Arc<Handle>),
    Chat(Arc<Handle>, String),
    List(Arc<Handle>),
    Act(Arc<Handle>, Action),
    /// Fell this many blocks and hit the ground.
    Landed(Arc<Handle>, f32),
    GameMode(Arc<Handle>, GameMode, Option<String>),
    /// From the console, which waits for the answer.
    Console(HubCommand, oneshot::Sender<String>),
    Save(oneshot::Sender<Snapshot>),
    /// The entities of a chunk were read.
    Mobs(ChunkPos, Vec<Compound>),
    ShutDown,
}

/// What the hub has to add to what is saved.
struct Snapshot {
    items: Vec<SavedItem>,
    operators: Vec<String>,
    /// Since the last one.
    ticks: u32,
    /// Of the sun, if it moves.
    time: Option<i64>,
}

/// The registry shared by all connections.
pub struct Players {
    pub max: usize,
    /// One permit per player from login until they are gone.
    slots: Arc<Semaphore>,
    online: AtomicUsize,
    running: AtomicBool,
    next_id: AtomicI32,
    /// For the hub. Bounded by `max`, the chat rate limit and [`MAX_PENDING`].
    inbox: Mutex<Vec<Event>>,
    wake: Notify,
    compression: Option<usize>,
    view_distance: i32,
    outbox_limit: usize,
    pub world: Arc<World>,
    pub maker: Arc<Maker>,
    /// Those from the settings; the hub has the list that counts.
    operators: Vec<String>,
    features: Features,
    /// Held while the world is saved.
    saving: Mutex<()>,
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

    /// Hands an action to the hub. A client that sends more than the hub can handle
    /// has to wait, and its next packets stay in its connection.
    pub async fn act(&self, action: Action) {
        while self.handle.pending.load(Ordering::Relaxed) >= MAX_PENDING {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.handle.pending.fetch_add(1, Ordering::Relaxed);
        self.players.send(Event::Act(self.handle.clone(), action));
    }

    pub fn landed(&self, distance: f32) {
        self.players
            .send(Event::Landed(self.handle.clone(), distance));
    }

    pub fn game_mode_command(&self, mode: GameMode, target: Option<String>) {
        self.players
            .send(Event::GameMode(self.handle.clone(), mode, target));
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
    pub fn new(
        max: i32,
        compression: Option<usize>,
        view_distance: i32,
        world: Arc<World>,
        operators: &[String],
    ) -> Self {
        let max = (max.max(0) as usize).min(Semaphore::MAX_PERMITS);
        Self {
            max,
            slots: Arc::new(Semaphore::new(max)),
            online: AtomicUsize::new(0),
            running: AtomicBool::new(false),
            next_id: AtomicI32::new(0),
            inbox: Mutex::default(),
            wake: Notify::new(),
            compression,
            view_distance,
            outbox_limit: OUTBOX_LIMIT,
            maker: Maker::new(world.clone()),
            world,
            operators: operators.to_vec(),
            features: Features::default(),
            saving: Mutex::default(),
        }
    }

    pub fn with_features(self, features: Features) -> Self {
        Self { features, ..self }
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

    /// Has the hub carry out a command and waits for the answer, which is empty when
    /// the log says it all. `None` when the server is gone. Not for async code.
    pub fn console(&self, command: HubCommand) -> Option<String> {
        let (tx, rx) = oneshot::channel();
        self.send(Event::Console(command, tx));
        rx.blocking_recv().ok()
    }

    /// Disconnects everyone, and gives them a moment to hear why.
    pub async fn shut_down(&self) {
        self.send(Event::ShutDown);
        let everyone = self.slots.acquire_many(self.max as u32);
        let _ = tokio::time::timeout(SHUT_DOWN, everyone).await;
    }

    /// What was saved of a player. Someone with the same account who is still here has
    /// to go first.
    pub async fn returning(&self, uuid: u128) -> Option<Box<PlayerData>> {
        // Nobody can be online before the game runs.
        if self.running.load(Ordering::Relaxed) {
            let (tx, rx) = oneshot::channel();
            self.send(Event::Expect(uuid, tx));
            let _ = rx.await;
        }
        let world = self.world.clone();
        let load = tokio::task::spawn_blocking(move || world.save().player(uuid));
        load.await.ok()?.map(Box::new)
    }

    /// Saves everything that changed and returns the number of chunks. Not for async
    /// code.
    pub fn save(&self) -> io::Result<usize> {
        let _one_at_a_time = lock(&self.saving);
        let save = self.world.save();
        if !save.on_disk() {
            return Ok(0);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Event::Save(tx));
        let gone = |_| io::Error::other("the game has stopped");
        let snapshot = rx.blocking_recv().map_err(gone)?;
        let chunks = self.world.save_chunks()?;
        save.save_players()?;
        save.save_items(&snapshot.items)?;
        save.save_mobs()?;
        if let Some(time) = snapshot.time {
            save.save_time(time)?;
        }
        save.save_operators(&snapshot.operators)?;
        save.touch(snapshot.ticks)?;
        Ok(chunks)
    }

    /// Adds a player whose client is ready to be told about the others. `seen` is the
    /// world's revision before the first chunk was sent.
    #[allow(clippy::too_many_arguments)]
    pub fn join(
        self: &Arc<Self>,
        entity_id: i32,
        profile: Profile,
        version: &'static Version,
        game_mode: GameMode,
        pose: Pose,
        seen: u64,
        saved: Option<Box<PlayerData>>,
    ) -> Membership {
        let handle = Arc::new(Handle {
            entity_id,
            operator: AtomicBool::new(false),
            profile,
            version,
            game_mode: AtomicU8::new(game_mode as u8),
            dead: AtomicBool::new(false),
            pending: AtomicU32::new(0),
            seen,
            latency: AtomicI32::new(0),
            pose: Mutex::new(pose),
            outbox: Outbox::new(self.outbox_limit),
        });
        self.online.fetch_add(1, Ordering::Relaxed);
        self.send(Event::Join(handle.clone(), saved));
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
        self.running.store(true, Ordering::Relaxed);
        let mut ticker = tokio::time::interval(TICK);
        // Timers on Windows are up to 16 ms late. Keeping to the original schedule makes
        // up for that; a delay after each late tick would slow the game down.
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = self.wake.notified() => hub.handle_events(),
                _ = ticker.tick(), if !hub.entries.is_empty() => {
                    hub.handle_events();
                    hub.tick();
                }
            }
        }
    }
}

/// One broadcast packet (or a few in a row), encoded on first use for each protocol.
#[derive(Default)]
pub struct Shared([Option<Bytes>; versions::COUNT]);

impl Shared {
    fn get(&mut self, v: &Version, encode: impl FnOnce() -> Bytes) -> Bytes {
        self.0[v.index()].get_or_insert_with(encode).clone()
    }
}

/// Encodes and frames packets; the buffers are reused.
pub struct Encoder {
    body: Body,
    out: Vec<u8>,
    compression: Option<usize>,
}

impl Encoder {
    pub fn add(&mut self, write: impl FnOnce(&mut Body)) -> &mut Self {
        write(&mut self.body);
        conn::frame(self.body.as_bytes(), self.compression, &mut self.out);
        self
    }

    /// Everything added since the last call, in memory of exactly that size.
    pub fn finish(&mut self) -> Bytes {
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

/// Small random numbers for drops and scatter; nothing secret depends on them.
pub struct Rng(u32);

impl Rng {
    pub fn next(&mut self) -> u32 {
        // xorshift32
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 >> 3
    }

    /// 0 to 1.
    pub fn unit(&mut self) -> f32 {
        (self.next() & 0xffff) as f32 / 65536.0
    }
}

pub struct Entry {
    pub handle: Arc<Handle>,
    /// What the rules of the game know about the player.
    pub state: State,
    /// The pose every client that sees this player knows.
    known: Pose,
    /// The pose this tick moves them to.
    next: Pose,
    /// Player Info with this player, for those who join later.
    pub info: Shared,
}

fn chunk(p: &Pose) -> ChunkPos {
    // 4096 units per block, 16 blocks per chunk.
    ((p.pos[0] >> 16) as i32, (p.pos[2] >> 16) as i32)
}

fn near(a: ChunkPos, b: ChunkPos, range: i32) -> bool {
    (a.0 - b.0).abs() <= range && (a.1 - b.1).abs() <= range
}

/// The packets that show an item to someone, where everyone else sees it.
fn spawn_item(items: &Items, i: usize, v: &Version, enc: &mut Encoder) -> Bytes {
    let (id, pos, motion) = (items.id[i], items.known[i], items.motion[i]);
    enc.add(|b| game::add_item(b, v, id, pos, motion))
        .add(|b| game::item_data(b, v, id, items.stack[i]))
        .finish()
}

impl Entry {
    pub fn version(&self) -> &'static Version {
        self.handle.version
    }

    pub fn chunk(&self) -> ChunkPos {
        chunk(&self.known)
    }

    /// Lower than at the last look.
    pub fn falls(&self) -> bool {
        self.handle.pose().pos[1] < self.known.pos[1]
    }

    fn info(&mut self, v: &Version, enc: &mut Encoder) -> Bytes {
        let (h, mode) = (&self.handle, self.state.mode);
        self.info.get(v, || {
            enc.add(|b| pkt::player_info_add(b, v, &h.profile, mode, 0))
                .finish()
        })
    }

    /// What to keep of the player.
    fn saved(&self) -> PlayerData {
        let mut inventory = self.state.inventory.clone();
        inventory.close();
        let mut loose = self.state.loose();
        loose.iter_mut().for_each(|s| inventory.add(s));
        let (pose, dead) = (self.handle.pose(), self.state.vitals.dead);
        PlayerData {
            // The dead come back where everyone starts.
            pos: (!dead).then(|| pose.position()),
            rot: [pose.yaw, pose.pitch].map(|a| a as i8 as f32 * (360.0 / 256.0)),
            mode: self.state.mode,
            inventory,
            ender: self.state.ender.clone(),
            vitals: if dead {
                Vitals::default()
            } else {
                self.state.vitals.clone()
            },
        }
    }

    /// The packets that show this player to someone, at the pose everyone else knows.
    fn spawn(&self, v: &Version, enc: &mut Encoder) -> Bytes {
        let h = &self.handle;
        enc.add(|b| pkt::add_player(b, v, h.entity_id, h.profile.uuid, &self.known))
            .add(|b| pkt::show_skin_layers(b, v, h.entity_id));
        let worn = self.state.worn();
        if !worn.is_empty() {
            enc.add(|b| game::equipment(b, v, h.entity_id, &worn));
        }
        enc.finish()
    }
}

/// The packets that show a mob to someone, where everyone else sees it.
fn spawn_mob(m: &Creature, v: &Version, enc: &mut Encoder) -> Bytes {
    let fields = mob_fields(m, v);
    let (id, entity) = (m.id, m.kind.info().entity);
    enc.add(|b| game::add_entity(b, v, id, entity, &m.known, m.motion, 0));
    if !fields.is_empty() {
        enc.add(|b| game::entity_data(b, v, id, &fields));
    }
    let weapon = mobs::weapon(m.kind);
    if weapon.0 != 0 {
        let hand = [(0, ItemStack::new(weapon, 1))];
        enc.add(|b| game::equipment(b, v, id, &hand));
    }
    enc.finish()
}

/// What is special about how a mob looks.
fn mob_fields(m: &Creature, v: &Version) -> Vec<Field> {
    let mut all = Vec::new();
    if m.burning > 0 {
        all.push(Field::Byte(0, game::ON_FIRE));
    }
    if m.is_young() {
        all.push(Field::Bool(game::YOUNG, true));
    }
    match m.kind {
        mob::SHEEP if m.variant > 0 => all.push(Field::Byte(game::WOOL, m.variant)),
        mob::CREEPER if m.fuse > 0 => all.push(Field::Int(game::SWELL, 1)),
        k if is_cube(k) => {
            all.push(Field::Int(v.layout.slime_size, m.variant as i32));
        }
        _ => {}
    }
    all
}

/// Arrows look where they fly.
fn arrow_pose(a: &Arrow) -> Pose {
    let [x, y, z] = a.motion;
    let angle = |a: f32, b: f32| pkt::angle(a.atan2(b).to_degrees());
    Pose {
        yaw: angle(x, z),
        pitch: angle(y, x.hypot(z)),
        on_ground: a.stuck,
        ..Pose::standing_at(a.pos)
    }
}

fn spawn_arrow(a: &Arrow, v: &Version, enc: &mut Encoder) -> Bytes {
    let pose = arrow_pose(a);
    enc.add(|b| game::add_entity(b, v, a.id, ARROW, &pose, a.motion, a.owner))
        .finish()
}

/// Where clients see an item.
fn item_pose(pos: [f64; 3], on_ground: bool) -> Pose {
    Pose {
        on_ground,
        ..Pose::standing_at(pos)
    }
}

/// Owns the game's state and who sees whom. Two players see each other when their
/// chunks are at most the view distance apart, which is symmetric, so there is no list
/// of viewers to keep. The same goes for items.
pub struct Hub {
    pub entries: Vec<Entry>,
    pub enc: Encoder,
    pub world: Arc<World>,
    pub items: Items,
    pub features: Features,
    /// Furnaces and hoppers with something to do.
    pub machines: Vec<BlockPos>,
    pub mobs: Mobs,
    pub arrows: Arrows,
    /// Light of a few chunks where mobs could appear.
    pub lights: Vec<(Arc<Chunk>, Light)>,
    /// Ticks since the first morning.
    pub time: i64,
    pub rng: Rng,
    /// Game ticks since the start; they only pass while someone is online.
    pub ticks: u32,
    players: Arc<Players>,
    range: i32,
    max: usize,
    /// Movement updates since the ping bars were sent.
    tracks: u32,
    /// Names in lower case.
    operators: Vec<String>,
    /// Those of them that the console added; they are saved.
    added_operators: Vec<String>,
    /// Whoever still comes in is sent away.
    closing: bool,
    /// `ticks` when the world was last saved.
    saved_ticks: u32,
    /// Reused by `send_moves`: entry indices ordered by chunk.
    order: Vec<usize>,
}

impl Hub {
    fn new(p: &Arc<Players>) -> Self {
        let added_operators = p.world.save().operators();
        let mut items = Items::default();
        for item in p.world.save().items() {
            items.restore(p.next_entity_id(), item);
        }
        let mut operators: Vec<_> = p.operators.iter().map(|n| n.to_lowercase()).collect();
        operators.extend_from_slice(&added_operators);
        Self {
            entries: Vec::new(),
            enc: Encoder {
                body: Body::default(),
                out: Vec::new(),
                compression: p.compression,
            },
            world: p.world.clone(),
            items,
            features: p.features,
            machines: Vec::new(),
            mobs: Mobs::default(),
            arrows: Arrows::default(),
            lights: Vec::new(),
            time: if p.features.day_night {
                p.world.save().time()
            } else {
                NOON
            },
            rng: Rng(0x2545_f491),
            ticks: 0,
            players: p.clone(),
            range: p.view_distance,
            max: p.max,
            tracks: 0,
            operators,
            added_operators,
            closing: false,
            saved_ticks: 0,
            order: Vec::new(),
        }
    }

    fn index_of(&self, h: &Arc<Handle>) -> Option<usize> {
        self.entries.iter().position(|e| Arc::ptr_eq(&e.handle, h))
    }

    /// The index of an online player, by name. Without online mode, names may differ
    /// only in case; then the exact one counts.
    pub fn find(&self, name: &str) -> Option<usize> {
        let by = |same: fn(&str, &str) -> bool| {
            let mut names = self.entries.iter().map(|e| e.handle.name());
            names.position(|n| same(n, name))
        };
        by(|a, b| a == b).or_else(|| by(str::eq_ignore_ascii_case))
    }

    fn handle_events(&mut self) {
        let events = std::mem::take(&mut *lock(&self.players.inbox));
        // Actions come in runs from the same player.
        let mut last = None;
        for e in events {
            match e {
                Event::Join(h, saved) => self.join(h, saved),
                Event::Expect(uuid, ready) => {
                    self.replace(uuid);
                    let _ = ready.send(());
                }
                Event::Save(answer) => {
                    for e in &self.entries {
                        self.world.save().keep_player(e.handle.uuid(), e.saved());
                    }
                    let chunks: Vec<_> = self.mobs.chunks.keys().copied().collect();
                    self.store_mobs(&chunks, false);
                    let _ = answer.send(Snapshot {
                        time: self.features.day_night.then_some(self.time),
                        items: self.items.saved(),
                        operators: self.added_operators.clone(),
                        ticks: self.ticks.wrapping_sub(self.saved_ticks),
                    });
                    self.saved_ticks = self.ticks;
                }
                Event::Mobs(at, list) => self.mobs_loaded(at, list),
                Event::Leave(h) => self.leave(&h),
                Event::Chat(from, _) if !self.features.chat => {
                    if let Some(i) = self.index_of(&from) {
                        self.tell(i, "Chat is switched off on this server.");
                    }
                }
                Event::Chat(from, message) => {
                    tracing::info!("<{}> {message}", from.profile.name);
                    self.say(&json!(format!("<{}> {message}", from.profile.name)));
                }
                Event::List(h) => self.list(&h),
                Event::Act(h, action) => {
                    h.pending.fetch_sub(1, Ordering::Relaxed);
                    let same = |i: &usize| {
                        let e: Option<&Entry> = self.entries.get(*i);
                        e.is_some_and(|e| Arc::ptr_eq(&e.handle, &h))
                    };
                    last = last.filter(same).or_else(|| self.index_of(&h));
                    if let Some(i) = last {
                        self.act(i, action);
                    }
                }
                Event::Landed(h, distance) => {
                    if let Some(i) = self.index_of(&h) {
                        self.landed(i, distance);
                    }
                }
                Event::GameMode(h, mode, target) => {
                    if let Some(i) = self.index_of(&h).filter(|_| h.is_operator()) {
                        let answer = self.gamemode_command(i, mode, target.as_deref());
                        self.tell(i, &answer);
                    }
                }
                Event::Console(command, answer) => {
                    let _ = answer.send(self.console(command));
                }
                Event::ShutDown => {
                    self.closing = true;
                    for e in &self.entries {
                        e.handle.outbox.close(MSG_CLOSED);
                    }
                }
            }
        }
    }

    /// Carries out a command from the console. The answer is empty if it was logged.
    fn console(&mut self, command: HubCommand) -> String {
        let nobody = |name: &str| format!("No player called {name} is online.");
        match command {
            HubCommand::Op(name) => return self.set_operator(&name, true),
            HubCommand::Deop(name) => return self.set_operator(&name, false),
            HubCommand::GameMode(mode, name) => {
                let Some(i) = self.find(&name) else {
                    return nobody(&name);
                };
                self.set_mode(i, mode);
                self.tell(i, &format!("Your game mode is now {}.", mode.name()));
                let name = self.entries[i].handle.name();
                tracing::info!("the game mode of {name} is now {}", mode.name());
            }
            HubCommand::Say(message) => {
                let line = format!("[Server] {message}");
                self.say(&text::to_component(&line));
                tracing::info!("{line}");
            }
            HubCommand::List => {
                let mut list = format!("{} of {} players online", self.entries.len(), self.max);
                for e in &self.entries {
                    let (h, v) = (&e.handle, e.version().data);
                    list += &format!(
                        "\n{} (entity {}, {} / protocol {})",
                        h.name(),
                        h.entity_id,
                        v.name,
                        v.protocol
                    );
                }
                return list;
            }
            // The player's own task logs it.
            HubCommand::Kick(name, reason) => match self.find(&name) {
                Some(i) => {
                    let reason = reason.map_or(MSG_KICKED.into(), Cow::Owned);
                    self.entries[i].handle.outbox.close(reason);
                }
                None => return nobody(&name),
            },
        }
        String::new()
    }

    fn set_operator(&mut self, name: &str, on: bool) -> String {
        let lower = name.to_lowercase();
        let at = self.operators.iter().position(|n| *n == lower);
        match (at, on) {
            (Some(_), true) => return format!("{name} is already an operator."),
            (None, false) => return format!("{name} is not an operator."),
            (None, true) => {
                self.added_operators.push(lower.clone());
                self.operators.push(lower);
            }
            (Some(_), false) => {
                self.operators.retain(|n| *n != lower);
                self.added_operators.retain(|n| *n != lower);
            }
        }
        let (now, level) = match on {
            true => ("now an operator", game::ENTITY_OPERATOR_0 + 2),
            false => ("no longer an operator", game::ENTITY_OPERATOR_0),
        };
        for i in 0..self.entries.len() {
            let e = &self.entries[i];
            if !e.handle.name().eq_ignore_ascii_case(name) {
                continue;
            }
            e.handle.operator.store(on, Ordering::Relaxed);
            let (v, id) = (e.version(), e.handle.entity_id);
            let frame = self.enc.add(|b| game::entity_event(b, v, id, level));
            e.handle.outbox.push(frame.finish());
            self.send_commands(i);
            self.tell(i, &format!("You are {now}."));
        }
        tracing::info!("{name} is {now}");
        let in_settings = |n: &String| n.eq_ignore_ascii_case(name);
        if !on && self.players.operators.iter().any(in_settings) {
            return format!(
                "{name} is in the settings and will be an operator again after a restart."
            );
        }
        String::new()
    }

    /// Tells a client which commands its player can use.
    fn send_commands(&mut self, i: usize) {
        let e = &self.entries[i];
        let words: Vec<_> = commands(e.handle.is_operator())
            .iter()
            .map(|(name, words, _)| (*name, *words))
            .collect();
        let v = e.version();
        let frame = self.enc.add(|b| pkt::commands(b, v, &words)).finish();
        e.handle.outbox.push(frame);
    }

    /// Sends one packet to everyone, encoded once per protocol.
    pub fn broadcast(&mut self, encode: impl Fn(&mut Encoder, &Version) -> Bytes) {
        self.send_if(|_, _| true, encode);
    }

    /// Sends one packet to the players `to` accepts, encoded once per protocol.
    fn send_if(
        &mut self,
        to: impl Fn(usize, &Entry) -> bool,
        encode: impl Fn(&mut Encoder, &Version) -> Bytes,
    ) {
        let mut packet = Shared::default();
        for (i, e) in self.entries.iter().enumerate() {
            if to(i, e) {
                let v = e.version();
                let frame = packet.get(v, || encode(&mut self.enc, v));
                e.handle.outbox.push(frame);
            }
        }
    }

    /// To everyone who sees a player, but not to the player.
    pub fn show_player(&mut self, i: usize, encode: impl Fn(&mut Encoder, &Version) -> Bytes) {
        let (at, range) = (chunk(&self.entries[i].known), self.range);
        self.send_if(|j, e| j != i && near(at, chunk(&e.known), range), encode);
    }

    pub fn show_player_and_self(
        &mut self,
        i: usize,
        encode: impl Fn(&mut Encoder, &Version) -> Bytes,
    ) {
        let (at, range) = (chunk(&self.entries[i].known), self.range);
        self.send_if(|_, e| near(at, chunk(&e.known), range), encode);
    }

    /// To everyone whose client may have the chunk of a block, except one entity.
    ///
    /// A player's task sends chunks on its own as they move, so this goes by where they
    /// are right now, with the chunks their client keeps, and one chunk further: a client
    /// ignores blocks it has no chunk for, but must not miss one.
    pub fn show_block(
        &mut self,
        pos: BlockPos,
        except: Option<i32>,
        encode: impl Fn(&mut Encoder, &Version) -> Bytes,
    ) {
        let (at, range) = (pos.chunk(), self.range + KEPT_RING + 1);
        self.send_if(
            |_, e| Some(e.handle.entity_id) != except && near(at, chunk(&e.handle.pose()), range),
            encode,
        );
    }

    /// To everyone who sees things at a place.
    pub fn show_near(&mut self, at: [f64; 3], encode: impl Fn(&mut Encoder, &Version) -> Bytes) {
        let (at, range) = (chunk_of(at), self.range);
        self.send_if(|_, e| near(at, chunk(&e.known), range), encode);
    }

    pub fn say(&mut self, text: &Value) {
        self.broadcast(|enc, v| enc.chat(v, text));
    }

    /// A chat line only this player sees.
    pub fn tell(&mut self, i: usize, text: &str) {
        let e = &self.entries[i];
        let frame = self.enc.chat(e.version(), &json!(text));
        e.handle.outbox.push(frame);
    }

    fn in_range(&self, a: ChunkPos, b: ChunkPos) -> bool {
        near(a, b, self.range)
    }

    /// The same account again: the new connection wins, as in vanilla. Returns whether
    /// someone had to go.
    fn replace(&mut self, uuid: u128) -> bool {
        let same = |e: &&Entry| e.handle.profile.uuid == uuid;
        let Some(old) = self.entries.iter().find(same).map(|e| e.handle.clone()) else {
            return false;
        };
        old.outbox.close(MSG_DUPLICATE);
        self.leave(&old);
        true
    }

    fn join(&mut self, h: Arc<Handle>, mut saved: Option<Box<PlayerData>>) {
        if self.closing {
            h.outbox.close(MSG_CLOSED);
        }
        let operator = self.operators.contains(&h.name().to_lowercase());
        h.operator.store(operator, Ordering::Relaxed);
        if self.replace(h.uuid()) {
            // Two came in at the same moment: what the first has counts.
            saved = self.world.save().player(h.uuid()).map(Box::new);
        }

        let pose = h.pose();
        let mut state = State::new(h.game_mode());
        if let Some(saved) = saved {
            (state.inventory, state.vitals) = (saved.inventory, saved.vitals);
            state.ender = saved.ender;
        }
        let mut new = Entry {
            handle: h,
            state,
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
        let i = self.entries.len() - 1;
        self.catch_up(i);
        self.show_items_to(i);
        self.send_commands(i);
        self.welcome(i);
        self.say(&text);
    }

    /// Sends the chunks again that changed while the player's client was loading them.
    fn catch_up(&mut self, i: usize) {
        let e = &self.entries[i];
        let seen = e.handle.seen;
        if self.world.revision() == seen {
            return;
        }
        let ((x, z), r) = (chunk(&e.known), self.range);
        for at in (x - r..=x + r).flat_map(|x| (z - r..=z + r).map(move |z| (x, z))) {
            if self.world.changed_since(at, seen) {
                e.handle.outbox.push(self.world.encode(e.version(), at));
            }
        }
    }

    fn show_items_to(&mut self, i: usize) {
        let e = &self.entries[i];
        let sees = |at: [f64; 3]| near(chunk_of(at), chunk(&e.known), self.range);
        for m in self.mobs.all.iter().filter(|m| m.dying == 0) {
            if sees(m.known.position()) {
                let frame = spawn_mob(m, e.version(), &mut self.enc);
                e.handle.outbox.push(frame);
            }
        }
        for a in &self.arrows.0 {
            if sees(a.pos) {
                let frame = spawn_arrow(a, e.version(), &mut self.enc);
                e.handle.outbox.push(frame);
            }
        }
        for item in 0..self.items.len() {
            if near(
                chunk_of(self.items.known[item]),
                chunk(&e.known),
                self.range,
            ) {
                let frame = spawn_item(&self.items, item, e.version(), &mut self.enc);
                e.handle.outbox.push(frame);
            }
        }
    }

    /// A player's client forgot all entities, and the player is somewhere else: shows
    /// everything around the new place, and the player to those who are there.
    pub fn reappear(&mut self, i: usize) {
        let id = self.entries[i].handle.entity_id;
        self.show_player(i, |enc, v| {
            enc.add(|b| pkt::remove_entity(b, v, id)).finish()
        });
        let pose = self.entries[i].handle.pose();
        let e = &mut self.entries[i];
        (e.known, e.next) = (pose, pose);
        let e = &self.entries[i];
        let mut spawn = Shared::default();
        for (j, other) in self.entries.iter().enumerate() {
            if j != i && near(chunk(&pose), chunk(&other.known), self.range) {
                let (v, ov) = (e.version(), other.version());
                e.handle.outbox.push(other.spawn(v, &mut self.enc));
                let frame = spawn.get(ov, || e.spawn(ov, &mut self.enc));
                other.handle.outbox.push(frame);
            }
        }
        self.show_items_to(i);
    }

    pub fn spawn_item(&mut self, s: ItemStack, pos: [f64; 3], motion: [f32; 3], delay: u8) {
        if s.is_empty() || !self.features.item_drops {
            return;
        }
        let id = self.players.next_entity_id();
        if let Some(gone) = self.items.spawn(id, s, pos, motion, delay) {
            self.broadcast(|enc, v| enc.add(|b| pkt::remove_entity(b, v, gone)).finish());
        }
        let (i, items) = (self.items.len() - 1, std::mem::take(&mut self.items));
        self.show_near(pos, |enc, v| spawn_item(&items, i, v, enc));
        self.items = items;
    }

    pub fn new_id(&self) -> i32 {
        self.players.next_entity_id()
    }

    /// The view distance.
    pub fn range(&self) -> i32 {
        self.range
    }

    /// Has a chunk's blocks loaded in the background.
    pub fn load_chunk(&self, at: ChunkPos) {
        self.players.maker.load(at);
    }

    /// Has the entities of a chunk read in the background.
    pub fn read_mobs(&self, at: ChunkPos) {
        let players = self.players.clone();
        tokio::task::spawn_blocking(move || {
            let list = players.world.save().load_mobs(at);
            players.send(Event::Mobs(at, list));
        });
    }

    pub fn add_mob(&mut self, m: Creature) {
        self.show_near(m.pos, |enc, v| spawn_mob(&m, v, enc));
        self.mobs.all.push(m);
    }

    /// Takes a mob away. The last one gets its index.
    pub fn remove_mob(&mut self, i: usize) {
        let m = self.mobs.all.swap_remove(i);
        self.show_near(m.known.position(), |enc, v| {
            enc.add(|b| pkt::remove_entity(b, v, m.id)).finish()
        });
    }

    /// Shows what changed about the look of a mob.
    pub fn show_mob_data(&mut self, i: usize) {
        let m = &self.mobs.all[i];
        let (id, at) = (m.id, m.known.position());
        let (fire, fuse, sheep) = (m.burning > 0, m.fuse > 0, m.variant);
        let kind = m.kind;
        self.show_near(at, |enc, v| {
            let mut fields = vec![Field::Byte(0, if fire { game::ON_FIRE } else { 0 })];
            match kind {
                mob::SHEEP => fields.push(Field::Byte(game::WOOL, sheep)),
                mob::CREEPER => {
                    let swell = if fuse { 1 } else { -1 };
                    fields.push(Field::Int(game::SWELL, swell));
                }
                _ => {}
            }
            enc.add(|b| game::entity_data(b, v, id, &fields)).finish()
        });
    }

    pub fn add_arrow(&mut self, a: Arrow) {
        self.show_near(a.pos, |enc, v| spawn_arrow(&a, v, enc));
        if let Some(gone) = self.arrows.add(a) {
            self.broadcast(|enc, v| enc.add(|b| pkt::remove_entity(b, v, gone)).finish());
        }
    }

    pub fn remove_arrow(&mut self, i: usize) {
        let a = self.arrows.0.swap_remove(i);
        self.show_near(a.pos, |enc, v| {
            enc.add(|b| pkt::remove_entity(b, v, a.id)).finish()
        });
    }

    /// Clients let arrows fly by themselves; this is where one ended up.
    pub fn sync_arrow(&mut self, i: usize) {
        let a = &self.arrows.0[i];
        let (id, to) = (a.id, Pose::standing_at(a.pos));
        // So far off that the whole position is sent, and it keeps its direction.
        let from = Pose {
            pos: to.pos.map(|c| c + (1 << 20)),
            ..to
        };
        self.show_near(a.pos, |enc, v| {
            enc.add(|b| game::entity_motion(b, v, id, [0.0; 3]))
                .add(|b| pkt::move_entity(b, v, id, &from, &to))
                .finish()
        });
    }

    /// Changes how much of an item lies there; nothing takes it away.
    pub fn set_item(&mut self, i: usize, s: ItemStack) {
        if s.is_empty() {
            return self.remove_item(i);
        }
        self.items.stack[i] = s;
        self.resize_item(i);
    }

    /// Whether a player is close enough for things in a chunk to go on.
    pub fn near_someone(&self, at: ChunkPos) -> bool {
        let mut all = self.entries.iter();
        all.any(|e| near(at, chunk(&e.known), self.range))
    }

    fn remove_item(&mut self, i: usize) {
        let (id, at) = (self.items.id[i], self.items.known[i]);
        self.items.remove(i);
        self.show_near(at, |enc, v| {
            enc.add(|b| pkt::remove_entity(b, v, id)).finish()
        });
    }

    fn leave(&mut self, h: &Arc<Handle>) {
        // Already gone if the same account joined again.
        let Some(i) = self.index_of(h) else {
            return;
        };
        self.close_window(i);
        let gone = self.entries.swap_remove(i);
        self.world.save().keep_player(h.uuid(), gone.saved());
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
            let chunks: Vec<_> = self.mobs.chunks.keys().copied().collect();
            self.store_mobs(&chunks, true);
            self.mobs = Mobs::default();
            self.arrows = Arrows::default();
            self.lights = Vec::new();
            // Back to the footprint of a server nobody has joined yet.
            self.entries = Vec::new();
            self.order = Vec::new();
            self.enc.out = Vec::new();
            self.world.trim();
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
        self.ticks = self.ticks.wrapping_add(1);
        for i in 0..self.entries.len() {
            self.tick_player(i);
        }
        if self.items.len() > 0 {
            self.tick_items();
        }
        if self.features.containers {
            self.tick_machines();
        }
        if !self.arrows.0.is_empty() {
            self.tick_arrows();
        }
        if self.features.mobs() {
            if self.ticks % KEEP_TICKS == 1 {
                self.load_mobs();
            }
            self.tick_mobs();
            if self.ticks.is_multiple_of(MOB_TICKS) {
                self.track_mobs();
            }
        }
        if self.features.day_night {
            self.time += 1;
            if self.ticks.is_multiple_of(TIME_TICKS) {
                (0..self.entries.len()).for_each(|i| self.send_time(i));
            }
        }
        if self.features.containers || self.features.crafting {
            self.tick_windows();
        }
        if self.ticks.is_multiple_of(TRACK_TICKS) {
            self.track();
        }
        if self.ticks.is_multiple_of(KEEP_TICKS) {
            self.keep_chunks();
        }
        if self.ticks.is_multiple_of(FORGET_TICKS) {
            self.world.forget_old();
        }
    }

    /// Has the blocks ready that players can reach and items lie on, so that nothing in
    /// a tick waits for a chunk.
    fn keep_chunks(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let players = self.entries.iter().map(|e| {
            let pos = e.known.pos.map(|v| v as f64 / 4096.0);
            (pos, REACH)
        });
        let items = self.items.moving().map(|pos| (pos, 1.0));
        let machines = self
            .machines
            .iter()
            .filter(|p| self.near_someone(p.chunk()));
        let machines = machines.map(|p| ([p.x, p.y, p.z].map(f64::from), 1.0));
        let alive = self.mobs.all.iter().filter(|m| self.is_active(m));
        let alive = alive.map(|m| (m.pos, 3.0));
        let arrows = self.arrows.0.iter().filter(|a| !a.stuck);
        let arrows = arrows.map(|a| (a.pos, 4.0));
        let all = players.chain(items).chain(machines);
        let chunks = all.chain(alive).chain(arrows).flat_map(|(pos, reach)| {
            let corner = move |x: f64, z: f64| chunk_of([pos[0] + x, pos[1], pos[2] + z]);
            [
                corner(-reach, -reach),
                corner(reach, -reach),
                corner(-reach, reach),
                corner(reach, reach),
            ]
        });
        for missing in self.world.keep(chunks.collect()) {
            self.players.maker.load(missing);
        }
    }

    /// Whether a mob is close enough to a player to move.
    fn is_active(&self, m: &Creature) -> bool {
        const RANGE: f64 = 6.5 * 16.0;
        self.entries.iter().any(|e| {
            let p = e.known.position();
            (p[0] - m.pos[0]).hypot(p[2] - m.pos[2]) < RANGE
        })
    }

    pub fn send_time(&mut self, i: usize) {
        let e = &self.entries[i];
        let (v, time, game) = (e.version(), self.time, self.ticks as i64);
        let rate = if self.features.day_night { 1.0 } else { 0.0 };
        let frame = self.enc.add(|b| game::time(b, v, game, time, rate));
        e.handle.outbox.push(frame.finish());
    }

    /// Sends where mobs are now: those of a chunk together, encoded once.
    fn track_mobs(&mut self) {
        let mut moved: Vec<(ChunkPos, usize, Pose)> = Vec::new();
        for (i, m) in self.mobs.all.iter().enumerate() {
            let now = m.pose();
            if now == m.known || m.dying > 0 {
                continue;
            }
            let (from, to) = (chunk(&m.known), chunk(&now));
            if from == to {
                moved.push((to, i, now));
                continue;
            }
            let (id, was) = (m.id, m.known);
            let shown = Creature::new(id, m.kind, m.pos);
            let shown = Creature {
                known: now,
                variant: m.variant,
                age: m.age,
                burning: m.burning,
                fuse: m.fuse,
                motion: m.motion,
                ..shown
            };
            let (mut go, mut come, mut leave) =
                (Shared::default(), Shared::default(), Shared::default());
            for e in &self.entries {
                let at = chunk(&e.known);
                let (before, after) = (near(from, at, self.range), near(to, at, self.range));
                let (v, enc) = (e.version(), &mut self.enc);
                let frame = match (before, after) {
                    (true, true) => go.get(v, || {
                        enc.add(|b| pkt::move_entity(b, v, id, &was, &now))
                            .add(|b| pkt::rotate_head(b, v, id, now.yaw))
                            .finish()
                    }),
                    (false, true) => come.get(v, || spawn_mob(&shown, v, enc)),
                    (true, false) => {
                        leave.get(v, || enc.add(|b| pkt::remove_entity(b, v, id)).finish())
                    }
                    _ => continue,
                };
                e.handle.outbox.push(frame);
            }
        }
        moved.sort_unstable_by_key(|m| m.0);
        for group in moved.chunk_by(|a, b| a.0 == b.0) {
            let mut moves = Shared::default();
            for e in &self.entries {
                if !near(group[0].0, chunk(&e.known), self.range) {
                    continue;
                }
                let v = e.version();
                let frame = moves.get(v, || {
                    for (_, i, now) in group {
                        let m = &self.mobs.all[*i];
                        self.enc
                            .add(|b| pkt::move_entity(b, v, m.id, &m.known, now));
                        if m.known.yaw != now.yaw {
                            self.enc.add(|b| pkt::rotate_head(b, v, m.id, now.yaw));
                        }
                    }
                    self.enc.finish()
                });
                e.handle.outbox.push(frame);
            }
        }
        for m in &mut self.mobs.all {
            if m.dying == 0 {
                m.known = m.pose();
            }
        }
    }

    fn tick_items(&mut self) {
        let mut chunks: Vec<ChunkPos> = self.entries.iter().map(|e| chunk(&e.known)).collect();
        chunks.sort_unstable();
        chunks.dedup();
        let range = self.range;
        let ticked = self
            .items
            .tick(&self.world, |c| chunks.iter().any(|p| near(*p, c, range)));
        for i in ticked.moved {
            self.sync_item(i);
        }
        for i in ticked.resized {
            self.resize_item(i);
        }
        for i in ticked.gone {
            self.remove_item(i);
        }
        if self.ticks.is_multiple_of(2) {
            self.pick_up_items();
        }
        self.items.shrink();
    }

    fn resize_item(&mut self, i: usize) {
        let (id, s, at) = (self.items.id[i], self.items.stack[i], self.items.known[i]);
        self.show_near(at, |enc, v| {
            enc.add(|b| game::item_data(b, v, id, s)).finish()
        });
    }

    /// Tells clients where an item is now.
    fn sync_item(&mut self, i: usize) {
        let items = std::mem::take(&mut self.items);
        let (id, was, now, motion) = (items.id[i], items.known[i], items.pos[i], items.motion[i]);
        let (a, b) = (chunk_of(was), chunk_of(now));
        let still = motion == [0.0; 3];
        let (from, to) = (item_pose(was, false), item_pose(now, still));
        let range = self.range;
        let sees = move |c: ChunkPos, e: &Entry| near(c, chunk(&e.known), range);
        self.send_if(
            |_, e| sees(a, e) && sees(b, e),
            |enc, v| {
                enc.add(|p| pkt::move_entity(p, v, id, &from, &to))
                    .add(|p| game::entity_motion(p, v, id, motion))
                    .finish()
            },
        );
        if a != b {
            self.send_if(
                |_, e| sees(a, e) && !sees(b, e),
                |enc, v| enc.add(|p| pkt::remove_entity(p, v, id)).finish(),
            );
        }
        self.items = items;
        self.items.known[i] = now;
        if a != b {
            let items = std::mem::take(&mut self.items);
            self.send_if(
                |_, e| !sees(a, e) && sees(b, e),
                |enc, v| spawn_item(&items, i, v, enc),
            );
            self.items = items;
        }
    }

    /// Gives items to the players who stand next to them.
    fn pick_up_items(&mut self) {
        // Sorted by x, so each item only looks at players in its strip of the world.
        let mut players: Vec<([f64; 3], usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.state.vitals.dead && e.state.mode != GameMode::Spectator)
            .map(|(i, e)| (e.handle.pose().position(), i))
            .collect();
        players.sort_unstable_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        const SIDE: f64 = 1.425;
        for item in (0..self.items.len()).rev() {
            if self.items.delay[item] > 0 {
                continue;
            }
            let p = self.items.pos[item];
            let from = players.partition_point(|q| q.0[0] < p[0] - SIDE);
            for (q, i) in &players[from..] {
                if q[0] > p[0] + SIDE {
                    break;
                }
                let (dy, dz) = (p[1] - q[1], p[2] - q[2]);
                if dz.abs() > SIDE || !(-0.75..=2.3).contains(&dy) {
                    continue;
                }
                let before = self.items.stack[item];
                let mut rest = before;
                self.entries[*i].state.inventory.add(&mut rest);
                let taken = before.count - rest.count;
                if taken == 0 {
                    continue;
                }
                let (id, by) = (self.items.id[item], self.entries[*i].handle.entity_id);
                self.show_near(self.items.known[item], |enc, v| {
                    enc.add(|b| game::take_item(b, v, id, by, taken)).finish()
                });
                self.sync(*i);
                if rest.is_empty() {
                    self.remove_item(item);
                    break;
                }
                self.items.stack[item] = rest;
                self.resize_item(item);
            }
        }
    }

    /// Sends movement, and shows and hides what came into or went out of range.
    fn track(&mut self) {
        for e in &mut self.entries {
            // The dead stay where they fell until they are back in the world.
            e.next = if e.state.vitals.dead {
                e.known
            } else {
                e.handle.pose()
            };
        }
        self.update_visibility();
        self.send_moves();
        for e in &mut self.entries {
            e.known = e.next;
        }

        self.tracks += 1;
        if self.tracks >= LATENCY_TRACKS {
            self.tracks = 0;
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
            for m in self.mobs.all.iter().filter(|m| m.dying == 0) {
                let at = chunk(&m.known);
                let (before, after) = (self.in_range(from, at), self.in_range(to, at));
                if before != after {
                    let v = a.version();
                    let frame = if after {
                        spawn_mob(m, v, &mut self.enc)
                    } else {
                        self.enc.add(|b| pkt::remove_entity(b, v, m.id)).finish()
                    };
                    a.handle.outbox.push(frame);
                }
            }
            for arrow in &self.arrows.0 {
                let at = chunk_of(arrow.pos);
                let (before, after) = (self.in_range(from, at), self.in_range(to, at));
                if before != after {
                    let v = a.version();
                    let frame = if after {
                        spawn_arrow(arrow, v, &mut self.enc)
                    } else {
                        let id = arrow.id;
                        self.enc.add(|b| pkt::remove_entity(b, v, id)).finish()
                    };
                    a.handle.outbox.push(frame);
                }
            }
            for item in 0..self.items.len() {
                let at = chunk_of(self.items.known[item]);
                let (before, after) = (self.in_range(from, at), self.in_range(to, at));
                if before != after {
                    let v = a.version();
                    let frame = if after {
                        spawn_item(&self.items, item, v, &mut self.enc)
                    } else {
                        let id = self.items.id[item];
                        self.enc.add(|b| pkt::remove_entity(b, v, id)).finish()
                    };
                    a.handle.outbox.push(frame);
                }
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
pub mod tests;
