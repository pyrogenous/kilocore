//! Packets of the end of Configuration and of the Play state (protocols 775–777).
//! IDs come from [`super::versions`]; layouts were read from the 26.x clients.

use super::buf::{Body, DecodeError, Reader};
use super::game::{self, Action};
use super::login::Profile;
use super::versions::{Registry, Version};

/// Game Event: "start waiting for level chunks", needed to leave the loading screen.
pub const EVENT_LEVEL_CHUNKS_LOAD_START: u8 = 13;

/// Coordinates the vanilla server accepts from a client (`ServerGamePacketListenerImpl
/// .containsInvalidValues`); anything beyond is a kick.
pub const MAX_COORDINATE: f64 = 3.0e7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

impl GameMode {
    pub const ALL: [GameMode; 4] = [
        GameMode::Survival,
        GameMode::Creative,
        GameMode::Adventure,
        GameMode::Spectator,
    ];

    pub fn name(self) -> &'static str {
        ["survival", "creative", "adventure", "spectator"][self as usize]
    }

    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }

    /// Has health, gets hungry and uses items up.
    pub fn is_mortal(self) -> bool {
        matches!(self, GameMode::Survival | GameMode::Adventure)
    }
}

/// Fields of Login (Play) the server chooses.
#[derive(Debug, Clone)]
pub struct JoinGame {
    pub entity_id: i32,
    pub max_players: i32,
    pub view_distance: i32,
    pub game_mode: GameMode,
    /// Index of the dimension type in the `minecraft:dimension_type` registry.
    pub dimension_type: i32,
    pub dimension: &'static str,
    pub sea_level: i32,
    /// Only changes how the client draws the horizon.
    pub flat: bool,
    pub online_mode: bool,
}

/// Registry Data for one registry: every entry by name only. The client fills in
/// the contents from the vanilla data pack it confirmed in Select Known Packs.
pub fn registry_data(b: &mut Body, v: &Version, r: &Registry) {
    b.start(v.data.ids.cfg_registry_data)
        .string(r.id)
        .varint(r.entries.len() as i32);
    for e in r.entries {
        b.string(e).bool(false);
    }
}

pub fn finish_configuration(b: &mut Body, v: &Version) {
    b.start(v.data.ids.cfg_finish);
}

/// Login (Play): Int entity id, Boolean hardcore, Identifier[] levels, VarInt max
/// players, VarInt view distance, VarInt simulation distance, Boolean reduced debug
/// info, Boolean respawn screen, Boolean limited crafting, spawn info, Boolean
/// online mode, Boolean enforces secure chat. Spawn info: VarInt dimension type,
/// Identifier dimension, Long hashed seed, game mode, previous game mode, Boolean
/// debug, Boolean flat, Optional death location, VarInt portal cooldown, VarInt
/// sea level.
pub fn login(b: &mut Body, v: &Version, j: &JoinGame) {
    b.start(v.data.ids.login)
        .i32(j.entity_id)
        .bool(false)
        .varint(1)
        .string(j.dimension)
        .varint(j.max_players)
        .varint(j.view_distance)
        .varint(j.view_distance)
        .bool(false)
        .bool(true)
        .bool(false);
    spawn_info(b, v, j);
    if v.layout.login_has_online_mode {
        b.bool(j.online_mode);
    }
    b.bool(false); // enforces secure chat
}

/// The part Login and Respawn share: where the player is, and in which mode.
pub fn spawn_info(b: &mut Body, v: &Version, j: &JoinGame) {
    b.varint(j.dimension_type).string(j.dimension).i64(0);
    if v.layout.game_mode_varint {
        b.varint(j.game_mode as i32).varint(0); // previous: none
    } else {
        b.u8(j.game_mode as u8).u8(0xff); // previous: -1, none
    }
    b.bool(false) // debug
        .bool(j.flat)
        .bool(false) // no death location
        .varint(0)
        .varint(j.sea_level);
}

pub fn game_event(b: &mut Body, v: &Version, event: u8, value: f32) {
    b.start(v.data.ids.game_event).u8(event).f32(value);
}

