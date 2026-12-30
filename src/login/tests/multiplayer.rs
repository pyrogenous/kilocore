//! Many clients on one real server: TCP accept loop, login, the hub and Play.

use super::*;
use crate::net::packets;
use crate::play::PlaySettings;
use crate::players::Players;
use crate::server::{self, Shared};
use crate::status::StatusCache;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Instant;

struct Server {
    addr: SocketAddr,
    players: Arc<Players>,
    tasks: tokio::task::JoinSet<()>,
}

async fn serve(max: i32) -> Server {
    let mut play = PlaySettings::for_tests(2, Duration::from_secs(5));
    play.max_players = max;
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
        login: LoginSettings::new(&login, play),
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
        let w = join_world(&mut conn, protocol, 2).await;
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
    // Left: this test, the hub task and the settings held by the accept loop.
    wait_for("connection tasks ended", || {
        Arc::strong_count(&s.players) == 3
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
