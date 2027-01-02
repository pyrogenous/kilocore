//! Play packets of the game itself: blocks, items, health. Like [`super::play`], IDs
//! come from [`super::versions`] and layouts were read from the 26.x clients; the test
//! compares them with bytes written by each client's own codecs.

use super::buf::{Body, Reader};
use super::play::{GameMode, JoinGame, MoveError, Pose, spawn_info};
use super::versions::Version;
use crate::data::{BlockState, Cooking, ItemId, game as data};
use crate::extras;
use crate::inventory::{Claim, Click, ClickKind, ItemStack, Menu};
use crate::save::nbt::Compound;
use crate::world::{BlockPos, Face};

/// Component type ids, the same in all versions.
const COMPONENT_DAMAGE: i32 = 3;
const COMPONENT_CUSTOM_NAME: i32 = 6;
const COMPONENT_ENCHANTMENTS: i32 = 13;
/// The volume slider a sound belongs to.
const SOUND_BLOCKS: i32 = 4;
/// Most components a stack from a client may list.
const MAX_COMPONENTS: i32 = 256;
/// Most slots a click may claim to have changed (vanilla's limit).
const MAX_CHANGED: i32 = 128;

/// Game Event: the player's game mode changed.
pub const EVENT_GAME_MODE: u8 = 3;
/// Level Event: a block broke (sound and particles); the data is its state.
pub const LEVEL_BLOCK_BREAK: i32 = 2001;
/// Entity events.
pub const ENTITY_DEATH: u8 = 3;
/// Animals in love.
pub const ENTITY_HEARTS: u8 = 18;
pub const ENTITY_FINISH_EATING: u8 = 9;
/// Not an operator; a client shows operator functions from the next number on.
pub const ENTITY_OPERATOR_0: u8 = 24;

/// What a client asks for, besides moving and chatting.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Dig {
        step: DigStep,
        pos: BlockPos,
        seq: i32,
    },
    UseOn(UseOn),
    Use {
        off: bool,
        seq: i32,
    },
    /// Stops eating or drawing a bow.
    Release,
    Drop {
        all: bool,
    },
    SwapHands,
    Select(u8),
    Click(Box<Click>),
    /// A creative player puts an item in a slot, or throws it (negative slot).
    Creative {
        slot: i16,
        stack: ItemStack,
    },
    CloseWindow,
    Pick(BlockPos),
    Swing {
        off: bool,
    },
    Sneak(bool),
    Sprint(bool),
    SetMode(GameMode),
    Respawn,
    /// Hits an entity.
    Attack(i32),
    /// Right click on an entity.
    Interact {
        id: i32,
        off: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigStep {
    Start,
    Abort,
    Finish,
}

/// Right click on a block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UseOn {
    pub off: bool,
    pub pos: BlockPos,
    pub face: Face,
    /// Where on the block, 0 to 1 from its corner.
    pub cursor: [f32; 3],
    pub seq: i32,
}

fn pos_from(bits: i64) -> BlockPos {
    BlockPos::new(
        (bits >> 38) as i32,
        (bits << 52 >> 52) as i32,
        (bits << 26 >> 38) as i32,
    )
}

fn block_pos(p: BlockPos) -> i64 {
    (p.x as i64 & 0x3ff_ffff) << 38 | (p.z as i64 & 0x3ff_ffff) << 12 | p.y as i64 & 0xfff
}

/// A number that names one of a few things. Anything else is not a vanilla client.
fn choice<T: Copy>(n: i32, of: &[T]) -> Result<T, MoveError> {
    usize::try_from(n)
        .ok()
        .and_then(|n| of.get(n))
        .copied()
        .ok_or(MoveError::InvalidValue)
}

fn hand(r: &mut Reader<'_>) -> Result<bool, MoveError> {
    choice(r.varint()?, &[false, true])
}

/// The server's item for a client's number, `None` for one it does not know.
fn item_from(v: &Version, id: i32) -> Option<ItemId> {
    v.data.item_back(id).and_then(ItemId::new)
}