pub fn chunk_center(b: &mut Body, v: &Version, x: i32, z: i32) {
    b.start(v.data.ids.chunk_center).varint(x).varint(z);
}

/// Forget Level Chunk: the chunk position as one Long (`ChunkPos.toLong`).
pub fn forget_chunk(b: &mut Body, v: &Version, x: i32, z: i32) {
    let pos = (x as u32 as u64) | ((z as u32 as u64) << 32);
    b.start(v.data.ids.forget_chunk).i64(pos as i64);
}

pub fn chunk_batch_start(b: &mut Body, v: &Version) {
    b.start(v.data.ids.chunk_batch_start);
}

pub fn chunk_batch_finished(b: &mut Body, v: &Version, count: i32) {
    b.start(v.data.ids.chunk_batch_finished).varint(count);
}

/// Synchronize Player Position: VarInt teleport id, Double x/y/z, Double velocity
/// x/y/z, Float yaw, Float pitch, Int relative flags (0: all absolute).
pub fn player_position(
    b: &mut Body,
    v: &Version,
    teleport_id: i32,
    pos: [f64; 3],
    yaw: f32,
    pitch: f32,
) {
    b.start(v.data.ids.player_position)
        .varint(teleport_id)
        .f64(pos[0])
        .f64(pos[1])
        .f64(pos[2])
        .f64(0.0)
        .f64(0.0)
        .f64(0.0)
        .f32(yaw)
        .f32(pitch)
        .i32(0);
}

pub fn keep_alive(b: &mut Body, v: &Version, id: i64) {
    b.start(v.data.ids.keep_alive).i64(id);
}

/// Play Disconnect; `reason_nbt` is a text component in network NBT.
pub fn disconnect(b: &mut Body, v: &Version, reason_nbt: &[u8]) {
    b.start(v.data.ids.disconnect).bytes(reason_nbt);
}

/// Actions of Player Info Update: Add Player, Update Game Mode, Update Listed,
/// Update Latency and Update Hat (show the skin's outer layer in the list).
const INFO_ADD: u8 = 1 << 0 | 1 << 2 | 1 << 3 | 1 << 4 | 1 << 7;
const INFO_LATENCY: u8 = 1 << 4;

/// Player Info Update that adds one player to the client's list, with their skin.
pub fn player_info_add(b: &mut Body, v: &Version, p: &Profile, mode: GameMode, latency: i32) {
    b.start(v.data.ids.player_info)
        .u8(INFO_ADD)
        .varint(1)
        .uuid(p.uuid);
    b.string(&p.name).varint(p.properties.len() as i32);
    for prop in &p.properties {
        b.string(&prop.name).string(&prop.value);
        b.bool(prop.signature.is_some());
        if let Some(s) = &prop.signature {
            b.string(s);
        }
    }
    b.varint(mode as i32)
        .bool(true) // listed
        .varint(latency)
        .bool(true); // hat
}

/// Player Info Update with only the latency (ms) of the given players.
pub fn player_info_latency(
    b: &mut Body,
    v: &Version,
    players: impl ExactSizeIterator<Item = (u128, i32)>,
) {
    b.start(v.data.ids.player_info)
        .u8(INFO_LATENCY)
        .varint(players.len() as i32);
    for (uuid, latency) in players {
        b.uuid(uuid).varint(latency);
    }
}

pub fn player_info_remove(b: &mut Body, v: &Version, uuid: u128) {
    b.start(v.data.ids.player_info_remove).varint(1).uuid(uuid);
}

/// An angle in 1/256 turns.
pub fn angle(degrees: f32) -> u8 {
    (degrees * 256.0 / 360.0).floor() as i32 as u8
}

/// Positions of entities in 1/4096 block, the unit of relative movement packets.
/// The client rounds the same way, so server and client never drift apart.
pub type Fixed = [i64; 3];

const FIXED_ONE: f64 = 4096.0;

pub fn to_fixed(pos: [f64; 3]) -> Fixed {
    pos.map(|c| (c * FIXED_ONE + 0.5).floor() as i64)
}

/// The angle in degrees, -180 to 180.
pub fn degrees(angle: u8) -> f32 {
    angle as i8 as f32 * 360.0 / 256.0
}

