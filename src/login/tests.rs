//! End-to-end login tests: a scripted client against `run` over real TCP, with a
//! fake session server for online mode.

use super::*;
use crate::net::login::clientbound as cb;
use crate::net::{play as play_pkt, versions};
use rsa::pkcs8::DecodePublicKey;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

mod multiplayer;

/// 26.3, the newest layout: Session ID in Login Success and shifted config IDs.
const PROTOCOL: i32 = 777;

/// For a world of its own. Temporary folders are left to the system.
fn new_folder() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("kilocore-tests");
    dir.join(format!("{}-{n}", std::process::id()))
}

fn flat_world() -> config::World {
    config::World {
        generator: config::Generator::Flat,
        folder: new_folder(),
        operators: vec!["Admin".into()],
        features: config::Features::QUIET,
        ..Default::default()
    }
}

fn settings(online: bool, threshold: i32, session_server: &str) -> LoginSettings {
    LoginSettings::new(
        &config::Login {
            online_mode: online,
            compression_threshold: threshold,
            timeout_ms: 5000,
            session_server: session_server.into(),
            disconnect_message: "&aBye".into(),
        },
        &flat_world(),
        crate::play::PlaySettings::for_tests(2, Duration::from_secs(10)),
    )
    .unwrap()
}

/// Starts `run` on one accepted connection; returns the client side.
async fn start(s: LoginSettings, protocol: i32) -> (Conn, tokio::task::JoinHandle<io::Result<()>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, peer) = l.accept().await.unwrap();
        run(Conn::from_stream(stream), peer, protocol, &s).await
    });
    let client = Conn::from_stream(TcpStream::connect(addr).await.unwrap());
    (client, server)
}

async fn recv(c: &mut Conn) -> (i32, Vec<u8>) {
    let frame = c.read_packet().await.unwrap().expect("server closed early");
    let (id, mut r) = split_id(frame).unwrap();
    (id, r.rest().to_vec())
}

async fn send_login_start(c: &mut Conn, name: &str) {
    let mut b = Body::default();
    b.start(serverbound::LOGIN_START).string(name).uuid(7);
    c.send(b.as_bytes()).await.unwrap();
}

/// Set Compression (if expected) and Login Success; returns the profile UUID and name.
/// Decodes Login Success field by field for `protocol` and fails on missing or
/// leftover bytes, which is what makes a vanilla client reject the packet.
async fn finish_login(c: &mut Conn, threshold: Option<usize>, protocol: i32) -> (u128, String) {
    if let Some(t) = threshold {
        let (id, data) = recv(c).await;
        assert_eq!(id, cb::SET_COMPRESSION);
        assert_eq!(Reader::new(&data).varint().unwrap() as usize, t);
        c.enable_compression(t);
    }
    let (id, data) = recv(c).await;
    assert_eq!(id, cb::LOGIN_SUCCESS);
    let mut r = Reader::new(&data);
    let uuid = r.uuid().unwrap();
    let name = r.string(16).unwrap().to_owned();
    let properties = r.varint().unwrap();
    assert!((0..=16).contains(&properties));
    for _ in 0..properties {
        r.string(64).unwrap();
        r.string(32767).unwrap();
        if r.bool().unwrap() {
            r.string(1024).unwrap();
        }
    }
    if matches!(protocol, 766 | 767) {
        assert!(!r.bool().unwrap(), "strict error handling");
    }
    if protocol >= pkt::SESSION_ID_PROTOCOL {
        r.uuid().unwrap();
    }
    assert_eq!(
        r.remaining(),
        0,
        "Login Success for protocol {protocol} has leftover bytes"
    );
    (uuid, name)
}