/// An item as creative clients send it: each component with its length in front, so
/// those the server does not keep can be skipped.
fn creative_stack(v: &Version, r: &mut Reader<'_>) -> Result<ItemStack, MoveError> {
    let count = r.varint()?;
    if count <= 0 {
        return Ok(ItemStack::EMPTY);
    }
    let item = r.varint()?;
    let (added, removed) = (r.varint()?, r.varint()?);
    if !(0..=MAX_COMPONENTS).contains(&added) || !(0..=MAX_COMPONENTS).contains(&removed) {
        return Err(MoveError::InvalidValue);
    }
    let mut damage = 0;
    for _ in 0..added {
        let kind = r.varint()?;
        let data = r.prefixed("item component", usize::MAX)?;
        if kind == COMPONENT_DAMAGE {
            damage = Reader::new(data).varint()?.clamp(0, u16::MAX as i32) as u16;
        }
    }
    for _ in 0..removed {
        r.varint()?;
    }
    let count = count.min(u8::MAX as i32) as u8;
    Ok(item_from(v, item).map_or(ItemStack::EMPTY, |i| {
        ItemStack::with_damage(i, count, damage)
    }))
}

/// An item in a click: its components only as numbers and hashes.
fn claim(v: &Version, r: &mut Reader<'_>) -> Result<Claim, MoveError> {
    if r.u8()? == 0 {
        return Ok(Claim::default());
    }
    let (item, count) = (r.varint()?, r.varint()?);
    let added = r.varint()?;
    if !(0..=MAX_COMPONENTS).contains(&added) {
        return Err(MoveError::InvalidValue);
    }
    for _ in 0..added {
        r.varint()?;
        r.u32()?;
    }
    let removed = r.varint()?;
    if !(0..=MAX_COMPONENTS).contains(&removed) {
        return Err(MoveError::InvalidValue);
    }
    for _ in 0..removed {
        r.varint()?;
    }
    Ok(Claim {
        // An unknown item equals nothing the server has.
        item: item_from(v, item).unwrap_or(ItemId(u16::MAX)),
        count: count.clamp(0, u8::MAX as i32) as u8,
        special: added + removed > 0,
    })
}

/// Decodes the packets of this module; `None` for any other, or for a request that
/// means nothing to the server.
pub fn decode(v: &Version, id: i32, r: &mut Reader<'_>) -> Result<Option<Action>, MoveError> {
    let ids = &v.data.ids;
    Ok(Some(if id == ids.sb_player_action {
        let mut step = r.varint()?;
        let pos = pos_from(r.i64()?);
        choice(r.u8()? as i32, &Face::ALL)?;
        let seq = r.varint()?;
        if v.layout.new_actions && step > 0 {
            step -= 1; // 26.3 has "change direction" at 1, which changes nothing here
            if step == 0 {
                return Ok(None);
            }
        }
        match step {
            0..=2 => Action::Dig {
                step: [DigStep::Start, DigStep::Abort, DigStep::Finish][step as usize],
                pos,
                seq,
            },
            3 | 4 => Action::Drop { all: step == 3 },
            5 => Action::Release,
            6 => Action::SwapHands,
            7 => return Ok(None), // spear stab: comes with combat
            _ => return Err(MoveError::InvalidValue),
        }
    } else if id == ids.sb_use_item_on {
        let off = hand(r)?;
        let pos = pos_from(r.i64()?);
        let face = choice(r.varint()?, &Face::ALL)?;
        let cursor = [r.f32()?, r.f32()?, r.f32()?];
        if !cursor.iter().all(|c| (-1.0..=2.0).contains(c)) {
            return Err(MoveError::InvalidValue);
        }
        r.u8()?; // the player's head is inside the block
        r.u8()?; // it was the world border that was hit
        let seq = r.varint()?;
        Action::UseOn(UseOn {
            off,
            pos,
            face,
            cursor,
            seq,
        })
    } else if id == ids.sb_use_item {
        let (off, seq) = (hand(r)?, r.varint()?);
        r.f32()?;
        r.f32()?;
        Action::Use { off, seq }
    } else if id == ids.sb_set_carried_item {
        match r.u16()? {
            slot @ 0..=8 => Action::Select(slot as u8),
            _ => return Err(MoveError::InvalidValue),
        }
    } else if id == ids.sb_container_click {
        let window = r.varint()?;
        r.varint()?; // state id: the comparison of the outcome replaces it
        let (slot, button) = (r.u16()? as i16, r.u8()? as i8);
        let kind = choice(
            r.varint()?,
            &[
                ClickKind::Pickup,
                ClickKind::QuickMove,
                ClickKind::Swap,
                ClickKind::Clone,
                ClickKind::Throw,
                ClickKind::Drag,
                ClickKind::PickupAll,
            ],
        )?;
        let n = r.varint()?;
        if !(0..=MAX_CHANGED).contains(&n) {
            return Err(MoveError::InvalidValue);
        }
        let mut changed = Vec::new();
        for _ in 0..n {
            changed.push((r.u16()? as i16, claim(v, r)?));
        }
        Action::Click(Box::new(Click {
            window,
            slot,
            button,
            kind,
            changed,
            carried: claim(v, r)?,
        }))
    } else if id == ids.sb_set_creative_mode_slot {
        Action::Creative {
            slot: r.u16()? as i16,
            stack: creative_stack(v, r)?,
        }
    } else if id == ids.sb_container_close {
        r.varint()?;
        Action::CloseWindow
    } else if id == ids.sb_pick_item_from_block {
        let pos = pos_from(r.i64()?);
        r.u8()?; // with its data
        Action::Pick(pos)
    } else if id == ids.sb_swing {
        Action::Swing {
            off: !v.layout.new_actions && hand(r)?,
        }
    } else if id == ids.sb_player_input {
        Action::Sneak(r.u8()? & 0x20 != 0)
    } else if id == ids.sb_player_command {
        r.varint()?; // the player's own entity id
        let action = r.varint()?;
        r.varint()?;
        match action {
            1 | 2 => Action::Sprint(action == 1),
            _ => return Ok(None),
        }
    } else if id == ids.sb_change_game_mode {
        Action::SetMode(choice(r.varint()?, &GameMode::ALL)?)
    } else if id == ids.sb_client_command {
        match r.varint()? {
            0 => Action::Respawn,
            _ => return Ok(None), // statistics
        }
    } else if id == ids.sb_attack {
        Action::Attack(r.varint()?)
    } else if id == ids.sb_interact {
        let (id, off) = (r.varint()?, hand(r)?);
        skip_velocity(r)?; // where on it
        r.u8()?; // sneaking, which is known already
        Action::Interact { id, off }
    } else {
        return Ok(None);
    }))
}

