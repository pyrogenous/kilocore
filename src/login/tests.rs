//! End-to-end login tests: a scripted client against `run` over real TCP, with a
//! fake session server for online mode.

use super::*;
use crate::net::login::clientbound as cb;
use rsa::pkcs8::DecodePublicKey;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const PROTOCOL: i32 = 769;

fn settings(online: bool, threshold: i32, session_server: &str) -> LoginSettings {
    LoginSettings::new(&config::Login {
        online_mode: online,
        compression_threshold: threshold,
        timeout_ms: 5000,
        session_server: session_server.into(),
        disconnect_message: "&aBye".into(),
    })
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
async fn finish_login(c: &mut Conn, threshold: Option<usize>) -> (u128, String) {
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
    (uuid, name)
}

/// Login Acknowledged, then the configuration exchange up to the final Disconnect.
async fn configure(c: &mut Conn) -> Vec<u8> {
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
    assert_eq!(recv(c).await.0, cb::FEATURE_FLAGS);
    let (id, data) = recv(c).await;
    assert_eq!(id, cb::SELECT_KNOWN_PACKS);
    let mut r = Reader::new(&data);
    assert_eq!(r.varint().unwrap(), 1);
    assert_eq!(r.string(64).unwrap(), "minecraft");

    b.start(serverbound::KNOWN_PACKS)
        .varint(1)
        .string("minecraft")
        .string("core")
        .string("1.21.4");
    c.send(b.as_bytes()).await.unwrap();
    let (id, reason) = recv(c).await;
    assert_eq!(id, cb::CONFIG_DISCONNECT);
    assert!(
        c.read_packet().await.unwrap().is_none(),
        "server closes after disconnecting"
    );
    reason
}

#[tokio::test]
async fn offline_login_with_compression_reaches_end_of_configuration() {
    let (mut c, server) = start(settings(false, 64, ""), PROTOCOL).await;
    send_login_start(&mut c, "Steve").await;
    let (uuid, name) = finish_login(&mut c, Some(64)).await;
    assert_eq!(name, "Steve");
    assert_eq!(uuid, crypto::offline_uuid("Steve"));
    let reason = configure(&mut c).await;
    let mut expected = Vec::new();
    nbt::write_text(&text::to_component("&aBye"), &mut expected);
    assert_eq!(reason, expected);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn offline_login_without_compression() {
    let (mut c, server) = start(settings(false, -1, ""), PROTOCOL).await;
    send_login_start(&mut c, "Alex").await;
    finish_login(&mut c, None).await;
    configure(&mut c).await;
    server.await.unwrap().unwrap();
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

    let (uuid, name) = finish_login(&mut c, Some(256)).await;
    assert_eq!(format!("{uuid:032x}"), id);
    assert_eq!(name, "Notch");
    let request = session.await.unwrap();
    assert!(
        request.starts_with(&format!(
            "GET /session/minecraft/hasJoined?username=Notch&serverId={hash} "
        )),
        "{request}"
    );
    configure(&mut c).await;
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