fn from_fixed(pos: Fixed) -> [f64; 3] {
    pos.map(|c| c as f64 / FIXED_ONE)
}

/// Where other players see an entity: exactly what their clients were last told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pose {
    pub pos: Fixed,
    pub yaw: u8,
    pub pitch: u8,
    pub on_ground: bool,
}

impl Pose {
    /// The feet, in blocks.
    pub fn position(&self) -> [f64; 3] {
        from_fixed(self.pos)
    }

    /// Looking south, on the ground.
    pub fn standing_at(pos: [f64; 3]) -> Self {
        Self {
            pos: to_fixed(pos),
            yaw: 0,
            pitch: 0,
            on_ground: true,
        }
    }
}

/// Add Entity for a player: VarInt id, UUID, VarInt type, Double x/y/z, velocity
/// (0: one zero byte), pitch, yaw and head yaw as angles, VarInt data.
pub fn add_player(b: &mut Body, v: &Version, id: i32, uuid: u128, pose: &Pose) {
    let [x, y, z] = from_fixed(pose.pos);
    b.start(v.data.ids.add_entity)
        .varint(id)
        .uuid(uuid)
        .varint(v.data.player_entity)
        .f64(x)
        .f64(y)
        .f64(z)
        .u8(0)
        .u8(pose.pitch)
        .u8(pose.yaw)
        .u8(pose.yaw)
        .varint(0);
}

/// Set Entity Data with every outer skin layer of a player shown (hidden by default):
/// field 16, type 0 (Byte), then the end marker.
pub fn show_skin_layers(b: &mut Body, v: &Version, id: i32) {
    b.start(v.data.ids.entity_data)
        .varint(id)
        .bytes(&[16, 0, 0x7f, 0xff]);
}

pub fn remove_entity(b: &mut Body, v: &Version, id: i32) {
    b.start(v.data.ids.remove_entities).varint(1).varint(id);
}

/// Head yaw; the body's yaw in movement packets does not turn the head.
pub fn rotate_head(b: &mut Body, v: &Version, id: i32, yaw: u8) {
    b.start(v.data.ids.rotate_head).varint(id).u8(yaw);
}

/// Moves an entity from the pose clients know to a new one, with the smallest packet
/// that can: rotation only, relative position, both, or an absolute position when
/// the step is over 8 blocks. The two must differ.
pub fn move_entity(b: &mut Body, v: &Version, id: i32, from: &Pose, to: &Pose) {
    let ids = &v.data.ids;
    let path = v.layout.entity_path;
    let delta = std::array::from_fn(|i| i16::try_from(to.pos[i].saturating_sub(from.pos[i])).ok());
    let [Some(dx), Some(dy), Some(dz)] = delta else {
        b.start(ids.entity_sync).varint(id);
        if path {
            b.varint(0); // a plain position, no path steps
        }
        for c in from_fixed(to.pos) {
            b.f64(c);
        }
        if !path {
            b.f64(0.0).f64(0.0).f64(0.0); // velocity
        }
        b.f32(degrees(to.yaw))
            .f32(degrees(to.pitch))
            .bool(to.on_ground);
        return;
    };
    let moved = [dx, dy, dz] != [0, 0, 0];
    let turned = (from.yaw, from.pitch) != (to.yaw, to.pitch);
    let packet = match (moved, turned) {
        (true, true) => ids.entity_move_rot,
        (true, false) => ids.entity_move,
        (false, _) => ids.entity_rot,
    };
    b.start(packet).varint(id);
    if path {
        b.bool(to.on_ground); // bit 0; the bits above count path steps: none
    }
    if moved {
        for d in [dx, dy, dz] {
            b.bytes(&d.to_be_bytes());
        }
    }
    if turned || !moved {
        b.u8(to.yaw).u8(to.pitch);
    }
    if !path {
        b.bool(to.on_ground);
    }
}

/// A chat line from the server, a text component in network NBT. Player chat is sent
/// this way too: it needs no signature and no chat type, so every client accepts it.
pub fn system_chat(b: &mut Body, v: &Version, text_nbt: &[u8]) {
    b.start(v.data.ids.system_chat).bytes(text_nbt).bool(false); // not the action bar
}

