//! Login and Configuration states: Login Start, optional online-mode authentication
//! (encryption + Mojang session server), compression, Login Success, then the
//! Configuration exchange. Clients whose protocol has world data (26.1–26.3) get the
//! registries and go on to [`crate::play`]; older ones are disconnected with the
//! configured message once configuration has been negotiated.

use crate::config;
use crate::net::buf::{Body, Reader};
use crate::net::conn::Conn;
use crate::net::crypto::{self, ServerKey};
use crate::net::login::{self as pkt, Profile, Property, serverbound};
use crate::net::nbt;
use crate::net::packets::split_id;
use crate::net::{play as play_pkt, versions};
use crate::play::{self, PlaySettings};
use crate::players::{self, Players};
use crate::text;
use crate::world::World;
use serde::Deserialize;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{OnceCell, OwnedSemaphorePermit};

const SERVER_BRAND: &str = "kilocore";
/// The session server answers in well under a second; give up long before the
/// client's own login timeout.
const SESSION_TIMEOUT: Duration = Duration::from_secs(10);

const MSG_OUTDATED: &str = "Outdated client! Please use 1.20.5 or newer.";
const MSG_BAD_NAME: &str = "Invalid player name.";
const MSG_NOT_VERIFIED: &str = "Failed to verify username!";
const MSG_AUTH_DOWN: &str = "Authentication servers are down. Please try again later, sorry!";
const MSG_NO_KNOWN_PACK: &str = "This server sends the world's data from the vanilla data pack, which your client did not confirm. Please use an unmodified client.";

pub struct LoginSettings {
    pub online_mode: bool,
    compression: Option<usize>,
    pub timeout: Duration,
    session_server: String,
    /// Configuration-state Disconnect reason, as network NBT.
    final_reason: Vec<u8>,
    /// Generated on the first online-mode login, so idle servers never pay for it.
    key: OnceCell<Arc<ServerKey>>,
    http: OnceLock<ureq::Agent>,
    pub play: PlaySettings,
    pub players: Arc<Players>,
}

impl LoginSettings {
    pub fn new(cfg: &config::Login, world: &config::World, play: PlaySettings) -> io::Result<Self> {
        let mut final_reason = Vec::new();
        nbt::write_text(
            &text::to_component(&cfg.disconnect_message),
            &mut final_reason,
        );
        let compression = usize::try_from(cfg.compression_threshold).ok();
        Ok(Self {
            online_mode: cfg.online_mode,
            compression,
            timeout: Duration::from_millis(cfg.timeout_ms),
            session_server: cfg.session_server.trim_end_matches('/').to_owned(),
            final_reason,
            key: OnceCell::new(),
            http: OnceLock::new(),
            players: Arc::new(
                Players::new(
                    play.max_players,
                    compression,
                    play.view_distance,
                    Arc::new(World::from_config(world, compression)?),
                    &world.operators,
                )
                .with_features(world.features),
            ),
            play,
        })
    }

    async fn key(&self) -> io::Result<Arc<ServerKey>> {
        self.key
            .get_or_try_init(|| async {
                let started = std::time::Instant::now();
                let key = tokio::task::spawn_blocking(ServerKey::generate)
                    .await
                    .map_err(io::Error::other)?
                    .map_err(io::Error::other)?;
                tracing::debug!("generated RSA key in {:?}", started.elapsed());
                Ok::<_, io::Error>(Arc::new(key))
            })
            .await
            .cloned()
    }

    fn http(&self) -> ureq::Agent {
        self.http
            .get_or_init(|| crate::http::agent(Duration::from_secs(5), SESSION_TIMEOUT))
            .clone()
    }
}

