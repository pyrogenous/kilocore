//! Many clients on one real server: TCP accept loop, login, the hub and Play.

use super::*;
use crate::data::{BlockState, block, item};
use crate::net::packets;
use crate::net::play::GameMode;
use crate::play::PlaySettings;
use crate::players::Players;
use crate::server::{self, Shared};
use crate::status::StatusCache;
use crate::world::{BlockPos, World};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Instant;

struct Server {
    addr: SocketAddr,
    players: Arc<Players>,
    tasks: tokio::task::JoinSet<()>,
}

async fn serve(max: i32) -> Server {
    serve_world(max, GameMode::Creative, &flat_world()).await
}

async fn serve_world(max: i32, mode: GameMode, world: &config::World) -> Server {
    let mut play = PlaySettings::for_tests(2, Duration::from_secs(5));
    play.max_players = max;
    play.set_game_mode(mode);
    let login = config::Login {
        online_mode: false,
        compression_threshold: 256,
        timeout_ms: 20_000,
        session_server: String::new(),
        disconnect_message: "&aBye".into(),
    };
    let status = toml::from_str(&format!(
        "version_name = \"t\"\nprotocol = -1\nmax_players = {max}"
    ))
    .unwrap();
    let shared = Arc::new(Shared {
        status: StatusCache::build(&status).unwrap(),
        login: LoginSettings::new(&login, world, play).unwrap(),
        timeout: Duration::from_secs(5),
    });
    let players = shared.login.players.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(players.clone().run());
    tasks.spawn(server::run(listener, shared, 1000));
    Server {
        addr,
        players,
        tasks,
    }
}

async fn handshake(addr: SocketAddr, protocol: i32, next: i32) -> Conn {
    let mut c = Conn::from_stream(TcpStream::connect(addr).await.unwrap());
    let mut b = Body::default();
    b.start(packets::HANDSHAKE_ID)
        .varint(protocol)
        .string("localhost")
        .bytes(&25565u16.to_be_bytes())
        .varint(next);
    c.send(b.as_bytes()).await.unwrap();
    c
}

/// Player count in the server list.
async fn status_online(addr: SocketAddr) -> (u64, u64) {
    let mut c = handshake(addr, PROTOCOL, 1).await;
    c.send(&[0]).await.unwrap();
    let (_, data) = recv(&mut c).await;
    let v: serde_json::Value =
        serde_json::from_str(Reader::new(&data).string(32767).unwrap()).unwrap();
    let n = |k: &str| v["players"][k].as_u64().unwrap();
    (n("online"), n("max"))
}

struct Client {
    conn: Conn,
    w: InWorld,
    name: String,
}

impl Client {
    async fn join(addr: SocketAddr, name: &str, protocol: i32) -> Self {
        let mut conn = handshake(addr, protocol, 2).await;
        send_login_start(&mut conn, name).await;
        finish_login(&mut conn, Some(256), protocol).await;
        let w = join_any_world(&mut conn, protocol, 2).await;
        accept_teleport(&mut conn, &w).await;
        Self {
            conn,
            w,
            name: name.to_owned(),
        }
    }

    fn ids(&self) -> versions::Ids {
        self.w.v.data.ids
    }

    async fn send_text(&mut self, id: i32, text: &str) {
        let mut b = Body::default();
        b.start(id).string(text);
        if id == self.ids().sb_chat {
            // Timestamp, salt, no signature, nothing seen.
            b.i64(0).i64(0).bool(false).bytes(&[0, 0, 0, 0, 0]);
        }
        self.conn.send(b.as_bytes()).await.unwrap();
    }

    /// Reads packets until `f` returns true, answering Keep-Alives.
    async fn until(&mut self, what: &str, mut f: impl FnMut(i32, &[u8]) -> bool) {
        let ids = self.ids();
        let wait = async {
            loop {
                let (id, data) = recv(&mut self.conn).await;
                if id == ids.keep_alive {
                    let mut b = Body::default();
                    b.start(ids.sb_keep_alive).bytes(&data);
                    self.conn.send(b.as_bytes()).await.unwrap();
                }
                if f(id, &data) {
                    return;
                }
            }
        };
        if tokio::time::timeout(Duration::from_secs(20), wait)
            .await
            .is_err()
        {
            panic!("{} never got {what}", self.name);
        }
    }