/// The command tree for completion: plain words, each with the words that can follow.
pub fn commands(b: &mut Body, v: &Version, commands: &[(&str, &[&str])]) {
    const LITERAL: u8 = 0x01;
    const EXECUTABLE: u8 = 0x04;
    let words: usize = commands.iter().map(|c| c.1.len()).sum();
    // Node 0 is the root, then the commands, then their words.
    b.start(v.data.ids.commands)
        .varint((1 + commands.len() + words) as i32)
        .u8(0)
        .varint(commands.len() as i32);
    for child in 1..=commands.len() {
        b.varint(child as i32);
    }
    let mut next = 1 + commands.len() as i32;
    for (name, words) in commands {
        b.u8(if words.is_empty() {
            LITERAL | EXECUTABLE
        } else {
            LITERAL
        })
        .varint(words.len() as i32);
        for _ in *words {
            b.varint(next);
            next += 1;
        }
        b.string(name);
    }
    for word in commands.iter().flat_map(|c| c.1) {
        b.u8(LITERAL | EXECUTABLE).varint(0).string(word);
    }
    b.varint(0); // index of the root
}

/// Longest chat message, in UTF-16 units.
const MAX_CHAT: usize = 256;

/// A movement packet from the client. Positions are the player's feet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Move {
    pub pos: Option<[f64; 3]>,
    pub rot: Option<[f32; 2]>,
    pub on_ground: bool,
}

/// Serverbound Play packets the server acts on.
#[derive(Debug, Clone, PartialEq)]
pub enum Serverbound {
    AcceptTeleport(i32),
    KeepAlive(i64),
    Move(Move),
    Chat(String),
    /// A command, without the slash.
    Command(String),
    Act(Action),
    /// Anything else: not needed by this server.
    Other(i32),
}

#[derive(Debug, PartialEq)]
pub enum MoveError {
    Decode(DecodeError),
    /// NaN, infinity, or beyond the world's coordinate limit.
    InvalidValue,
}

impl From<DecodeError> for MoveError {
    fn from(e: DecodeError) -> Self {
        MoveError::Decode(e)
    }
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MoveError::Decode(e) => write!(f, "{e}"),
            MoveError::InvalidValue => f.write_str("invalid position or rotation"),
        }
    }
}

impl std::error::Error for MoveError {}

fn position(r: &mut Reader<'_>) -> Result<[f64; 3], MoveError> {
    let p = [r.f64()?, r.f64()?, r.f64()?];
    if p.iter().all(|c| c.is_finite() && c.abs() <= MAX_COORDINATE) {
        Ok(p)
    } else {
        Err(MoveError::InvalidValue)
    }
}

fn rotation(r: &mut Reader<'_>) -> Result<[f32; 2], MoveError> {
    let rot = [r.f32()?, r.f32()?];
    if rot.iter().all(|a| a.is_finite()) {
        Ok(rot)
    } else {
        Err(MoveError::InvalidValue)
    }
}