fn invalid(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

fn eof() -> io::Error {
    io::ErrorKind::UnexpectedEof.into()
}

/// Reads the next packet, treating EOF as an error (the client hung up mid-login).
async fn next(conn: &mut Conn) -> io::Result<(i32, Reader<'_>)> {
    let frame = conn.read_packet().await?.ok_or_else(eof)?;
    split_id(frame).map_err(invalid)
}

/// Sends a Login-state Disconnect and closes the connection.
async fn reject(mut conn: Conn, body: &mut Body, reason: &str) -> io::Result<()> {
    pkt::login_disconnect(body, &text::to_component(reason).to_string());
    conn.queue(body.as_bytes());
    conn.close().await
}

/// A player who finished Configuration and enters the world.
struct Joined {
    conn: Conn,
    profile: Profile,
    version: &'static versions::Version,
    /// Holds their place under `max_players` until they are gone.
    _slot: OwnedSemaphorePermit,
}

/// Login and Configuration under the login timeout, then Play without one.
pub async fn run(conn: Conn, peer: SocketAddr, protocol: i32, s: &LoginSettings) -> io::Result<()> {
    let joined = tokio::time::timeout(s.timeout, negotiate(conn, peer, protocol, s))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "login timed out"))??;
    match joined {
        Some(j) => play::run(j.conn, peer, j.profile, j.version, s).await,
        None => Ok(()),
    }
}

async fn negotiate(
    mut conn: Conn,
    peer: SocketAddr,
    protocol: i32,
    s: &LoginSettings,
) -> io::Result<Option<Joined>> {
    let mut body = Body::with_capacity(512);
    if protocol < pkt::MIN_PROTOCOL {
        tracing::debug!("{peer}: login with old protocol {protocol}");
        return reject(conn, &mut body, MSG_OUTDATED).await.map(|()| None);
    }
    if protocol > pkt::MAX_KNOWN_PROTOCOL {
        tracing::debug!("{peer}: protocol {protocol} is newer than tested, trying anyway");
    }

    let (id, r) = next(&mut conn).await?;
    if id != serverbound::LOGIN_START {
        return Err(invalid(format!("expected Login Start, got 0x{id:02x}")));
    }
    let start = pkt::LoginStart::decode(r).map_err(invalid)?;
    let name = start.name.to_owned();
    if !pkt::valid_name(&name) {
        return reject(conn, &mut body, MSG_BAD_NAME).await.map(|()| None);
    }

    let profile = if s.online_mode {
        match authenticate(&mut conn, &mut body, &name, s).await? {
            Ok(p) => p,
            Err(reason) => {
                tracing::info!("{name} ({peer}) failed authentication: {reason}");
                return reject(conn, &mut body, reason).await.map(|()| None);
            }
        }
    } else {
        Profile {
            uuid: crypto::offline_uuid(&name),
            name,
            properties: Vec::new(),
        }
    };

    // Versions without a world never take a place: they are sent away after configuration.
    let slot = match versions::get(protocol).map(|_| s.players.reserve()) {
        Some(None) => {
            tracing::info!("{} was turned away: the server is full", profile.name);
            return reject(conn, &mut body, players::MSG_FULL)
                .await
                .map(|()| None);
        }
        slot => slot.flatten(),
    };

    if let Some(threshold) = s.compression {
        pkt::set_compression(&mut body, threshold);
        conn.queue(body.as_bytes());
        conn.enable_compression(threshold);
    }
    // 26.2+ clients read a Session ID after the profile; any fresh value works.
    let session_id = u128::from_be_bytes(crypto::random::<16>());
    pkt::login_success(&mut body, &profile, session_id, protocol);
    conn.send(body.as_bytes()).await?;
    tracing::info!(
        "{} ({}) logged in from {peer} ({}, {} / protocol {protocol})",
        profile.name,
        uuid_string(profile.uuid),
        if s.online_mode { "online" } else { "offline" },
        pkt::version_name(protocol),
    );

    loop {
        match next(&mut conn).await?.0 {
            serverbound::LOGIN_ACKNOWLEDGED => break,
            serverbound::LOGIN_PLUGIN_RESPONSE | serverbound::LOGIN_COOKIE_RESPONSE => {}
            other => return Err(invalid(format!("unexpected login packet 0x{other:02x}"))),
        }
    }
    configuration(conn, &mut body, profile, protocol, slot, s).await
}