    async fn until_chat(&mut self, text: &str) {
        let chat = self.ids().system_chat;
        self.until(text, |id, d| {
            id == chat && String::from_utf8_lossy(d).contains(text)
        })
        .await;
    }
}

/// UUIDs of an Add Player packet for one player, as the server sends them.
fn info_uuid(data: &[u8]) -> u128 {
    let mut r = Reader::new(data);
    assert_eq!((r.u8().unwrap(), r.varint().unwrap()), (0x9d, 1));
    r.uuid().unwrap()
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !ok() {
        assert!(t0.elapsed() < Duration::from_secs(10), "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Join, player list, movement, chat and disconnect with clients of every protocol.
#[tokio::test]
async fn thirty_players_share_a_world() {
    const N: usize = 30;
    let s = serve(100).await;
    let mut joins = tokio::task::JoinSet::new();
    for i in 0..N {
        let addr = s.addr;
        joins.spawn(
            async move { Client::join(addr, &format!("Player{i}"), 775 + i as i32 % 3).await },
        );
    }
    let mut clients = joins.join_all().await;
    wait_for("everyone online", || s.players.online() == N).await;
    assert_eq!(status_online(s.addr).await, (N as u64, 100));

    // Everyone lists everyone, themselves included, and sees all others.
    for c in &mut clients {
        let ids = c.ids();
        let (mut listed, mut seen) = (HashSet::new(), HashSet::new());
        c.until("the whole player list", |id, d| {
            if id == ids.player_info {
                listed.insert(info_uuid(d));
            } else if id == ids.add_entity {
                let mut r = Reader::new(d);
                r.varint().unwrap();
                let uuid = r.uuid().unwrap();
                assert!(listed.contains(&uuid), "listed before it appears");
                seen.insert(uuid);
            }
            listed.len() == N && seen.len() == N - 1
        })
        .await;
        assert!(!seen.contains(&crypto::offline_uuid(&c.name)));
    }

    // One moves: the 29 others are told, whatever their protocol.
    let mut mover = clients.pop().unwrap();
    send_move(&mut mover.conn, &mover.w, 3.5, -60.0, 0.5).await;
    for c in &mut clients {
        let ids = c.ids();
        let new_layout = c.w.v.layout.entity_path;
        c.until("the movement", |id, d| {
            if id != ids.entity_move {
                return false;
            }
            let mut r = Reader::new(d);
            r.varint().unwrap();
            if new_layout {
                r.varint().unwrap();
            }
            r.i16().unwrap() == 3 * 4096
        })
        .await;
    }

    // Chat reaches everyone, the sender included.
    let id = mover.ids().sb_chat;
    mover.send_text(id, "hello  world").await;
    mover
        .until_chat(&format!("<{}> hello world", mover.name))
        .await;
    for c in &mut clients {
        c.until_chat(&format!("<{}> hello world", mover.name)).await;
    }

    // A clean disconnect removes entity and list entry everywhere.
    let gone = crypto::offline_uuid(&mover.name);
    let name = mover.name.clone();
    drop(mover);
    for c in &mut clients {
        let ids = c.ids();
        let mut entity_removed = false;
        c.until("the removal", |id, d| {
            entity_removed |= id == ids.remove_entities;
            id == ids.player_info_remove && {
                let mut r = Reader::new(d);
                r.varint().unwrap();
                r.uuid().unwrap() == gone
            }
        })
        .await;
        assert!(entity_removed);
        c.until_chat(&format!("{name} left the game")).await;
    }

    // Everyone leaves: every place is free and nothing refers to the registry any more.
    drop(clients);
    wait_for("everyone gone", || s.players.online() == 0).await;
    assert_eq!(status_online(s.addr).await, (0, 100));
    let all: Vec<_> = (0..100).map(|_| s.players.reserve()).collect();
    assert!(all.iter().all(Option::is_some), "all places are free");
    drop(all);
    // Left: this test, the hub task and its hub, and the settings held by the accept loop.
    wait_for("connection tasks ended", || {
        Arc::strong_count(&s.players) == 4
    })
    .await;
    drop(s.tasks);
}

#[tokio::test]
async fn full_server_turns_players_away() {
    let s = serve(1).await;
    let first = Client::join(s.addr, "First", PROTOCOL).await;
    let mut second = handshake(s.addr, PROTOCOL, 2).await;
    send_login_start(&mut second, "Second").await;
    let (id, data) = recv(&mut second).await;
    assert_eq!(id, cb::LOGIN_DISCONNECT);
    assert!(Reader::new(&data).string(200).unwrap().contains("full"));

    // A version without a world is still sent away with its own message.
    let mut old = handshake(s.addr, 774, 2).await;
    send_login_start(&mut old, "Old").await;
    finish_login(&mut old, Some(256), 774).await;
    configure(&mut old, 774).await;

    drop(first);
    wait_for("place free", || s.players.reserve().is_some()).await;
    Client::join(s.addr, "Third", PROTOCOL).await;
}

#[tokio::test]
async fn bad_clients_never_leave_a_ghost() {
    let s = serve(10).await;
    let mut watcher = Client::join(s.addr, "Watcher", PROTOCOL).await;

    // A malformed packet, a malformed frame, illegal chat, and a flood.
    for (name, kind) in [("Bad1", 0), ("Bad2", 1), ("Bad3", 2), ("Bad4", 3)] {
        let mut c = Client::join(s.addr, name, 776).await;
        watcher.until_chat(&format!("{name} joined")).await;
        let ids = c.ids();
        match kind {
            0 => c.conn.send(&[ids.sb_move_pos as u8, 1, 2]).await.unwrap(),
            1 => {
                c.conn.queue_framed(&[0xff, 0xff, 0xff, 0xff, 0x0f]);
                c.conn.flush().await.unwrap();
            }
            2 => c.send_text(ids.sb_chat, "a\u{a7}cb").await,
            _ => {
                for _ in 0..60 {
                    let mut b = Body::default();
                    b.start(ids.sb_command).string("nope");
                    c.conn.queue(b.as_bytes());
                }
                c.conn.flush().await.unwrap();
            }
        }
        watcher.until_chat(&format!("{name} left the game")).await;
        if kind >= 2 {
            let want = if kind == 2 { "Illegal" } else { "spamming" };
            c.until("the reason", |id, d| {
                id == ids.disconnect && String::from_utf8_lossy(d).contains(want)
            })
            .await;
        }
    }
    wait_for("only the watcher", || s.players.online() == 1).await;
}

#[tokio::test]
async fn commands_answer_only_the_sender() {
    let s = serve(10).await;
    let mut a = Client::join(s.addr, "Alice", PROTOCOL).await;
    let mut b = Client::join(s.addr, "Bob", 775).await;
    a.until_chat("Bob joined").await;
    let cmd = a.ids().sb_command;
    a.send_text(cmd, "list").await;
    a.until_chat("There are 2 of a max of 10 players online: Alice, Bob")
        .await;
    for (line, answer) in [
        ("ping", "Pong!"),
        ("help", "/list: "),
        ("stop now", "Unknown command"),
    ] {
        a.send_text(cmd, line).await;
        a.until_chat(answer).await;
    }
    let chat = a.ids().sb_chat;
    a.send_text(chat, "done").await;
    let id = b.ids().system_chat;
    b.until("the chat line", |i, d| {
        let text = String::from_utf8_lossy(d);
        assert!(!text.contains("Pong") && !text.contains("There are"));
        i == id && text.contains("<Alice> done")
    })
    .await;
}

/// Packets of the game, as each protocol's client sends them.
impl Client {
    async fn send(&mut self, id: i32, write: impl FnOnce(&mut Body)) {
        let mut b = Body::default();
        write(b.start(id));
        self.conn.send(b.as_bytes()).await.unwrap();
    }

    async fn dig(&mut self, step: i32, p: BlockPos, seq: i32) {
        // 26.3 has one more action after "start".
        let step = step + (step > 0 && self.w.v.layout.new_actions) as i32;
        let id = self.ids().sb_player_action;
        self.send(id, |b| {
            b.varint(step).i64(packed(p)).u8(1).varint(seq);
        })
        .await;
    }

    async fn place(&mut self, on: BlockPos, seq: i32) {
        let id = self.ids().sb_use_item_on;
        self.send(id, |b| {
            b.varint(0).i64(packed(on)).varint(1);
            b.f32(0.5).f32(1.0).f32(0.5);
            b.bool(false).bool(false).varint(seq);
        })
        .await;
    }

    async fn walk(&mut self, [x, y, z]: [f64; 3], on_ground: bool) {
        let id = self.ids().sb_move_pos;
        self.send(id, |b| {
            b.f64(x).f64(y).f64(z).u8(on_ground as u8);
        })
        .await;
    }

    async fn until_block(&mut self, p: BlockPos, want: BlockState) {
        let (id, state) = (self.ids().block_update, self.w.v.data.state(want.0));
        self.until(&format!("{want:?} at {p:?}"), |i, d| {
            let mut r = Reader::new(d);
            i == id && r.i64().unwrap() == packed(p) && r.varint().unwrap() == state
        })
        .await;
    }

    async fn until_id(&mut self, what: &str, id: i32) -> Vec<u8> {
        let mut found = Vec::new();
        self.until(what, |i, d| {
            found = d.to_vec();
            i == id
        })
        .await;
        found
    }
}

fn packed(p: BlockPos) -> i64 {
    (p.x as i64 & 0x3ff_ffff) << 38 | (p.z as i64 & 0x3ff_ffff) << 12 | p.y as i64 & 0xfff
}

/// The core of the game in a generated world, with one player per protocol: dig, pick
/// up, place, throw, fall, die, come back and change the game mode.
#[tokio::test]
async fn survival_in_a_generated_world() {
    let world = config::World {
        seed: config::Seed(7),
        folder: new_folder(),
        operators: vec!["admin".into()],
        ..Default::default()
    };
    let s = serve_world(10, GameMode::Survival, &world).await;
    let mut a = Client::join(s.addr, "Admin", 777).await;
    let mut b = Client::join(s.addr, "Bob", 775).await;
    let mut c = Client::join(s.addr, "Cat", 776).await;
    assert_eq!(a.w.spawn, b.w.spawn);
    c.until_id("the inventory", c.ids().container_set_content)
        .await;
    let at = c.until_id("health", c.ids().set_health).await;
    assert_eq!(Reader::new(&at).f32().unwrap(), 20.0);

    // Dig the ground next to the spawn point: one block of dirt.
    let w = s.players.world.clone();
    let feet = BlockPos::at(a.w.spawn);
    let ground = BlockPos::new(feet.x + 1, w_surface(&w, feet.x + 1, feet.z), feet.z);
    let old = w.block(ground);
    assert!(old.block().is_soil(), "{old:?} at the spawn point");
    a.dig(0, ground, 1).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    a.dig(2, ground, 2).await;
    a.until_block(ground, BlockState::AIR).await;
    a.until_id("the answer", a.ids().block_changed_ack).await;
    for other in [&mut b, &mut c] {
        other.until_block(ground, BlockState::AIR).await;
        other
            .until_id("the dropped dirt", other.ids().add_entity)
            .await;
    }
    assert!(w.block(ground).is_air());

    // Whoever comes later gets the changed chunk.
    let mut late = Client::join(s.addr, "Late", 777).await;
    late.until_id("the world", late.ids().set_health).await;
    drop(late);

    // It lies one block away: step closer, and it is picked up by one of the three.
    let got = |ids: versions::Ids| ids.take_item_entity;
    a.walk([ground.x as f64 + 0.5, ground.y as f64, a.w.spawn[2]], true)
        .await;
    let taken = a.until_id("picking it up", got(a.ids())).await;
    let mut r = Reader::new(&taken);
    r.varint().unwrap();
    r.varint().unwrap();
    assert_eq!(r.varint().unwrap(), 1, "one block of dirt");

    // Creative mode by command: takes any item, places at once.
    let cmd = a.ids().sb_command;
    a.walk(a.w.spawn, true).await;
    for (who, name) in [("", "Your"), (" bob", "Bob"), (" cat", "Cat")] {
        a.send_text(cmd, &format!("gamemode creative{who}")).await;
        a.until_chat(name).await;
    }
    b.until_id("creative mode", b.ids().player_abilities).await;
    let other = b.ids().sb_command;
    b.send_text(other, "gamemode survival").await;
    b.until_chat("Unknown command").await;
    let clients = [&mut a, &mut b, &mut c];
    for (i, p) in clients.into_iter().enumerate() {
        let id = p.ids().sb_set_creative_mode_slot;
        let gold = p.w.v.data.item(item::GOLD_BLOCK.0);
        p.send(id, |b| {
            b.bytes(&36i16.to_be_bytes());
            b.varint(64).varint(gold).varint(0).varint(0);
        })
        .await;
        // Down into the hole, then on top of each other.
        let on = BlockPos::new(ground.x, ground.y - 1 + i as i32, ground.z);
        p.place(on, 5 + i as i32).await;
        let placed = BlockPos::new(on.x, on.y + 1, on.z);
        p.until_block(placed, block::GOLD_BLOCK.state()).await;
        assert_eq!(w.block(placed).block(), block::GOLD_BLOCK);
    }
    let top = BlockPos::new(ground.x, ground.y + 2, ground.z);
    a.until_block(top, block::GOLD_BLOCK.state()).await;
    b.until_block(top, block::GOLD_BLOCK.state()).await;

    // Mortal again, then off a tower: hurt, dead, and alive again at the spawn.
    a.send_text(cmd, "gamemode adventure cat").await;
    c.until_chat("adventure").await;
    let [x, y, z] = c.w.spawn;
    let fall = |h: i32| (1..=h).rev().map(move |d| [x, y + d as f64 - 1.0, z]);
    c.walk([x, y + 8.0, z], false).await;
    for p in fall(8) {
        c.walk(p, p[1] == y).await;
    }
    let hurt = c.until_id("damage", c.ids().damage_event).await;
    let falling = c.w.v.data.registry("minecraft:damage_type").unwrap();
    let mut r = Reader::new(&hurt);
    r.varint().unwrap();
    assert_eq!(
        falling.index_of("minecraft:fall"),
        Some(r.varint().unwrap())
    );
    a.until_id("seeing it", a.ids().damage_event).await;
    let health = c.until_id("less health", c.ids().set_health).await;
    assert!(Reader::new(&health).f32().unwrap() < 20.0);
    for h in [8, 8, 8, 8] {
        // Nobody is hurt twice within half a second.
        tokio::time::sleep(Duration::from_millis(600)).await;
        c.walk([x, y + h as f64, z], false).await;
        for p in fall(h) {
            c.walk(p, p[1] == y).await;
        }
    }
    c.until_id("the death screen", c.ids().player_combat_kill)
        .await;
    a.until_chat("Cat hit the ground too hard").await;
    let id = c.ids().sb_client_command;
    c.send(id, |b| {
        b.varint(0);
    })
    .await;
    let life = c.until_id("a new life", c.ids().respawn).await;
    let mut r = Reader::new(&life);
    r.varint().unwrap();
    r.string(256).unwrap();
    r.i64().unwrap();
    assert_eq!(
        r.u8().unwrap(),
        GameMode::Adventure as u8,
        "not the default"
    );
    let pos = c.until_id("a place", c.ids().player_position).await;
    c.w.teleport_id = Reader::new(&pos).varint().unwrap();
    accept_teleport(&mut c.conn, &c.w).await;
    let health = c.until_id("full health", c.ids().set_health).await;
    assert_eq!(Reader::new(&health).f32().unwrap(), 20.0);
    a.until_id("Cat again", a.ids().add_entity).await;

    // Too far for one step: put back.
    c.walk([x + 30.0, y, z], true).await;
    c.until_id("being put back", c.ids().player_position).await;
}

/// The highest solid block of a column.
fn w_surface(w: &World, x: i32, z: i32) -> i32 {
    let solid = |y: &i32| w.block(BlockPos::new(x, *y, z)).sturdy_top();
    (0..200).rev().find(solid).unwrap()
}

/// Every packet of the game with random contents: errors and disconnects are fine, a
/// panic or a hanging server is not.
#[tokio::test]
async fn random_game_packets_never_break_the_server() {
    let s = serve(10).await;
    let mut watcher = Client::join(s.addr, "Watcher", PROTOCOL).await;
    let mut n = 0x9e37_79b9u32;
    let mut random = move || {
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        n
    };
    for round in 0..24 {
        let mut c = Client::join(s.addr, &format!("R{round}"), 775 + round % 3).await;
        let ids = c.ids();
        let game = [
            ids.sb_player_action,
            ids.sb_player_command,
            ids.sb_player_abilities,
            ids.sb_use_item,
            ids.sb_use_item_on,
            ids.sb_set_carried_item,
            ids.sb_set_creative_mode_slot,
            ids.sb_container_click,
            ids.sb_container_close,
            ids.sb_client_command,
            ids.sb_change_game_mode,
            ids.sb_pick_item_from_block,
            ids.sb_player_input,
            ids.sb_swing,
        ];
        for _ in 0..40 {
            let mut b = Body::default();
            b.start(game[random() as usize % game.len()]);
            for _ in 0..random() % 40 {
                // Small numbers get past more checks.
                let r = random();
                b.u8(if r & 0x100 == 0 { r as u8 & 7 } else { r as u8 });
            }
            c.conn.queue(b.as_bytes());
        }
        _ = c.conn.flush().await;
    }
    let chat = watcher.ids().sb_chat;
    watcher.send_text(chat, "still here").await;
    watcher.until_chat("<Watcher> still here").await;
    wait_for("the others left", || s.players.online() == 1).await;
}

/// The console on a real server: whoever is made an operator gets the command, a kick
/// carries its reason, and stopping sends the rest away without a wait.
#[tokio::test]
async fn the_console_rules_the_server() {
    use crate::console::HubCommand;
    let s = serve(10).await;
    let console = async |c: HubCommand| {
        let p = s.players.clone();
        let answer = tokio::task::spawn_blocking(move || p.console(c));
        assert_eq!(answer.await.unwrap().as_deref(), Some(""));
    };
    let has = |d: &[u8], text: &str| d.windows(text.len()).any(|w| w == text.as_bytes());
    let mut clients = Vec::new();
    for (name, protocol) in [("A", 775), ("B", 776), ("C", 777)] {
        clients.push(Client::join(s.addr, name, protocol).await);
    }
    wait_for("everyone", || s.players.online() == 3).await;
    for c in &mut clients {
        let ids = c.ids();
        c.until("the commands", |i, d| {
            i == ids.commands && has(d, "list") && !has(d, "gamemode")
        })
        .await;
        console(HubCommand::Op(c.name.clone())).await;
        c.until("the operator's commands", |i, d| {
            i == ids.commands && has(d, "gamemode")
        })
        .await;
        c.until_chat("You are now an operator.").await;
        c.send_text(ids.sb_command, "gamemode survival").await;
        c.until_chat("Your game mode is now survival.").await;
    }
    console(HubCommand::Say("dinner".into())).await;
    for c in &mut clients {
        c.until_chat("dinner").await;
    }

    let mut a = clients.remove(0);
    console(HubCommand::Kick("a".into(), Some("be nice".into()))).await;
    let id = a.ids().disconnect;
    a.until("the reason", |i, d| i == id && has(d, "be nice"))
        .await;
    drop(a);

    let players = s.players.clone();
    let stop = tokio::spawn(async move { players.shut_down().await });
    for mut c in clients {
        let id = c.ids().disconnect;
        c.until("the goodbye", |i, d| i == id && has(d, "Server closed"))
            .await;
    }
    let started = Instant::now();
    stop.await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
}