/// Skips a vector as [`velocity`] writes it.
fn skip_velocity(r: &mut Reader<'_>) -> Result<(), MoveError> {
    let first = r.u8()?;
    if first != 0 {
        r.bytes(5)?;
        if first & 4 != 0 {
            r.varint()?;
        }
    }
    Ok(())
}

/// Item stack: VarInt count, and if it is not 0 VarInt item, VarInt components added,
/// VarInt components removed, the added ones as VarInt type and value.
pub fn stack(b: &mut Body, v: &Version, s: ItemStack) {
    b.varint(s.count as i32);
    if s.count == 0 {
        return;
    }
    b.varint(v.data.item(s.item.0));
    let (mut more, mut n) = (Body::default(), 0);
    if s.extra > 0
        && let Some(c) = extras::get(s.extra)
    {
        n = rare_components(&mut more, v, &c);
    }
    b.varint((s.damage > 0) as i32 + n).varint(0);
    if s.damage > 0 {
        b.varint(COMPONENT_DAMAGE).varint(s.damage as i32);
    }
    b.bytes(more.as_bytes());
}

/// Those of an item's components that players see: its enchantments and its name.
/// Returns how many there are.
fn rare_components(b: &mut Body, v: &Version, c: &Compound) -> i32 {
    let mut n = 0;
    let known = v.data.registry("minecraft:enchantment");
    for (stored, kind) in [
        (false, COMPONENT_ENCHANTMENTS),
        (true, v.layout.stored_enchantments),
    ] {
        let all: Vec<(i32, i32)> = extras::enchantments(c, stored)
            .into_iter()
            .filter_map(|(name, level)| Some((known?.index_of(name)?, level)))
            .collect();
        if !all.is_empty() {
            b.varint(kind).varint(all.len() as i32);
            for (id, level) in all {
                b.varint(id).varint(level);
            }
            n += 1;
        }
    }
    if let Some(name) = extras::custom_name(c) {
        b.varint(COMPONENT_CUSTOM_NAME).bytes(&name.to_network());
        n += 1;
    }
    n
}

/// Every slot of a window, and what the mouse pointer holds. 0 is the player's own.
pub fn window_items(
    b: &mut Body,
    v: &Version,
    window: u8,
    slots: &[ItemStack],
    carried: ItemStack,
) {
    b.start(v.data.ids.container_set_content)
        .varint(window as i32)
        .varint(0) // state id
        .varint(slots.len() as i32);
    for s in slots {
        stack(b, v, *s);
    }
    stack(b, v, carried);
}

pub fn set_slot(b: &mut Body, v: &Version, window: u8, slot: usize, s: ItemStack) {
    b.start(v.data.ids.container_set_slot)
        .varint(window as i32)
        .varint(0)
        .bytes(&(slot as i16).to_be_bytes());
    stack(b, v, s);
}

