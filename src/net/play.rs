//! Packets of the end of Configuration and of the Play state (protocols 775–777).
//! IDs come from [`super::versions`]; layouts were read from the 26.x clients.

use super::buf::{Body, DecodeError, Reader};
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
        .bool(false)
        .varint(j.dimension_type)
        .string(j.dimension)
        .i64(0);
    if v.layout.game_mode_varint {
        b.varint(j.game_mode as i32).varint(0); // previous: none
    } else {
        b.u8(j.game_mode as u8).u8(0xff); // previous: -1, none
    }
    b.bool(false) // debug
        .bool(true) // flat
        .bool(false) // no death location
        .varint(0)
        .varint(j.sea_level);
    if v.layout.login_has_online_mode {
        b.bool(j.online_mode);
    }
    b.bool(false); // enforces secure chat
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

/// A movement packet from the client. Positions are the player's feet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Move {
    pub pos: Option<[f64; 3]>,
    pub rot: Option<[f32; 2]>,
    pub on_ground: bool,
}

/// Serverbound Play packets the server acts on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Serverbound {
    AcceptTeleport(i32),
    KeepAlive(i64),
    Move(Move),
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
    } else {
        return Ok(Serverbound::Other(id));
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