/// Login Acknowledged, then Configuration up to the client's Known Packs answer
/// (`shares`: how many packs the client says it has).
async fn configure_until_known_packs(c: &mut Conn, protocol: i32, shares: bool) {
    let mut b = Body::default();
    c.send(b.start(serverbound::LOGIN_ACKNOWLEDGED).as_bytes())
        .await
        .unwrap();
    // What a vanilla client sends on entering Configuration.
    b.start(serverbound::CONFIG_PLUGIN_MESSAGE)
        .string("minecraft:brand")
        .string("vanilla");
    c.queue(b.as_bytes());
    b.start(serverbound::CLIENT_INFORMATION)
        .string("en_us")
        .bytes(&[12, 0, 1, 0x7f, 1, 0, 1, 0]);
    c.send(b.as_bytes()).await.unwrap();

    let (id, data) = recv(c).await;
    assert_eq!(id, cb::CONFIG_PLUGIN_MESSAGE);
    let mut r = Reader::new(&data);
    assert_eq!(r.string(64).unwrap(), "minecraft:brand");
    assert_eq!(r.string(64).unwrap(), "kilocore");
    assert_eq!(recv(c).await.0, cb::feature_flags(protocol));
    let (id, data) = recv(c).await;
    assert_eq!(id, cb::select_known_packs(protocol));
    let mut r = Reader::new(&data);
    let names = pkt::version_names(protocol);
    assert_eq!(r.varint().unwrap(), names.len() as i32);
    let mut version = String::new();
    for name in names {
        assert_eq!(r.string(64).unwrap(), "minecraft");
        assert_eq!(r.string(64).unwrap(), "core");
        version = r.string(64).unwrap().to_owned();
        assert_eq!(&version, name);
    }
    // Like a real client: confirm only its own (newest) version.

    b.start(serverbound::KNOWN_PACKS);
    if shares {
        b.varint(1)
            .string("minecraft")
            .string("core")
            .string(&version);
    } else {
        b.varint(0);
    }
    c.send(b.as_bytes()).await.unwrap();
}

/// Configuration ending in a Disconnect (no world for this client); returns the reason.
async fn configure(c: &mut Conn, protocol: i32) -> Vec<u8> {
    configure_until_known_packs(c, protocol, true).await;
    expect_config_disconnect(c).await
}

async fn expect_config_disconnect(c: &mut Conn) -> Vec<u8> {
    let (id, reason) = recv(c).await;
    assert_eq!(id, cb::CONFIG_DISCONNECT);
    assert!(
        c.read_packet().await.unwrap().is_none(),
        "server closes after disconnecting"
    );
    reason
}

/// What the client knows after joining: the version and the spawn teleport id.
struct InWorld {
    v: &'static versions::Version,
    teleport_id: i32,
    spawn: [f64; 3],
}

/// Configuration with registries, Finish Configuration, then the start of Play:
/// Join Game, the spawn position, "waiting for chunks" and the first chunk batch.
async fn join_world(c: &mut Conn, protocol: i32, view: i32) -> InWorld {
    let w = join_any_world(c, protocol, view).await;
    assert_eq!(w.spawn, [0.5, -60.0, 0.5], "standing on the grass layer");
    w
}

async fn join_any_world(c: &mut Conn, protocol: i32, view: i32) -> InWorld {
    configure_until_known_packs(c, protocol, true).await;
    let v = versions::get(protocol).unwrap();
    let ids = v.data.ids;
    for want in v.data.registries {
        let (id, data) = recv(c).await;
        assert_eq!(id, ids.cfg_registry_data);
        let mut r = Reader::new(&data);
        assert_eq!(r.string(256).unwrap(), want.id);
        assert_eq!(r.varint().unwrap() as usize, want.entries.len());
        for e in want.entries {
            assert_eq!(r.string(256).unwrap(), *e);
            assert!(!r.bool().unwrap(), "entries are sent without data");
        }
        assert_eq!(r.remaining(), 0);
    }
    let (id, data) = recv(c).await;
    assert_eq!(id, ids.cfg_update_tags);
    assert_eq!(data, v.data.tags, "tags for {}", v.data.name);
    let (id, data) = recv(c).await;
    assert_eq!(id, ids.cfg_finish);
    assert!(data.is_empty());
    let mut b = Body::default();
    c.send(b.start(ids.cfg_sb_finish).as_bytes()).await.unwrap();

    // Play.
    let (id, data) = recv(c).await;
    assert_eq!(id, ids.login);
    let mut r = Reader::new(&data);
    assert!(r.i32().unwrap() > 0, "entity id");
    assert!(!r.bool().unwrap());
    assert_eq!(r.varint().unwrap(), 1);
    assert_eq!(r.string(256).unwrap(), "minecraft:overworld");
    r.varint().unwrap();
    assert_eq!(r.varint().unwrap(), view);

    let (id, data) = recv(c).await;
    assert_eq!(id, ids.player_position);
    let mut r = Reader::new(&data);
    let teleport_id = r.varint().unwrap();
    let spawn = [r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()];

    let (id, data) = recv(c).await;
    assert_eq!(id, ids.game_event);
    assert_eq!(data[0], play_pkt::EVENT_LEVEL_CHUNKS_LOAD_START);

    let own = (spawn[0] as i32 >> 4, spawn[2] as i32 >> 4);
    let chunks = expect_chunks(c, v, own).await;
    assert_eq!(chunks.len() as i32, (2 * view + 1).pow(2));
    assert_eq!(chunks[0], own, "the player's chunk comes first");
    InWorld {
        v,
        teleport_id,
        spawn,
    }
}