/// Opens a window; `title` is a text component in network NBT.
pub fn open_window(b: &mut Body, v: &Version, window: u8, menu: Menu, title: &[u8]) {
    b.start(v.data.ids.open_screen)
        .varint(window as i32)
        .varint(menu.kind())
        .bytes(title);
}

pub fn close_window(b: &mut Body, v: &Version, window: u8) {
    b.start(v.data.ids.container_close).varint(window as i32);
}

/// A number of a window, such as how far a furnace is.
pub fn window_data(b: &mut Body, v: &Version, window: u8, key: i16, value: i16) {
    b.start(v.data.ids.container_set_data)
        .varint(window as i32)
        .bytes(&key.to_be_bytes())
        .bytes(&value.to_be_bytes());
}

/// Something a block does without changing its state, such as opening its lid. Clients
/// look up the block themselves, so the number here only has to exist.
pub fn block_event(b: &mut Body, v: &Version, pos: BlockPos, kind: u8, value: u8) {
    b.start(v.data.ids.block_event)
        .i64(block_pos(pos))
        .u8(kind)
        .u8(value)
        .varint(1);
}

/// A sound by its name, so that no numbers of sounds are needed.
pub fn sound(b: &mut Body, v: &Version, name: &str, at: [f64; 3], volume: f32, pitch: f32) {
    b.start(v.data.ids.sound)
        .varint(0)
        .string(name)
        .bool(false) // heard as far as usual
        .varint(SOUND_BLOCKS);
    for c in at {
        b.i32((c * 8.0) as i32);
    }
    b.f32(volume).f32(pitch).i64(0);
}

/// Which items go into furnaces and smithing tables, so that clients let players put
/// them there.
pub fn recipe_items(b: &mut Body, v: &Version) {
    let sets = [
        ("smithing_template", data::smithing_part(0)),
        ("smithing_base", data::smithing_part(1)),
        ("smithing_addition", data::smithing_part(2)),
        ("furnace_input", data::cookable(Cooking::Smelting)),
        ("blast_furnace_input", data::cookable(Cooking::Blasting)),
        ("smoker_input", data::cookable(Cooking::Smoking)),
        ("campfire_input", data::cookable(Cooking::Campfire)),
    ];
    b.start(v.data.ids.update_recipes).varint(sets.len() as i32);
    for (name, items) in sets {
        b.string(&format!("minecraft:{name}"))
            .varint(items.len() as i32);
        for i in items {
            b.varint(v.data.item(i.0));
        }
    }
    b.varint(0); // recipes of stonecutters
}

pub fn select_slot(b: &mut Body, v: &Version, index: u8) {
    b.start(v.data.ids.set_held_slot).varint(index as i32);
}

/// What an entity holds and wears, in the order of `Inventory::equipment`; the byte of
/// all but the last has its highest bit set.
pub fn equipment(b: &mut Body, v: &Version, id: i32, items: &[(u8, ItemStack)]) {
    b.start(v.data.ids.set_equipment).varint(id);
    for (i, (slot, s)) in items.iter().enumerate() {
        let more = i + 1 < items.len();
        b.u8(slot | (more as u8) << 7);
        stack(b, v, *s);
    }
}

pub fn block_update(b: &mut Body, v: &Version, pos: BlockPos, state: BlockState) {
    b.start(v.data.ids.block_update)
        .i64(block_pos(pos))
        .varint(v.data.state(state.0));
}

/// The client may drop its own guesses for actions up to `seq`.
pub fn block_changed_ack(b: &mut Body, v: &Version, seq: i32) {
    b.start(v.data.ids.block_changed_ack).varint(seq);
}

pub fn block_break_effect(b: &mut Body, v: &Version, pos: BlockPos, state: BlockState) {
    b.start(v.data.ids.level_event)
        .i32(LEVEL_BLOCK_BREAK)
        .i64(block_pos(pos))
        .i32(v.data.state(state.0))
        .bool(false); // not heard everywhere
}

/// Cracks on a block someone digs: stage 0 to 9, anything else removes them.
pub fn block_cracks(b: &mut Body, v: &Version, id: i32, pos: BlockPos, stage: u8) {
    b.start(v.data.ids.block_destruction)
        .varint(id)
        .i64(block_pos(pos))
        .u8(stage);
}

pub fn swing(b: &mut Body, v: &Version, id: i32, off: bool) {
    b.start(v.data.ids.swing).varint(id);
    if v.layout.new_actions {
        // The hand, then the usual animation: "whack", 6 ticks.
        b.varint(off as i32).varint(1).varint(6);
    } else {
        b.u8(if off { 3 } else { 0 });
    }
}