/// Decodes a serverbound Play packet body (after the id). Packets the server does
/// not use are not parsed at all.
pub fn decode(v: &Version, id: i32, mut r: Reader<'_>) -> Result<Serverbound, MoveError> {
    let ids = &v.data.ids;
    let flags = |r: &mut Reader<'_>| -> Result<bool, MoveError> { Ok(r.u8()? & 1 != 0) };
    let packet = if id == ids.sb_accept_teleport {
        let tid = r.varint()?;
        if v.layout.teleport_ack_has_position {
            position(&mut r)?;
            rotation(&mut r)?;
        }
        Serverbound::AcceptTeleport(tid)
    } else if id == ids.sb_keep_alive {
        Serverbound::KeepAlive(r.i64()?)
    } else if id == ids.sb_move_pos {
        let pos = position(&mut r)?;
        Serverbound::Move(Move {
            pos: Some(pos),
            rot: None,
            on_ground: flags(&mut r)?,
        })
    } else if id == ids.sb_move_pos_rot {
        let pos = position(&mut r)?;
        let rot = rotation(&mut r)?;
        Serverbound::Move(Move {
            pos: Some(pos),
            rot: Some(rot),
            on_ground: flags(&mut r)?,
        })
    } else if id == ids.sb_move_rot {
        let rot = rotation(&mut r)?;
        Serverbound::Move(Move {
            pos: None,
            rot: Some(rot),
            on_ground: flags(&mut r)?,
        })
    } else if id == ids.sb_move_status {
        Serverbound::Move(Move {
            pos: None,
            rot: None,
            on_ground: flags(&mut r)?,
        })
    } else if id == ids.sb_chat {
        // Timestamp, salt, signature and acknowledged messages follow. They only
        // matter to servers that forward signed chat.
        return Ok(Serverbound::Chat(r.string(MAX_CHAT)?.to_owned()));
    } else if id == ids.sb_command || id == ids.sb_command_signed {
        return Ok(Serverbound::Command(r.string(MAX_CHAT)?.to_owned()));
    } else {
        match game::decode(v, id, &mut r)? {
            Some(a) => Serverbound::Act(a),
            None => return Ok(Serverbound::Other(id)),
        }
    };
    if r.remaining() != 0 {
        return Err(DecodeError::TrailingBytes(r.remaining()).into());
    }
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::versions;

    fn v777() -> &'static Version {
        versions::get(777).unwrap()
    }

    #[test]
    fn registry_data_lists_names_without_data() {
        let v = v777();
        let r = v.data.registry("minecraft:dimension_type").unwrap();
        let mut b = Body::default();
        registry_data(&mut b, v, r);
        let mut rd = Reader::new(b.as_bytes());
        assert_eq!(rd.varint().unwrap(), 0x07);
        assert_eq!(rd.string(256).unwrap(), "minecraft:dimension_type");
        assert_eq!(rd.varint().unwrap(), 4);
        assert_eq!(rd.string(256).unwrap(), "minecraft:overworld");
        assert!(!rd.bool().unwrap());
        for _ in 1..4 {
            rd.string(256).unwrap();
            assert!(!rd.bool().unwrap());
        }
        assert_eq!(rd.remaining(), 0);
    }

    fn join() -> JoinGame {
        JoinGame {
            entity_id: 7,
            max_players: 20,
            view_distance: 4,
            game_mode: GameMode::Creative,
            dimension_type: 0,
            dimension: "minecraft:overworld",
            sea_level: 63,
            flat: true,
            online_mode: true,
        }
    }

    /// Decodes Login (Play) the way the client does for this version.
    fn read_login(v: &Version, bytes: &[u8]) -> (i32, i32, u8) {
        let mut r = Reader::new(bytes);
        assert_eq!(r.varint().unwrap(), v.data.ids.login);
        let entity = r.i32().unwrap();
        assert!(!r.bool().unwrap());
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.string(256).unwrap(), "minecraft:overworld");
        assert_eq!(r.varint().unwrap(), 20);
        let view = r.varint().unwrap();
        assert_eq!(r.varint().unwrap(), view);
        for want in [false, true, false] {
            assert_eq!(r.bool().unwrap(), want);
        }
        assert_eq!(r.varint().unwrap(), 0);
        assert_eq!(r.string(256).unwrap(), "minecraft:overworld");
        assert_eq!(r.i64().unwrap(), 0);
        let mode = if v.layout.game_mode_varint {
            let m = r.varint().unwrap() as u8;
            assert_eq!(r.varint().unwrap(), 0, "no previous game mode");
            m
        } else {
            let m = r.u8().unwrap();
            assert_eq!(r.u8().unwrap(), 0xff, "no previous game mode");
            m
        };
        for want in [false, true, false] {
            assert_eq!(r.bool().unwrap(), want);
        }
        assert_eq!(r.varint().unwrap(), 0);
        assert_eq!(r.varint().unwrap(), 63);
        if v.layout.login_has_online_mode {
            assert!(r.bool().unwrap());
        }
        assert!(!r.bool().unwrap());
        assert_eq!(r.remaining(), 0);
        (entity, view, mode)
    }

    #[test]
    fn login_layout_per_version() {
        for p in [775, 776, 777] {
            let v = versions::get(p).unwrap();
            let mut b = Body::default();
            login(&mut b, v, &join());
            assert_eq!(read_login(v, b.as_bytes()), (7, 4, 1), "protocol {p}");
        }
    }

    #[test]
    fn small_packets() {
        let v = v777();
        let mut b = Body::default();
        forget_chunk(&mut b, v, -1, 2);
        let mut r = Reader::new(b.as_bytes());
        assert_eq!(r.varint().unwrap(), 0x26);
        assert_eq!(r.i64().unwrap(), 0x0000_0002_ffff_ffff);

        player_position(&mut b, v, 5, [0.5, -60.0, 0.5], 90.0, 0.0);
        let mut r = Reader::new(b.as_bytes());
        assert_eq!(r.varint().unwrap(), 0x49);
        assert_eq!(r.varint().unwrap(), 5);
        assert_eq!(r.f64().unwrap(), 0.5);
        assert_eq!(r.f64().unwrap(), -60.0);
        r.bytes(8 + 24).unwrap();
        assert_eq!(r.f32().unwrap(), 90.0);
        assert_eq!(r.f32().unwrap(), 0.0);
        assert_eq!(r.i32().unwrap(), 0);
        assert_eq!(r.remaining(), 0);

        game_event(&mut b, v, EVENT_LEVEL_CHUNKS_LOAD_START, 0.0);
        assert_eq!(b.as_bytes(), &[0x27, 13, 0, 0, 0, 0]);
        chunk_center(&mut b, v, -3, 300);
        assert_eq!(
            b.as_bytes(),
            &[0x60, 0xfd, 0xff, 0xff, 0xff, 0x0f, 0xac, 0x02]
        );
        keep_alive(&mut b, v, 1);
        assert_eq!(b.as_bytes(), &[0x2D, 0, 0, 0, 0, 0, 0, 0, 1]);
    }

    fn pose(pos: [f64; 3], yaw: f32, pitch: f32, on_ground: bool) -> Pose {
        Pose {
            pos: to_fixed(pos),
            yaw: angle(yaw),
            pitch: angle(pitch),
            on_ground,
        }
    }

    /// The expected bytes were written by each vanilla client's own packet codecs.
    #[test]
    fn multiplayer_packets_match_the_vanilla_codecs() {
        const UUID: u128 = 0x0123_4567_89ab_cdef_0011_2233_4455_6677;
        let profile = Profile {
            uuid: UUID,
            name: "Steve".into(),
            properties: Vec::new(),
        };
        let at = pose([0.5, -60.0, 2.25], 90.0, 10.0, true);
        let mut near = Pose {
            pos: [at.pos[0] + 4096, at.pos[1] - 2, at.pos[2] + 300],
            ..at
        };
        for (p, entity, moved, moved_rot, rot, sync) in [
            (775, "9b01", OLD_MOVE, OLD_MOVE_ROT, OLD_ROT, OLD_SYNC),
            (776, "9c01", OLD_MOVE, OLD_MOVE_ROT, OLD_ROT, OLD_SYNC),
            (777, "9f01", NEW_MOVE, NEW_MOVE_ROT, NEW_ROT, NEW_SYNC),
        ] {
            let v = versions::get(p).unwrap();
            let mut b = Body::default();
            let check = |b: &Body, id: i32, want: &str| {
                assert_eq!(b.as_bytes()[0] as i32, id, "protocol {p}");
                assert_eq!(crate::net::hex(&b.as_bytes()[1..]), want, "protocol {p}");
            };
            let ids = v.data.ids;
            add_player(&mut b, v, 300, UUID, &at);
            check(
                &b,
                ids.add_entity,
                &format!(
                    "ac020123456789abcdef0011223344556677{entity}\
                     3fe0000000000000c04e000000000000400200000000000000074040\
                     00"
                ),
            );
            system_chat(&mut b, v, &[8, 0, 2, b'H', b'i']);
            check(&b, ids.system_chat, "080002486900");
            player_info_add(&mut b, v, &profile, GameMode::Creative, 25);
            check(
                &b,
                ids.player_info,
                "9d010123456789abcdef00112233445566770553746576650001011901",
            );
            player_info_latency(&mut b, v, [(UUID, 25)].into_iter());
            check(
                &b,
                ids.player_info,
                "10010123456789abcdef001122334455667719",
            );
            player_info_remove(&mut b, v, UUID);
            check(
                &b,
                ids.player_info_remove,
                "010123456789abcdef0011223344556677",
            );
            remove_entity(&mut b, v, 300);
            check(&b, ids.remove_entities, "01ac02");
            rotate_head(&mut b, v, 300, 64);
            check(&b, ids.rotate_head, "ac0240");

            (near.yaw, near.pitch) = (at.yaw, at.pitch);
            move_entity(&mut b, v, 300, &at, &near);
            check(&b, ids.entity_move, moved);
            near.pitch = -5i8 as u8;
            let still = Pose { yaw: 1, ..at };
            move_entity(&mut b, v, 300, &Pose { yaw: 1, ..still }, &near);
            check(&b, ids.entity_move_rot, moved_rot);
            let turned = Pose {
                pitch: near.pitch,
                ..at
            };
            move_entity(&mut b, v, 300, &at, &turned);
            check(&b, ids.entity_rot, rot);
            let far = pose([100.0, -60.0, 0.0], 0.0, 0.0, true);
            // The client's sample has 90 and 10 degrees; 10 is not a whole angle step.
            let target = Pose { pitch: 0, ..at };
            move_entity(&mut b, v, 300, &far, &target);
            check(&b, ids.entity_sync, sync);
        }
    }

    const OLD_MOVE: &str = "ac021000fffe012c01";
    const OLD_MOVE_ROT: &str = "ac021000fffe012c40fb01";
    const OLD_ROT: &str = "ac0240fb01";
    const OLD_SYNC: &str = "ac023fe0000000000000c04e0000000000004002000000000000\
        00000000000000000000000000000000000000000000000042b400000000000001";
    const NEW_MOVE: &str = "ac02011000fffe012c";
    const NEW_MOVE_ROT: &str = "ac02011000fffe012c40fb";
    const NEW_ROT: &str = "ac020140fb";
    const NEW_SYNC: &str = "ac02003fe0000000000000c04e0000000000004002000000000000\
        42b400000000000001";

    #[test]
    fn small_steps_never_drift() {
        // A client that adds up the relative moves ends where the server says.
        let (mut known, mut client) = (to_fixed([0.5, -60.0, 0.5]), to_fixed([0.5, -60.0, 0.5]));
        let mut x = 0.5;
        for _ in 0..10_000 {
            x += 0.000_123_4;
            let now = to_fixed([x, -60.0, 0.5]);
            client[0] += (now[0] - known[0]) as i16 as i64;
            known = now;
        }
        assert_eq!(client, to_fixed([x, -60.0, 0.5]));
        assert_eq!(to_fixed([-0.5, 0.0, 1.0]), [-2048, 0, 4096]);
        assert_eq!((angle(-180.0), angle(90.0), angle(-1.0)), (128, 64, 255));
    }

    #[test]
    fn decodes_chat_and_commands() {
        // Written by the vanilla codecs: message, timestamp, salt, no signature, seen.
        for p in [775, 776, 777] {
            let v = versions::get(p).unwrap();
            let ids = v.data.ids;
            let mut chat = vec![5];
            chat.extend_from_slice(b"hello");
            chat.extend_from_slice(&[0, 0, 0, 0, 0, 0, 3, 0xe8, 0, 0, 0, 0, 0, 0, 0, 0x2a]);
            chat.extend_from_slice(&[0, 3, 0, 0, 0, 7]);
            assert_eq!(
                decode(v, ids.sb_chat, Reader::new(&chat)),
                Ok(Serverbound::Chat("hello".into()))
            );
            for id in [ids.sb_command, ids.sb_command_signed] {
                assert_eq!(
                    decode(v, id, Reader::new(b"\x04list")),
                    Ok(Serverbound::Command("list".into()))
                );
            }
            let long = body(|b| {
                b.string(&"a".repeat(MAX_CHAT + 1));
            });
            assert!(decode(v, ids.sb_chat, Reader::new(&long)).is_err());
            assert!(decode(v, ids.sb_chat, Reader::new(&[2, 0xff, 0xfe])).is_err());
            assert!(decode(v, ids.sb_chat, Reader::new(&[9, b'a'])).is_err());
        }
    }

    fn body(f: impl FnOnce(&mut Body)) -> Vec<u8> {
        let mut b = Body::default();
        b.start(0);
        f(&mut b);
        b.as_bytes()[1..].to_vec()
    }

    #[test]
    fn decodes_movement() {
        let v = v777();
        let ids = v.data.ids;
        let pos = body(|b| {
            b.f64(1.5).f64(-60.0).f64(2.25).u8(1);
        });
        assert_eq!(
            decode(v, ids.sb_move_pos, Reader::new(&pos)).unwrap(),
            Serverbound::Move(Move {
                pos: Some([1.5, -60.0, 2.25]),
                rot: None,
                on_ground: true
            })
        );
        let pr = body(|b| {
            b.f64(0.0).f64(0.0).f64(0.0).f32(45.0).f32(-10.0).u8(0);
        });
        assert!(matches!(
            decode(v, ids.sb_move_pos_rot, Reader::new(&pr)).unwrap(),
            Serverbound::Move(Move {
                rot: Some([45.0, -10.0]),
                on_ground: false,
                ..
            })
        ));
        let rot = body(|b| {
            b.f32(1.0).f32(2.0).u8(1);
        });
        assert!(matches!(
            decode(v, ids.sb_move_rot, Reader::new(&rot)).unwrap(),
            Serverbound::Move(Move {
                pos: None,
                rot: Some(_),
                on_ground: true
            })
        ));
        assert!(matches!(
            decode(v, ids.sb_move_status, Reader::new(&[0])).unwrap(),
            Serverbound::Move(Move {
                pos: None,
                rot: None,
                on_ground: false
            })
        ));
    }

    #[test]
    fn rejects_bad_movement_without_panicking() {
        let v = v777();
        let ids = v.data.ids;
        for bad in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            3.0e7 + 1.0,
            -1e300,
        ] {
            let pkt = body(|b| {
                b.f64(0.0).f64(bad).f64(0.0).u8(0);
            });
            assert_eq!(
                decode(v, ids.sb_move_pos, Reader::new(&pkt)),
                Err(MoveError::InvalidValue),
                "{bad}"
            );
        }
        let pkt = body(|b| {
            b.f32(f32::NAN).f32(0.0).u8(0);
        });
        assert_eq!(
            decode(v, ids.sb_move_rot, Reader::new(&pkt)),
            Err(MoveError::InvalidValue)
        );

        // Every truncation of every packet is an error, never a panic.
        let full = body(|b| {
            b.f64(1.0).f64(2.0).f64(3.0).f32(4.0).f32(5.0).u8(1);
        });
        for cut in 0..full.len() {
            assert!(decode(v, ids.sb_move_pos_rot, Reader::new(&full[..cut])).is_err());
        }
        let mut long = full.clone();
        long.push(0);
        assert!(decode(v, ids.sb_move_pos_rot, Reader::new(&long)).is_err());
        assert!(decode(v, ids.sb_keep_alive, Reader::new(&[1, 2, 3])).is_err());
    }

    #[test]
    fn teleport_ack_layout_per_version() {
        let tp = body(|b| {
            b.varint(3).f64(0.5).f64(-60.0).f64(0.5).f32(0.0).f32(0.0);
        });
        let v = v777();
        assert_eq!(
            decode(v, v.data.ids.sb_accept_teleport, Reader::new(&tp)).unwrap(),
            Serverbound::AcceptTeleport(3)
        );
        let old = versions::get(776).unwrap();
        assert_eq!(
            decode(old, old.data.ids.sb_accept_teleport, Reader::new(&[3])).unwrap(),
            Serverbound::AcceptTeleport(3)
        );
        // The 26.3 layout is not accepted from a 26.2 client, nor the reverse.
        assert!(decode(old, old.data.ids.sb_accept_teleport, Reader::new(&tp)).is_err());
        assert!(decode(v, v.data.ids.sb_accept_teleport, Reader::new(&[3])).is_err());
    }
}