/// Chunk center, forgets, then one batch; returns the chunks in the batch.
async fn expect_chunks(c: &mut Conn, v: &versions::Version, center: (i32, i32)) -> Vec<(i32, i32)> {
    let ids = v.data.ids;
    let (id, data) = recv(c).await;
    assert_eq!(id, ids.chunk_center);
    let mut r = Reader::new(&data);
    assert_eq!((r.varint().unwrap(), r.varint().unwrap()), center);
    let mut id = recv(c).await;
    while id.0 == ids.forget_chunk {
        id = recv(c).await;
    }
    assert_eq!(id.0, ids.chunk_batch_start);
    let mut got = Vec::new();
    loop {
        let (id, data) = recv(c).await;
        if id == ids.chunk_batch_finished {
            assert_eq!(Reader::new(&data).varint().unwrap() as usize, got.len());
            return got;
        }
        assert_eq!(id, ids.chunk);
        let mut r = Reader::new(&data);
        got.push((r.i32().unwrap(), r.i32().unwrap()));
        assert!(r.remaining() > 50_000, "full chunk with light");
    }
}

#[tokio::test]
async fn offline_login_with_compression_joins_the_world() {
    let (mut c, server) = start(settings(false, 64, ""), PROTOCOL).await;
    send_login_start(&mut c, "Steve").await;
    let (uuid, name) = finish_login(&mut c, Some(64), PROTOCOL).await;
    assert_eq!(name, "Steve");
    assert_eq!(uuid, crypto::offline_uuid("Steve"));
    join_world(&mut c, PROTOCOL, 2).await;
    drop(c);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn offline_login_without_compression_joins_the_world() {
    let (mut c, server) = start(settings(false, -1, ""), PROTOCOL).await;
    send_login_start(&mut c, "Alex").await;
    finish_login(&mut c, None, PROTOCOL).await;
    join_world(&mut c, PROTOCOL, 2).await;
    drop(c);
    server.await.unwrap().unwrap();
}

/// 1.20.5 to 1.21.11 log in and end at the configured Disconnect; 26.x join.
#[tokio::test]
async fn every_supported_protocol_logs_in() {
    for protocol in [766, 767, 768, 774] {
        let (mut c, server) = start(settings(false, 256, ""), protocol).await;
        send_login_start(&mut c, "Steve").await;
        finish_login(&mut c, Some(256), protocol).await;
        let reason = configure(&mut c, protocol).await;
        let mut expected = Vec::new();
        nbt::write_text(&text::to_component("&aBye"), &mut expected);
        assert_eq!(reason, expected);
        drop(c); // lets the server's close() finish without waiting out its drain
        server.await.unwrap().unwrap();
    }
    for protocol in [775, 776, 777] {
        let (mut c, server) = start(settings(false, 256, ""), protocol).await;
        send_login_start(&mut c, "Steve").await;
        finish_login(&mut c, Some(256), protocol).await;
        join_world(&mut c, protocol, 2).await;
        drop(c);
        server.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn client_without_the_vanilla_pack_is_disconnected() {
    let (mut c, server) = start(settings(false, -1, ""), PROTOCOL).await;
    send_login_start(&mut c, "Steve").await;
    finish_login(&mut c, None, PROTOCOL).await;
    configure_until_known_packs(&mut c, PROTOCOL, false).await;
    expect_config_disconnect(&mut c).await;
    drop(c);
    server.await.unwrap().unwrap();
}

/// Logs in offline with `s` on 26.3 and joins the world.
async fn joined(s: LoginSettings) -> (Conn, InWorld, tokio::task::JoinHandle<io::Result<()>>) {
    let view = s.play.view_distance;
    let (mut c, server) = start(s, PROTOCOL).await;
    send_login_start(&mut c, "Steve").await;
    finish_login(&mut c, Some(256), PROTOCOL).await;
    let w = join_world(&mut c, PROTOCOL, view).await;
    (c, w, server)
}

fn play_settings(keep_alive_ms: u64) -> LoginSettings {
    let mut s = settings(false, 256, "");
    s.play = crate::play::PlaySettings::for_tests(2, Duration::from_millis(keep_alive_ms));
    s
}

async fn send_move(c: &mut Conn, w: &InWorld, x: f64, y: f64, z: f64) {
    let mut b = Body::default();
    b.start(w.v.data.ids.sb_move_pos).f64(x).f64(y).f64(z).u8(1);
    c.send(b.as_bytes()).await.unwrap();
}

async fn accept_teleport(c: &mut Conn, w: &InWorld) {
    let mut b = Body::default();
    b.start(w.v.data.ids.sb_accept_teleport)
        .varint(w.teleport_id);
    if w.v.layout.teleport_ack_has_position {
        b.f64(w.spawn[0])
            .f64(w.spawn[1])
            .f64(w.spawn[2])
            .f32(0.0)
            .f32(0.0);
    }
    c.send(b.as_bytes()).await.unwrap();
}

async fn expect_play_disconnect(c: &mut Conn, w: &InWorld, text_part: &str) {
    let (id, reason) = recv(c).await;
    assert_eq!(id, w.v.data.ids.disconnect);
    assert!(
        String::from_utf8_lossy(&reason).contains(text_part),
        "{:?}",
        String::from_utf8_lossy(&reason)
    );
    assert!(c.read_packet().await.unwrap().is_none());
}

/// What follows a step over a chunk border: the chunks that are forgotten and, if
/// some are expected, the new ones; both sorted.
async fn view_change(
    c: &mut Conn,
    w: &InWorld,
    expect_new: bool,
) -> (Vec<(i32, i32)>, Vec<(i32, i32)>) {
    let ids = w.v.data.ids;
    assert_eq!(recv(c).await.0, ids.chunk_center);
    let (mut forgotten, mut new) = (Vec::new(), Vec::new());
    if !expect_new {
        return (forgotten, new);
    }
    loop {
        let (id, data) = recv(c).await;
        let mut r = Reader::new(&data);
        if id == ids.chunk_batch_finished {
            break;
        } else if id == ids.forget_chunk {
            let pos = r.i64().unwrap() as u64;
            forgotten.push((pos as u32 as i32, (pos >> 32) as u32 as i32));
        } else if id == ids.chunk {
            new.push((r.i32().unwrap(), r.i32().unwrap()));
        } else {
            assert_eq!(id, ids.chunk_batch_start);
        }
    }
    forgotten.sort();
    new.sort();
    (forgotten, new)
}

/// Configuration, Finish Configuration, Join Game, chunks, then movement across chunk
/// borders (new chunks streamed, old ones kept for a while) and Keep-Alive.
#[tokio::test]
async fn play_streams_chunks_and_keeps_alive() {
    let (mut c, w, server) = joined(play_settings(500)).await;
    let ids = w.v.data.ids;

    // Movement before the teleport is confirmed is ignored: no chunks follow.
    send_move(&mut c, &w, 40.0, -60.0, 0.5).await;
    accept_teleport(&mut c, &w).await;

    let column = |x: i32| (-2..=2).map(|z| (x, z)).collect::<Vec<_>>();
    // Each step east brings one new column. The client keeps two behind the view.
    for (x, forgotten) in [(1, None), (2, None), (3, Some(-2)), (4, Some(-1))] {
        send_move(&mut c, &w, x as f64 * 16.0 + 1.0, -60.0, 0.5).await;
        let (gone, new) = view_change(&mut c, &w, true).await;
        assert_eq!(gone, forgotten.map_or(Vec::new(), column), "at {x}");
        assert_eq!(new, column(x + 2));
    }
    // Back over the ones it kept: nothing is sent until the first that is gone.
    for (x, new) in [(3, None), (2, None), (1, Some(-1))] {
        send_move(&mut c, &w, x as f64 * 16.0 + 1.0, -60.0, 0.5).await;
        let (gone, got) = view_change(&mut c, &w, new.is_some()).await;
        assert_eq!(got, new.map_or(Vec::new(), column), "back at {x}");
        assert_eq!(gone, if x == 1 { column(6) } else { Vec::new() });
    }

    // Keep-Alive: answer two in a row.
    for _ in 0..2 {
        let (id, data) = recv(&mut c).await;
        assert_eq!(id, ids.keep_alive);
        let challenge = Reader::new(&data).i64().unwrap();
        let mut b = Body::default();
        b.start(ids.sb_keep_alive).i64(challenge);
        c.send(b.as_bytes()).await.unwrap();
    }
    drop(c);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn unanswered_or_wrong_keep_alive_disconnects() {
    let (mut c, w, server) = joined(play_settings(50)).await;
    assert_eq!(recv(&mut c).await.0, w.v.data.ids.keep_alive);
    expect_play_disconnect(&mut c, &w, "Timed out").await;
    server.await.unwrap().unwrap();

    let (mut c, w, server) = joined(play_settings(50)).await;
    assert_eq!(recv(&mut c).await.0, w.v.data.ids.keep_alive);
    let mut b = Body::default();
    b.start(w.v.data.ids.sb_keep_alive).i64(-5);
    c.send(b.as_bytes()).await.unwrap();
    expect_play_disconnect(&mut c, &w, "Timed out").await;
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn invalid_or_malformed_movement_never_panics() {
    let (mut c, w, server) = joined(play_settings(10_000)).await;
    accept_teleport(&mut c, &w).await;
    send_move(&mut c, &w, f64::NAN, -60.0, 0.0).await;
    expect_play_disconnect(&mut c, &w, "Invalid move").await;
    server.await.unwrap().unwrap();

    let (mut c, w, server) = joined(play_settings(10_000)).await;
    accept_teleport(&mut c, &w).await;
    let mut b = Body::default();
    b.start(w.v.data.ids.sb_move_pos).f64(1.0); // truncated
    c.send(b.as_bytes()).await.unwrap();
    assert!(server.await.unwrap().is_err());
}

#[tokio::test]
async fn rejects_old_protocols_and_bad_names() {
    let (mut c, server) = start(settings(false, -1, ""), 765).await;
    let (id, data) = recv(&mut c).await;
    assert_eq!(id, cb::LOGIN_DISCONNECT);
    assert!(
        Reader::new(&data)
            .string(32767)
            .unwrap()
            .contains("Outdated")
    );
    server.await.unwrap().unwrap();

    let (mut c, server) = start(settings(false, -1, ""), PROTOCOL).await;
    send_login_start(&mut c, "bad name").await;
    assert_eq!(recv(&mut c).await.0, cb::LOGIN_DISCONNECT);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn malformed_login_start_is_an_error_not_a_panic() {
    // Packet bodies: no name, name length over the limit, wrong packet id, truncated name.
    for bad in [
        &[0x00][..],
        &[0x00, 0x7f],
        &[0x05, 0x00],
        &[0x00, 0x11, 0x41],
    ] {
        let (mut c, server) = start(settings(false, -1, ""), PROTOCOL).await;
        c.queue(bad);
        c.flush().await.unwrap();
        drop(c);
        assert!(server.await.unwrap().is_err(), "{bad:?}");
    }
}

/// A one-shot HTTP server answering `hasJoined`; returns its URL and the request line.
async fn fake_session_server(
    status: u16,
    body: String,
) -> (String, tokio::task::JoinHandle<String>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 1024];
        while !req.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = s.read(&mut buf).await.unwrap();
            assert!(n > 0);
            req.extend_from_slice(&buf[..n]);
        }
        let reply = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(reply.as_bytes()).await.unwrap();
        let text = String::from_utf8_lossy(&req).into_owned();
        text.lines().next().unwrap_or_default().to_owned()
    });
    (url, task)
}

/// Client half of the encryption handshake. Returns the secret it chose and the
/// server hash it would send to the session server.
async fn encrypt(c: &mut Conn, corrupt_token: bool) -> String {
    let (id, data) = recv(c).await;
    assert_eq!(id, cb::ENCRYPTION_REQUEST);
    let mut r = Reader::new(&data);
    assert_eq!(r.string(20).unwrap(), "");
    let der = r.prefixed("key", 1024).unwrap().to_vec();
    let mut token = r.prefixed("token", 16).unwrap().to_vec();
    assert!(r.bool().unwrap(), "should authenticate");
    if corrupt_token {
        token[0] ^= 0xff;
    }
    let key = rsa::PublicKey::from_public_key_der(&der).unwrap();
    let secret = crypto::random::<16>();
    let mut b = Body::default();
    b.start(serverbound::ENCRYPTION_RESPONSE)
        .prefixed(&key.pkcs1v15_encrypt(&secret).unwrap())
        .prefixed(&key.pkcs1v15_encrypt(&token).unwrap());
    c.send(b.as_bytes()).await.unwrap();
    c.enable_encryption(&secret);
    crypto::server_hash("", &secret, &der)
}

#[tokio::test]
async fn online_login_encrypts_and_verifies_with_session_server() {
    let id = "069a79f444e94726a5befca90e38aaf5";
    let profile = format!(
        r#"{{"id":"{id}","name":"Notch","properties":[{{"name":"textures","value":"dGV4","signature":"c2ln"}}]}}"#
    );
    let (url, session) = fake_session_server(200, profile).await;
    let (mut c, server) = start(settings(true, 256, &url), PROTOCOL).await;
    send_login_start(&mut c, "Notch").await;
    let hash = encrypt(&mut c, false).await;

    let (uuid, name) = finish_login(&mut c, Some(256), PROTOCOL).await;
    assert_eq!(format!("{uuid:032x}"), id);
    assert_eq!(name, "Notch");
    let request = session.await.unwrap();
    assert!(
        request.starts_with(&format!(
            "GET /session/minecraft/hasJoined?username=Notch&serverId={hash} "
        )),
        "{request}"
    );
    join_world(&mut c, PROTOCOL, 2).await;
    drop(c);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn online_login_rejects_unverified_players() {
    let (url, _session) = fake_session_server(204, String::new()).await;
    let (mut c, server) = start(settings(true, 256, &url), PROTOCOL).await;
    send_login_start(&mut c, "Cracked").await;
    encrypt(&mut c, false).await;
    // The disconnect is already encrypted, and sent before compression is enabled.
    let (id, data) = recv(&mut c).await;
    assert_eq!(id, cb::LOGIN_DISCONNECT);
    assert!(
        Reader::new(&data)
            .string(32767)
            .unwrap()
            .contains("Failed to verify")
    );
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn online_login_drops_a_wrong_verify_token() {
    let (mut c, server) = start(settings(true, 256, "http://127.0.0.1:9"), PROTOCOL).await;
    send_login_start(&mut c, "Mallory").await;
    encrypt(&mut c, true).await;
    let err = server.await.unwrap().unwrap_err();
    assert!(err.to_string().contains("verify token"), "{err}");
}

#[test]
fn helpers() {
    assert_eq!(percent_encode("a_b C&"), "a_b%20C%26");
    assert_eq!(
        parse_uuid("069a79f4-44e9-4726-a5be-fca90e38aaf5"),
        Some(0x069a79f444e94726a5befca90e38aaf5)
    );
    assert_eq!(parse_uuid("xyz"), None);
    assert_eq!(
        uuid_string(0x069a79f444e94726a5befca90e38aaf5),
        "069a79f4-44e9-4726-a5be-fca90e38aaf5"
    );
}