pub fn health(b: &mut Body, v: &Version, health: f32, food: u8, saturation: f32) {
    b.start(v.data.ids.set_health)
        .f32(health)
        .varint(food as i32)
        .f32(saturation);
}

/// Red flash and sound of an entity that was hurt, and who did it. `kind` is an index
/// into the `minecraft:damage_type` registry.
pub fn damage(b: &mut Body, v: &Version, id: i32, kind: i32, by: Option<i32>) {
    let by = by.map_or(0, |id| id + 1);
    b.start(v.data.ids.damage_event)
        .varint(id)
        .varint(kind)
        .varint(by) // the attacker
        .varint(by) // what hit: the same
        .bool(false); // no position
}

pub fn entity_event(b: &mut Body, v: &Version, id: i32, event: u8) {
    b.start(v.data.ids.entity_event).i32(id).u8(event);
}

/// The death screen; `text_nbt` is a text component in network NBT.
pub fn death_screen(b: &mut Body, v: &Version, id: i32, text_nbt: &[u8]) {
    b.start(v.data.ids.player_combat_kill)
        .varint(id)
        .bytes(text_nbt);
}

/// What the game mode lets the player do.
pub fn abilities(b: &mut Body, v: &Version, mode: GameMode) {
    let flags = match mode {
        GameMode::Survival | GameMode::Adventure => 0,
        // 1 invulnerable, 2 flying, 4 may fly, 8 breaks blocks at once
        GameMode::Creative => 1 | 4 | 8,
        GameMode::Spectator => 1 | 2 | 4,
    };
    b.start(v.data.ids.player_abilities)
        .u8(flags)
        .f32(0.05) // flying speed
        .f32(0.1); // walking speed, for the field of view
}

pub fn respawn(b: &mut Body, v: &Version, j: &JoinGame) {
    b.start(v.data.ids.respawn);
    spawn_info(b, v, j);
    b.u8(0); // keep nothing
}

/// Velocity in the packed form of 26.x: a zero byte, or three 15-bit fractions of the
/// largest component, whose integer part is the scale.
fn velocity(b: &mut Body, m: [f32; 3]) {
    let m = m.map(|c| (c as f64).clamp(-1000.0, 1000.0));
    let largest = m.iter().fold(0.0f64, |a, c| a.max(c.abs()));
    if largest < 3.051_944_088_384_301e-5 {
        b.u8(0);
        return;
    }
    let scale = largest.ceil() as u64;
    let more = scale > 3;
    let part = |c: f64| (((c / scale as f64) * 0.5 + 0.5) * 32766.0).round() as u64;
    let bits =
        scale & 3 | (more as u64) << 2 | part(m[0]) << 3 | part(m[1]) << 18 | part(m[2]) << 33;
    b.u8(bits as u8)
        .u8((bits >> 8) as u8)
        .bytes(&((bits >> 16) as u32).to_be_bytes());
    if more {
        b.varint((scale >> 2) as i32);
    }
}

pub fn entity_motion(b: &mut Body, v: &Version, id: i32, motion: [f32; 3]) {
    b.start(v.data.ids.set_entity_motion).varint(id);
    velocity(b, motion);
}

/// Add Entity for an item lying around. Its id also makes its UUID.
pub fn add_item(b: &mut Body, v: &Version, id: i32, pos: [f64; 3], motion: [f32; 3]) {
    b.start(v.data.ids.add_entity)
        .varint(id)
        .uuid(0x6b69_6c6f_0000_4000_8000_0000_0000_0000 | id as u32 as u128)
        .varint(v.data.item_entity);
    for c in pos {
        b.f64(c);
    }
    velocity(b, motion);
    b.bytes(&[0, 0, 0]).varint(0); // pitch, yaw, head yaw, data
}

/// Add Entity for a mob or an arrow. `data` means something else for each kind.
pub fn add_entity(
    b: &mut Body,
    v: &Version,
    id: i32,
    kind: u16,
    pose: &Pose,
    motion: [f32; 3],
    data: i32,
) {
    b.start(v.data.ids.add_entity)
        .varint(id)
        .uuid(0x6b69_6c6f_0000_4000_8000_0000_0000_0000 | id as u32 as u128)
        .varint(v.data.entity(kind));
    for c in pose.position() {
        b.f64(c);
    }
    velocity(b, motion);
    b.u8(pose.pitch).u8(pose.yaw).u8(pose.yaw).varint(data);
}

/// A field of Set Entity Data.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Byte(u8, u8),
    Int(u8, i32),
    Bool(u8, bool),
}