/// Encryption handshake and session-server check. The outer `Err` is an I/O or
/// protocol error (drop the connection); the inner one is a reason to show the player.
async fn authenticate(
    conn: &mut Conn,
    body: &mut Body,
    name: &str,
    s: &LoginSettings,
) -> io::Result<Result<Profile, &'static str>> {
    let key = s.key().await?;
    let token = crypto::random::<4>();
    pkt::encryption_request(body, key.public_der(), &token, true);
    conn.send(body.as_bytes()).await?;

    let (id, r) = next(conn).await?;
    if id != serverbound::ENCRYPTION_RESPONSE {
        return Err(invalid(format!(
            "expected Encryption Response, got 0x{id:02x}"
        )));
    }
    let resp = pkt::EncryptionResponse::decode(r).map_err(invalid)?;
    let (enc_secret, enc_token) = (resp.shared_secret.to_vec(), resp.verify_token.to_vec());

    // Two RSA decryptions take a few milliseconds: keep them off the runtime thread.
    let k = key.clone();
    let (secret, got_token) = tokio::task::spawn_blocking(move || {
        (k.decrypt(&enc_secret).ok(), k.decrypt(&enc_token).ok())
    })
    .await
    .map_err(io::Error::other)?;
    // Decryption uses implicit rejection, so a forged or corrupt response shows up
    // here as a token mismatch rather than as a padding error.
    if got_token.as_deref() != Some(&token[..]) {
        return Err(invalid("verify token mismatch"));
    }
    let secret: [u8; 16] = secret
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| invalid("shared secret is not 16 bytes"))?;
    conn.enable_encryption(&secret);

    let url = format!(
        "{}/session/minecraft/hasJoined?username={}&serverId={}",
        s.session_server,
        percent_encode(name),
        crypto::server_hash("", &secret, key.public_der())
    );
    let agent = s.http();
    let answer = tokio::task::spawn_blocking(move || has_joined(&agent, &url))
        .await
        .map_err(io::Error::other)?;
    Ok(match answer {
        Ok(Some(p)) if p.name.eq_ignore_ascii_case(name) => Ok(p),
        Ok(_) => Err(MSG_NOT_VERIFIED),
        Err(e) => {
            tracing::warn!("session server request failed: {e}");
            Err(MSG_AUTH_DOWN)
        }
    })
}

#[derive(Deserialize)]
struct HasJoined {
    id: String,
    name: String,
    #[serde(default)]
    properties: Vec<HasJoinedProperty>,
}

#[derive(Deserialize)]
struct HasJoinedProperty {
    name: String,
    value: String,
    signature: Option<String>,
}

/// `Ok(None)`: the session server does not know this login (cracked client, or the
/// client did not contact it). `Err`: the server could not be asked.
fn has_joined(
    agent: &ureq::Agent,
    url: &str,
) -> Result<Option<Profile>, Box<dyn std::error::Error + Send + Sync>> {
    let mut resp = agent.get(url).call()?;
    match resp.status().as_u16() {
        200 => {}
        204 | 403 | 404 => return Ok(None),
        other => return Err(format!("HTTP {other}").into()),
    }
    let j: HasJoined = resp.body_mut().with_config().limit(64 * 1024).read_json()?;
    let Some(uuid) = parse_uuid(&j.id) else {
        return Err(format!("bad profile id {:?}", j.id).into());
    };
    Ok(Some(Profile {
        uuid,
        name: j.name,
        properties: j
            .properties
            .into_iter()
            .map(|p| Property {
                name: p.name,
                value: p.value,
                signature: p.signature,
            })
            .collect(),
    }))
}

async fn configuration(
    mut conn: Conn,
    body: &mut Body,
    profile: Profile,
    protocol: i32,
    slot: Option<OwnedSemaphorePermit>,
    s: &LoginSettings,
) -> io::Result<Option<Joined>> {
    let mut brand = Body::default();
    brand.start(0).string(SERVER_BRAND); // reuse the writer for the String payload
    pkt::config_plugin_message(body, "minecraft:brand", &brand.as_bytes()[1..]);
    conn.queue(body.as_bytes());
    pkt::feature_flags(body, protocol);
    conn.queue(body.as_bytes());
    pkt::select_known_packs(body, protocol);
    conn.send(body.as_bytes()).await?;

    // The client sends Client Information and its brand on entering this state, and
    // answers Select Known Packs. That answer ends what M2 negotiates.
    let mut client_brand = None;
    let shared = loop {
        let (id, r) = next(&mut conn).await?;
        match id {
            serverbound::CONFIG_PLUGIN_MESSAGE => {
                let (channel, data) = pkt::decode_plugin_message(r).map_err(invalid)?;
                if channel == "minecraft:brand" {
                    client_brand = Reader::new(data).string(256).ok().map(str::to_owned);
                }
            }
            serverbound::KNOWN_PACKS => {
                let shared = pkt::decode_known_packs(r).map_err(invalid)?;
                tracing::debug!("{}: client shares {shared} known pack(s)", profile.name);
                break shared;
            }
            serverbound::CLIENT_INFORMATION
            | serverbound::CONFIG_COOKIE_RESPONSE
            | serverbound::CONFIG_KEEP_ALIVE
            | serverbound::CONFIG_PONG
            | serverbound::RESOURCE_PACK_RESPONSE => {}
            // Newer versions add serverbound packets (dialogs, code of conduct).
            other => tracing::debug!(
                "{}: ignoring configuration packet 0x{other:02x}",
                profile.name
            ),
        }
    };
    let brand = client_brand.as_deref().unwrap_or("unknown");

    let (Some(v), Some(slot)) = (versions::get(protocol), slot) else {
        tracing::info!(
            "{} finished configuration (client: {brand}); protocol {protocol} has no world support, disconnecting",
            profile.name,
        );
        pkt::config_disconnect(body, &s.final_reason);
        conn.queue(body.as_bytes());
        return conn.close().await.map(|()| None);
    };
    if shared == 0 {
        // Registry entries are sent by name only, which needs the client's own copy
        // of the vanilla data pack for exactly this version.
        tracing::info!(
            "{} does not share the vanilla data pack, disconnecting",
            profile.name
        );
        let mut reason = Vec::new();
        nbt::write_text(&text::to_component(MSG_NO_KNOWN_PACK), &mut reason);
        pkt::config_disconnect(body, &reason);
        conn.queue(body.as_bytes());
        return conn.close().await.map(|()| None);
    }

    for r in v.data.registries {
        play_pkt::registry_data(body, v, r);
        conn.queue(body.as_bytes());
    }
    let mut head = Vec::with_capacity(5);
    crate::net::varint::encode(v.data.ids.cfg_update_tags, &mut head);
    conn.queue_prebuilt(&head, s.play.tags(v));
    play_pkt::finish_configuration(body, v);
    conn.send(body.as_bytes()).await?;
    loop {
        let (id, _) = next(&mut conn).await?;
        if id == v.data.ids.cfg_sb_finish {
            break;
        }
        // Client Information, brand, Keep-Alive answers and the like: nothing to do.
        tracing::trace!(
            "{}: configuration packet 0x{id:02x} before finish",
            profile.name
        );
    }
    tracing::debug!("{} finished configuration (client: {brand})", profile.name);
    Ok(Some(Joined {
        conn,
        profile,
        version: v,
        _slot: slot,
    }))
}

/// Percent-encodes everything but unreserved URL characters.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Parses 32 hex digits, with or without dashes.
fn parse_uuid(s: &str) -> Option<u128> {
    let hex: String = s.chars().filter(|&c| c != '-').collect();
    if hex.len() != 32 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok()
}

fn uuid_string(u: u128) -> String {
    let h = format!("{u:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

#[cfg(test)]
mod tests;