/// Burning, for field 0.
pub const ON_FIRE: u8 = 1;
/// Field 8: 1 for an item in use, 2 if it is in the other hand.
pub const USING: u8 = 8;
pub const YOUNG: u8 = 16;
/// Field 16 of a creeper: 1 while it is about to explode.
pub const SWELL: u8 = 16;
pub const WOOL: u8 = 18;

pub fn entity_data(b: &mut Body, v: &Version, id: i32, fields: &[Field]) {
    b.start(v.data.ids.entity_data).varint(id);
    for f in fields {
        match *f {
            Field::Byte(at, value) => b.u8(at).varint(0).u8(value),
            Field::Int(at, value) => b.u8(at).varint(1).varint(value),
            Field::Bool(at, value) => b.u8(at).varint(8).bool(value),
        };
    }
    b.u8(0xff);
}

/// The view shakes: someone was hit from `yaw`.
pub fn hurt_animation(b: &mut Body, v: &Version, id: i32, yaw: f32) {
    b.start(v.data.ids.hurt_animation).varint(id).f32(yaw);
}

/// An explosion as one sees and hears it; what it does to blocks is sent on its own.
pub fn explode(b: &mut Body, v: &Version, at: [f64; 3], radius: f32, push: Option<[f32; 3]>) {
    b.start(v.data.ids.explode);
    for c in at {
        b.f64(c);
    }
    b.f32(radius).i32(0).bool(push.is_some());
    for c in push.into_iter().flatten() {
        b.f64(c as f64);
    }
    b.varint(v.layout.explosion_particle)
        .varint(0)
        .string("minecraft:entity.generic.explode")
        .bool(false)
        .varint(0); // no particles of blocks
    if v.layout.explosion_sound_flag {
        b.bool(true);
    }
}

/// The time of day. Clients let it go on by themselves, at `rate`.
pub fn time(b: &mut Body, v: &Version, game: i64, day: i64, rate: f32) {
    b.start(v.data.ids.set_time)
        .i64(game)
        .varint(1)
        .varint(0) // the overworld's clock
        .varlong(day)
        .f32(0.0)
        .f32(rate);
}

/// Set Entity Data: what an item entity is (field 8, type 7, an item stack).
pub fn item_data(b: &mut Body, v: &Version, id: i32, s: ItemStack) {
    b.start(v.data.ids.entity_data).varint(id).bytes(&[8, 7]);
    stack(b, v, s);
    b.u8(0xff);
}

/// The item flies to the player who picked it up.
pub fn take_item(b: &mut Body, v: &Version, item: i32, player: i32, count: u8) {
    b.start(v.data.ids.take_item_entity)
        .varint(item)
        .varint(player)
        .varint(count as i32);
}

/// Player Info Update with only a player's game mode.
pub fn player_info_mode(b: &mut Body, v: &Version, uuid: u128, mode: GameMode) {
    b.start(v.data.ids.player_info)
        .u8(1 << 2)
        .varint(1)
        .uuid(uuid)
        .varint(mode as i32);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{block, item};
    use crate::net::{hex, versions};

    const POS: BlockPos = BlockPos::new(-3, 70, 300);

    fn bytes(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    fn read(p: i32, id: fn(&versions::Ids) -> i32, hex: &str) -> Option<Action> {
        let v = versions::get(p).unwrap();
        let data = bytes(hex);
        let mut r = Reader::new(&data);
        let a = decode(v, id(&v.data.ids), &mut r).unwrap();
        assert_eq!(r.remaining(), 0, "protocol {p}: {hex}");
        a
    }

    #[test]
    fn positions_roundtrip() {
        assert_eq!(block_pos(POS) as u64, 0xffff_ff40_0012_c046);
        for p in [
            POS,
            BlockPos::new(29_999_999, 319, -30_000_000),
            BlockPos::new(-30_000_000, -64, 29_999_999),
        ] {
            assert_eq!(pos_from(block_pos(p)), p);
        }
    }

    /// The inputs were written by each vanilla client's own packet codecs.
    #[test]
    fn decodes_what_vanilla_clients_send() {
        let pick = ItemStack::with_damage(item::IRON_PICKAXE, 1, 250);
        for (p, stop, pick_id) in [
            (775, "02", "a607"),
            (776, "02", "c107"),
            (777, "03", "9708"),
        ] {
            let pos = "ffffff400012c046";
            let dig = |step| {
                Some(Action::Dig {
                    step,
                    pos: POS,
                    seq: 9,
                })
            };
            let action = |a: &str| read(p, |i| i.sb_player_action, &format!("{a}{pos}0509"));
            assert_eq!(action("00"), dig(DigStep::Start));
            assert_eq!(action(stop), dig(DigStep::Finish));
            let new = (p == 777) as i32;
            for (n, want) in [
                (1, dig(DigStep::Abort)),
                (3, Some(Action::Drop { all: true })),
                (4, Some(Action::Drop { all: false })),
                (5, Some(Action::Release)),
                (6, Some(Action::SwapHands)),
                (7, None),
            ] {
                assert_eq!(action(&format!("{:02x}", n + new)), want);
            }
            assert_eq!(
                read(
                    p,
                    |i| i.sb_use_item_on,
                    &format!("01{pos}013f0000003f8000003e800000010009")
                ),
                Some(Action::UseOn(UseOn {
                    off: true,
                    pos: POS,
                    face: Face::Up,
                    cursor: [0.5, 1.0, 0.25],
                    seq: 9
                }))
            );
            assert_eq!(
                read(p, |i| i.sb_use_item, "000942b4000041200000"),
                Some(Action::Use { off: false, seq: 9 })
            );
            assert_eq!(
                read(p, |i| i.sb_set_carried_item, "0005"),
                Some(Action::Select(5))
            );
            assert_eq!(
                read(p, |i| i.sb_set_creative_mode_slot, "002405010000"),
                Some(Action::Creative {
                    slot: 36,
                    stack: ItemStack::new(item::STONE, 5)
                })
            );
            assert_eq!(
                read(
                    p,
                    |i| i.sb_set_creative_mode_slot,
                    &format!("002401{pick_id}01000302fa01")
                ),
                Some(Action::Creative {
                    slot: 36,
                    stack: pick
                })
            );
            let claim = |item, count, special| Claim {
                item,
                count,
                special,
            };
            assert_eq!(
                read(
                    p,
                    |i| i.sb_container_click,
                    &format!("00070024010101002401{pick_id}01010301020304000101050000")
                ),
                Some(Action::Click(Box::new(Click {
                    window: 0,
                    slot: 36,
                    button: 1,
                    kind: ClickKind::QuickMove,
                    changed: vec![(36, claim(item::IRON_PICKAXE, 1, true))],
                    carried: claim(item::STONE, 5, false),
                })))
            );
            let Some(Action::Click(c)) =
                read(p, |i| i.sb_container_click, "0007fc1900000100240000")
            else {
                panic!("a click")
            };
            assert_eq!((c.slot, c.kind), (-999, ClickKind::Pickup));
            assert_eq!(c.changed, [(36, Claim::default())]);
            let swing = if p == 777 { "" } else { "01" };
            assert_eq!(
                read(p, |i| i.sb_swing, swing),
                Some(Action::Swing { off: p != 777 })
            );
            assert_eq!(
                read(p, |i| i.sb_player_input, "20"),
                Some(Action::Sneak(true))
            );
            assert_eq!(
                read(p, |i| i.sb_client_command, "00"),
                Some(Action::Respawn)
            );
            assert_eq!(
                read(p, |i| i.sb_change_game_mode, "01"),
                Some(Action::SetMode(GameMode::Creative))
            );
        }
    }

    #[test]
    fn malformed_actions_never_panic() {
        let v = versions::get(777).unwrap();
        let ids = v.data.ids;
        let all = [
            ids.sb_player_action,
            ids.sb_use_item_on,
            ids.sb_use_item,
            ids.sb_set_carried_item,
            ids.sb_container_click,
            ids.sb_set_creative_mode_slot,
            ids.sb_container_close,
            ids.sb_pick_item_from_block,
            ids.sb_swing,
            ids.sb_player_input,
            ids.sb_player_command,
            ids.sb_change_game_mode,
            ids.sb_client_command,
        ];
        let mut r = 9u32;
        for _ in 0..20_000 {
            let data: Vec<u8> = (0..40)
                .map(|_| {
                    r = r.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    // Mostly small numbers, which get further into a packet.
                    let b = (r >> 16) as u8;
                    if r >> 24 & 3 == 0 { b } else { b & 7 }
                })
                .collect();
            for id in all {
                let _ = decode(v, id, &mut Reader::new(&data[..(r % 41) as usize]));
            }
        }
        for (id, bad) in [
            (ids.sb_player_action, "09ffffff400012c0460509"),
            (ids.sb_player_action, "00ffffff400012c0460609"),
            (ids.sb_set_carried_item, "0009"),
            (ids.sb_set_carried_item, "ffff"),
            (ids.sb_change_game_mode, "04"),
            (ids.sb_use_item, "02"),
            // NaN as the cursor.
            (
                ids.sb_use_item_on,
                "00ffffff400012c046017fc000003f8000003e80000000000900",
            ),
            // Two billion components.
            (ids.sb_set_creative_mode_slot, "00240501ffffffff0700"),
        ] {
            assert!(
                decode(v, id, &mut Reader::new(&bytes(bad))).is_err(),
                "{bad}"
            );
        }
        // Items that do not exist become nothing.
        assert_eq!(
            read(777, |i| i.sb_set_creative_mode_slot, "002405ffff030000"),
            Some(Action::Creative {
                slot: 36,
                stack: ItemStack::EMPTY
            })
        );
    }

    /// The expected bytes were written by each vanilla client's own packet codecs.
    #[test]
    fn encodes_what_vanilla_clients_read() {
        let pick = ItemStack::with_damage(item::IRON_PICKAXE, 1, 250);
        let stone = ItemStack::new(item::STONE, 5);
        for (p, pick_id, entity, swung) in [
            (775, "a607", "47", "ac0203"),
            (776, "c107", "47", "ac0203"),
            (777, "9708", "48", "ac02010106"),
        ] {
            let v = versions::get(p).unwrap();
            let ids = v.data.ids;
            let mut b = Body::default();
            let check = |b: &Body, id: i32, want: &str| {
                let mut r = Reader::new(b.as_bytes());
                assert_eq!(r.varint().unwrap(), id, "protocol {p}");
                assert_eq!(hex(r.rest()), want, "protocol {p}");
            };
            set_slot(&mut b, v, 0, 36, stone);
            check(&b, ids.container_set_slot, "0000002405010000");
            set_slot(&mut b, v, 0, 36, pick);
            let want = format!("0000002401{pick_id}010003fa01");
            check(&b, ids.container_set_slot, &want);
            window_items(&mut b, v, 0, &[ItemStack::EMPTY; 2], ItemStack::EMPTY);
            check(&b, ids.container_set_content, "000002000000");
            equipment(
                &mut b,
                v,
                300,
                &[(0, ItemStack::EMPTY), (5, ItemStack::EMPTY)],
            );
            check(&b, ids.set_equipment, "ac0280000500");
            select_slot(&mut b, v, 5);
            check(&b, ids.set_held_slot, "05");

            block_update(&mut b, v, POS, block::STONE.state());
            check(&b, ids.block_update, "ffffff400012c04601");
            block_changed_ack(&mut b, v, 300);
            check(&b, ids.block_changed_ack, "ac02");
            block_break_effect(&mut b, v, POS, block::STONE.state());
            check(&b, ids.level_event, "000007d1ffffff400012c0460000000100");
            block_cracks(&mut b, v, 300, POS, 5);
            check(&b, ids.block_destruction, "ac02ffffff400012c04605");
            swing(&mut b, v, 300, true);
            check(&b, ids.swing, swung);

            health(&mut b, v, 20.0, 18, 5.0);
            check(&b, ids.set_health, "41a000001240a00000");
            abilities(&mut b, v, GameMode::Creative);
            check(&b, ids.player_abilities, "0d3d4ccccd3dcccccd");
            death_screen(&mut b, v, 300, &[8, 0, 2, b'H', b'i']);
            check(&b, ids.player_combat_kill, "ac020800024869");
            entity_event(&mut b, v, 300, ENTITY_DEATH);
            check(&b, ids.entity_event, "0000012c03");

            for (m, want) in [
                ([0.1, 0.2, -0.05], "293379993332"),
                ([0.0, -0.4, 0.0], "f9ff7ffe9999"),
                ([5.0, -3.2, 0.7], "f5ff91ea5c2b01"),
                ([0.0, 0.0, 0.0], "00"),
            ] {
                entity_motion(&mut b, v, 300, m);
                check(&b, ids.set_entity_motion, &format!("ac02{want}"));
            }
            add_item(&mut b, v, 300, [0.5, 70.0, 2.25], [0.1, 0.2, -0.05]);
            check(
                &b,
                ids.add_entity,
                &format!(
                    "ac026b696c6f00004000800000000000012c{entity}\
                     3fe000000000000040518000000000004002000000000000\
                     29337999333200000000"
                ),
            );
            item_data(&mut b, v, 300, stone);
            check(&b, ids.entity_data, "ac02080705010000ff");
            take_item(&mut b, v, 300, 7, 3);
            check(&b, ids.take_item_entity, "ac020703");
        }
    }
}
