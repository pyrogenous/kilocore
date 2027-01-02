//! A player's inventory and what clicks in its window do.
//!
//! The server runs every click itself and compares the outcome with the one the client
//! predicted; nothing the client claims is taken over. Chests, crafting tables and
//! furnaces are further windows ([`Menu`]) whose slots continue into these.

use crate::data::game::{self, Cooking};
use crate::data::{ItemId, Wear, item};

/// Slots of the inventory window, as the protocol numbers them.
pub const SLOTS: usize = 46;
const GRID: std::ops::Range<usize> = 1..5;
const ARMOR: std::ops::Range<usize> = 5..9;
const MAIN: std::ops::Range<usize> = 9..36;
pub const HOTBAR: std::ops::Range<usize> = 36..45;
pub const OFFHAND: usize = 45;
/// Slot number of a click outside the window.
const OUTSIDE: i16 = -999;

/// Damage is the component that changes all the time. Names, enchantments and the like
/// are rare: they are kept once, in [`extras`], and a stack only has their number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemStack {
    pub item: ItemId,
    /// 0 only in the empty stack.
    pub count: u8,
    pub damage: u16,
    /// 0 for an ordinary item.
    pub extra: u16,
}

impl ItemStack {
    pub const EMPTY: ItemStack = ItemStack {
        item: ItemId(0),
        count: 0,
        damage: 0,
        extra: 0,
    };

    /// `count` is limited to what fits in one stack.
    pub fn new(item: ItemId, count: u8) -> Self {
        Self::with_damage(item, count, 0)
    }

    pub fn with_damage(item: ItemId, count: u8, damage: u16) -> Self {
        if item.0 == 0 || count == 0 {
            return Self::EMPTY;
        }
        Self {
            item,
            count: count.min(item.max_stack()),
            damage: damage.min(item.max_damage()),
            extra: 0,
        }
    }

    pub fn is_empty(self) -> bool {
        self.count == 0
    }

    /// The same kind of thing, so the two can share a stack.
    pub fn stacks_with(self, other: ItemStack) -> bool {
        !self.is_empty() && self.sized(1) == other.sized(1)
    }

    /// Takes up to `n` items off the stack.
    pub fn split(&mut self, n: u8) -> ItemStack {
        let n = n.min(self.count);
        let taken = self.sized(n);
        *self = self.sized(self.count - n);
        taken
    }

    fn sized(self, count: u8) -> ItemStack {
        if count == 0 {
            Self::EMPTY
        } else {
            Self { count, ..self }
        }
    }

    /// Moves what fits from `from` onto this stack, up to `limit` in total.
    pub fn fill(&mut self, from: &mut ItemStack, limit: u8) {
        let limit = limit.min(from.item.max_stack());
        if self.is_empty() {
            *self = from.split(limit);
        } else if self.stacks_with(*from) {
            self.count += from.split(limit.saturating_sub(self.count)).count;
        }
    }
}

/// What a client says a slot holds after a click: components only as hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Claim {
    pub item: ItemId,
    pub count: u8,
    /// It has components that differ from the item's own.
    pub special: bool,
}

impl Claim {
    fn of(s: ItemStack) -> Self {
        Self {
            item: s.item,
            count: s.count,
            special: s.damage > 0 || s.extra > 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickKind {
    Pickup,
    QuickMove,
    Swap,
    Clone,
    Throw,
    Drag,
    PickupAll,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Click {
    pub window: i32,
    pub slot: i16,
    pub button: i8,
    pub kind: ClickKind,
    /// The slots the client thinks changed, and to what.
    pub changed: Vec<(i16, Claim)>,
    pub carried: Claim,
}

/// Spreading a stack over slots with the mouse button held.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Drag {
    /// 0 none, 1 evenly, 2 one each, 3 full stacks (creative).
    kind: u8,
    slots: u128,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Inventory {
    slots: [ItemStack; SLOTS],
    /// Held by the mouse pointer.
    carried: ItemStack,
    drag: Drag,
    /// Index into the hotbar.
    selected: u8,
    /// Slots the client has not been told about, one bit each.
    dirty: u64,
}

impl Default for Inventory {
    fn default() -> Self {
        Self {
            slots: [ItemStack::EMPTY; SLOTS],
            carried: ItemStack::EMPTY,
            drag: Drag::default(),
            selected: 0,
            dirty: 0,
        }
    }
}

/// What a window is for. The numbers of its slots start with its own; those of the
/// player's inventory follow, without armor and off hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    /// The player's own, which is always there.
    Inventory,
    /// Rows of nine: chests, barrels.
    Rows(u8),
    Shulker,
    /// Dispensers and droppers.
    Square,
    Hopper,
    Crafting,
    Furnace(Cooking),
    Smithing,
}

/// Where items can be taken from a furnace, and a smithing table.
const COOKED: usize = 2;
const SMITHED: usize = 3;

impl Menu {
    /// Slots before those of the player.
    pub fn size(self) -> usize {
        match self {
            Menu::Inventory => SLOTS,
            Menu::Rows(n) => n as usize * 9,
            Menu::Shulker => 27,
            Menu::Square => 9,
            Menu::Hopper => 5,
            Menu::Crafting => 10,
            Menu::Furnace(_) => 3,
            Menu::Smithing => 4,
        }
    }

    /// The name in the menu registry, which has the same numbers in every version.
    pub fn kind(self) -> i32 {
        match self {
            Menu::Inventory => -1,
            Menu::Rows(n) => n as i32 - 1,
            Menu::Square => 6,
            Menu::Furnace(Cooking::Blasting) => 10,
            Menu::Crafting => 12,
            Menu::Furnace(Cooking::Smoking) => 22,
            Menu::Furnace(_) => 14,
            Menu::Hopper => 16,
            Menu::Shulker => 20,
            Menu::Smithing => 21,
        }
    }

    /// The crafting grid: its first slot and its columns.
    fn grid(self) -> Option<(usize, usize)> {
        match self {
            Menu::Inventory => Some((1, 2)),
            Menu::Crafting => Some((1, 3)),
            _ => None,
        }
    }

    /// Slots that only the game puts something into, by using up others.
    fn result(self) -> Option<usize> {
        match self {
            Menu::Inventory | Menu::Crafting => Some(0),
            Menu::Smithing => Some(SMITHED),
            _ => None,
        }
    }

    /// Whether a slot takes this item at all, and how many.
    fn room(self, slot: usize, item: ItemId) -> u8 {
        let fits = match (self, slot) {
            _ if slot >= self.size() => true,
            (Menu::Inventory, 5..=8) => {
                let fits = match item.wear() {
                    Some(Wear::Head) => 5,
                    Some(Wear::Chest) => 6,
                    Some(Wear::Legs) => 7,
                    Some(Wear::Feet) => 8,
                    None => 0,
                };
                return (fits == slot) as u8;
            }
            _ if self.result() == Some(slot) => false,
            (Menu::Furnace(_), 1) => item.fuel().is_some() || item == item::BUCKET,
            (Menu::Furnace(_), COOKED) => false,
            (Menu::Shulker, _) => !is_shulker_box(item),
            (Menu::Smithing, _) => game::smithing_takes(slot, item),
            _ => true,
        };
        if fits { item.max_stack() } else { 0 }
    }
}

fn is_shulker_box(i: ItemId) -> bool {
    i.block().is_some_and(|b| b.name().ends_with("shulker_box"))
}

/// What makes the result of a window, if anything does.
fn result_of(menu: Menu, slots: &[ItemStack]) -> ItemStack {
    if menu == Menu::Smithing {
        let Some(to) = game::smithed([0, 1, 2].map(|i| slots[i].item)) else {
            return ItemStack::EMPTY;
        };
        // It is still the same tool.
        return ItemStack {
            item: to,
            count: 1,
            ..slots[1]
        };
    }
    let Some((first, width)) = menu.grid() else {
        return ItemStack::EMPTY;
    };
    let grid = &slots[first..first + width * width];
    let items: Vec<ItemId> = grid.iter().map(|s| s.item).collect();
    if let Some((item, count)) = game::crafted(&items, width) {
        return ItemStack::new(item, count);
    }
    // Two worn tools of the same kind make a better one.
    let mut used = grid.iter().filter(|s| !s.is_empty());
    if let (Some(a), Some(b), None) = (used.next(), used.next(), used.next())
        && a.item == b.item
        && a.item.max_damage() > 0
    {
        let max = a.item.max_damage() as u32;
        let left = |s: &ItemStack| max - s.damage as u32;
        let left = (left(a) + left(b) + max / 20).min(max);
        return ItemStack::with_damage(a.item, 1, (max - left) as u16);
    }
    ItemStack::EMPTY
}

/// A click in progress: every slot of the window, those of the player included.
struct Board<'a> {
    menu: Menu,
    slots: Vec<ItemStack>,
    /// Not in the slots of windows other than the player's own.
    offhand: ItemStack,
    carried: ItemStack,
    drag: &'a mut Drag,
    creative: bool,
    crafts: bool,
    thrown: Vec<ItemStack>,
}

/// How a click ended.
pub struct Clicked {
    /// Items that leave the window.
    pub thrown: Vec<ItemStack>,
    /// The client ended up with something else than the server and needs the whole
    /// window.
    pub wrong: bool,
    /// The result slot as it is now, if the client could not know it.
    pub result: Option<(usize, ItemStack)>,
}

impl Inventory {
    pub fn slots(&self) -> &[ItemStack; SLOTS] {
        &self.slots
    }

    pub fn carried(&self) -> ItemStack {
        self.carried
    }

    pub fn get(&self, slot: usize) -> ItemStack {
        self.slots.get(slot).copied().unwrap_or_default()
    }

    pub fn set(&mut self, slot: usize, stack: ItemStack) {
        if let Some(s) = self.slots.get_mut(slot)
            && *s != stack
        {
            *s = stack;
            self.dirty |= 1 << slot;
        }
    }

    pub fn selected(&self) -> u8 {
        self.selected
    }

    pub fn select(&mut self, index: u8) {
        self.selected = index.min(8);
    }

    /// The slot of the item in this hand.
    pub fn hand(&self, off: bool) -> usize {
        if off {
            OFFHAND
        } else {
            HOTBAR.start + self.selected as usize
        }
    }

    /// What others see on the player: main hand, off hand, feet, legs, chest, head.
    pub fn equipment(&self) -> [ItemStack; 6] {
        [self.hand(false), OFFHAND, 8, 7, 6, 5].map(|s| self.slots[s])
    }

    /// Slots changed since the last call.
    pub fn take_dirty(&mut self) -> impl Iterator<Item = (usize, ItemStack)> + use<> {
        let (dirty, slots) = (std::mem::take(&mut self.dirty), self.slots);
        (0..SLOTS)
            .filter(move |s| dirty >> s & 1 != 0)
            .map(move |s| (s, slots[s]))
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty != 0
    }

    /// Puts as much as fits into the inventory: onto stacks of the same item first, the
    /// hand in use before others, then into free slots. The rest stays in `stack`.
    pub fn add(&mut self, stack: &mut ItemStack) {
        let hand = self.hand(false);
        let order = || [hand, OFFHAND].into_iter().chain(HOTBAR).chain(MAIN);
        for free in [false, true] {
            for i in order() {
                if stack.is_empty() {
                    return;
                }
                let wanted = if free {
                    // Nothing new goes into the off hand by itself.
                    i != OFFHAND && self.slots[i].is_empty()
                } else {
                    self.slots[i].stacks_with(*stack)
                };
                if wanted {
                    let mut s = self.slots[i];
                    s.fill(stack, u8::MAX);
                    self.set(i, s);
                }
            }
        }
    }

    /// Takes one item off a slot.
    pub fn use_one(&mut self, slot: usize) {
        let mut s = self.get(slot);
        s.split(1);
        self.set(slot, s);
    }

    /// Wears down the tool in a slot; true if that broke it.
    pub fn wear_out(&mut self, slot: usize, by: u8) -> bool {
        let mut s = self.get(slot);
        let max = s.item.max_damage();
        if by == 0 || max == 0 {
            return false;
        }
        s.damage += by as u16;
        let broken = s.damage >= max;
        self.set(slot, if broken { ItemStack::EMPTY } else { s });
        broken
    }

    pub fn swap_hands(&mut self) {
        let hand = self.hand(false);
        let (a, b) = (self.slots[hand], self.slots[OFFHAND]);
        self.set(hand, b);
        self.set(OFFHAND, a);
    }

    /// The window was closed: what the pointer and the crafting grid hold goes back.
    /// Returns what did not fit.
    pub fn close(&mut self) -> Vec<ItemStack> {
        self.drag = Drag::default();
        self.set(0, ItemStack::EMPTY);
        let mut loose = vec![std::mem::take(&mut self.carried)];
        for i in GRID {
            loose.push(self.slots[i]);
            self.set(i, ItemStack::EMPTY);
        }
        loose.iter_mut().for_each(|s| self.add(s));
        loose.retain(|s| !s.is_empty());
        loose
    }

    /// Empties everything and returns it.
    pub fn take_all(&mut self) -> Vec<ItemStack> {
        let mut all = vec![std::mem::take(&mut self.carried)];
        self.slots[0] = ItemStack::EMPTY;
        for i in 1..SLOTS {
            all.push(self.slots[i]);
            self.set(i, ItemStack::EMPTY);
        }
        all.retain(|s| !s.is_empty());
        all
    }

    /// Selects a hotbar slot with this item for a player in creative mode, as the
    /// "pick block" key does.
    pub fn pick(&mut self, item: ItemId, creative: bool) {
        if let Some(i) = HOTBAR.clone().find(|&i| self.slots[i].item == item) {
            self.selected = (i - HOTBAR.start) as u8;
            return;
        }
        let stored = MAIN.clone().find(|&i| self.slots[i].item == item);
        if stored.is_none() && !creative {
            return;
        }
        // A free place if there is one, else the hand in use.
        if !self.get(self.hand(false)).is_empty()
            && let Some(i) = HOTBAR.clone().find(|&i| self.slots[i].is_empty())
        {
            self.selected = (i - HOTBAR.start) as u8;
        }
        let hand = self.hand(false);
        let old = self.slots[hand];
        match stored {
            Some(i) => {
                self.set(hand, self.slots[i]);
                self.set(i, old);
            }
            None => self.set(hand, ItemStack::new(item, 1)),
        }
    }

    /// The parts of this inventory that other windows show, in their order.
    pub fn shown(&self) -> impl Iterator<Item = ItemStack> {
        self.slots[MAIN.start..HOTBAR.end].iter().copied()
    }

    /// What the crafting grid makes now. With `crafts` off, nothing.
    #[cfg(test)]
    pub fn update_result(&mut self, crafts: bool) {
        let result = if crafts {
            result_of(Menu::Inventory, &self.slots)
        } else {
            ItemStack::EMPTY
        };
        self.slots[0] = result;
    }

    /// Runs a click in the player's own window, or in another one with its contents.
    pub fn click(
        &mut self,
        c: &Click,
        other: Option<(Menu, &mut [ItemStack])>,
        creative: bool,
        crafts: bool,
    ) -> Clicked {
        let menu = other.as_ref().map_or(Menu::Inventory, |o| o.0);
        let before: Vec<ItemStack> = match &other {
            None => self.slots.to_vec(),
            Some((_, own)) => own.iter().copied().chain(self.shown()).collect(),
        };
        let mut board = Board {
            menu,
            slots: before.clone(),
            offhand: self.slots[OFFHAND],
            carried: self.carried,
            drag: &mut self.drag,
            creative,
            crafts,
            thrown: Vec::new(),
        };
        board.run(c);
        board.make_result();
        let Board {
            slots,
            offhand,
            carried,
            mut thrown,
            ..
        } = board;
        thrown.retain(|s| !s.is_empty());

        let mut client: Vec<Claim> = before.into_iter().map(Claim::of).collect();
        for (slot, claim) in &c.changed {
            if let Some(s) = usize::try_from(*slot).ok().and_then(|s| client.get_mut(s)) {
                *s = *claim;
            }
        }
        let differs = |i: &usize| client[*i] != Claim::of(slots[*i]);
        let made = menu.result().filter(differs).map(|i| (i, slots[i]));
        let wrong = (0..slots.len()).any(|i| Some(i) != menu.result() && differs(&i))
            || c.carried != Claim::of(carried);
        self.carried = carried;
        match other {
            None => self.slots.copy_from_slice(&slots),
            Some((_, own)) => {
                let (first, rest) = slots.split_at(own.len());
                own.copy_from_slice(first);
                self.slots[MAIN.start..HOTBAR.end].copy_from_slice(rest);
                self.slots[OFFHAND] = offhand;
            }
        }
        self.dirty = 0;
        Clicked {
            thrown,
            wrong,
            result: made,
        }
    }
}

impl Board<'_> {
    fn make_result(&mut self) {
        if let Some(i) = self.menu.result() {
            self.slots[i] = if self.crafts {
                result_of(self.menu, &self.slots)
            } else {
                ItemStack::EMPTY
            };
        }
    }

    /// The result was taken: one of everything that made it is gone.
    fn use_up(&mut self) {
        let parts = match self.menu.grid() {
            Some((first, width)) => first..first + width * width,
            None => 0..SMITHED,
        };
        for i in parts {
            let s = &mut self.slots[i];
            if s.is_empty() {
                continue;
            }
            let mut left = ItemStack::new(game::remainder(s.item), 1);
            s.split(1);
            if s.is_empty() {
                *s = left;
            } else {
                self.move_to(&mut left, self.player(), false);
                self.thrown.push(left);
            }
        }
        self.make_result();
    }

    /// Main inventory and hotbar in this window.
    fn player(&self) -> std::ops::Range<usize> {
        let main = self.main();
        main.start..main.end + 9
    }

    fn main(&self) -> std::ops::Range<usize> {
        match self.menu {
            Menu::Inventory => MAIN,
            m => m.size()..m.size() + 27,
        }
    }

    fn hotbar(&self) -> std::ops::Range<usize> {
        let end = self.main().end;
        end..end + 9
    }

    fn room(&self, slot: usize, item: ItemId) -> u8 {
        self.menu.room(slot, item)
    }

    fn set(&mut self, slot: usize, s: ItemStack) {
        self.slots[slot] = s;
    }

    fn run(&mut self, c: &Click) {
        if c.kind == ClickKind::Drag {
            return self.drag(c);
        }
        *self.drag = Drag::default();
        if c.slot == OUTSIDE {
            if c.kind == ClickKind::Pickup {
                let n = if c.button == 0 { u8::MAX } else { 1 };
                let s = self.carried.split(n);
                self.thrown.push(s);
            }
            return;
        }
        let Some(slot) = usize::try_from(c.slot)
            .ok()
            .filter(|s| *s < self.slots.len())
        else {
            return;
        };
        if self.menu.result() == Some(slot) {
            return self.take_result(c);
        }
        match c.kind {
            ClickKind::Pickup if matches!(c.button, 0 | 1) => self.pickup(slot, c.button == 1),
            ClickKind::QuickMove => self.quick_move(slot),
            ClickKind::Swap => {
                let other = match c.button {
                    0..=8 => Some(self.hotbar().start + c.button as usize),
                    40 if self.menu == Menu::Inventory => Some(OFFHAND),
                    40 => None,
                    _ => return,
                };
                let a = self.slots[slot];
                let b = other.map_or(self.offhand, |o| self.slots[o]);
                if !b.is_empty() && self.room(slot, b.item) < b.count {
                    return;
                }
                self.set(slot, b);
                match other {
                    Some(o) => self.set(o, a),
                    None => self.offhand = a,
                }
            }
            ClickKind::Clone if self.creative && self.carried.is_empty() => {
                let s = self.slots[slot];
                self.carried = s.sized(s.item.max_stack().min(s.count.saturating_mul(99)));
            }
            ClickKind::Throw if self.carried.is_empty() => {
                let mut s = self.slots[slot];
                let part = s.split(if c.button == 0 { 1 } else { u8::MAX });
                self.thrown.push(part);
                self.set(slot, s);
            }
            ClickKind::PickupAll if !self.carried.is_empty() && self.slots[slot].is_empty() => {
                // Stacks that are not full first.
                for full in [false, true] {
                    for i in 0..self.slots.len() {
                        let mut s = self.slots[i];
                        if Some(i) != self.menu.result()
                            && s.stacks_with(self.carried)
                            && (s.count >= s.item.max_stack()) == full
                        {
                            self.carried.fill(&mut s, u8::MAX);
                            self.set(i, s);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Left (everything) or right (half, or one) click on a slot.
    fn pickup(&mut self, slot: usize, right: bool) {
        let mut s = self.slots[slot];
        let room = self.room(slot, self.carried.item);
        if self.carried.is_empty() {
            let n = if right { s.count.div_ceil(2) } else { s.count };
            self.carried = s.split(n);
        } else if room == 0 {
            // Not a place for it, but more of the same can be taken from there.
            if s.stacks_with(self.carried) && s.count + self.carried.count <= s.item.max_stack() {
                self.carried.fill(&mut s, u8::MAX);
            }
        } else if s.is_empty() || s.stacks_with(self.carried) {
            if right {
                let mut one = self.carried.split(1);
                s.fill(&mut one, room);
                if !one.is_empty() {
                    self.carried = one.sized(self.carried.count + 1);
                }
            } else {
                s.fill(&mut self.carried, room);
            }
        } else if self.carried.count <= room {
            std::mem::swap(&mut s, &mut self.carried);
        }
        self.set(slot, s);
    }

    /// A click on what the window makes. It can only be taken, and all at once.
    fn take_result(&mut self, c: &Click) {
        let made = self.slots[self.menu.result().unwrap_or(0)];
        if made.is_empty() {
            return;
        }
        match c.kind {
            ClickKind::Pickup if matches!(c.button, 0 | 1) => {
                let mut left = made;
                let fits = self.carried.is_empty()
                    || self.carried.stacks_with(made)
                        && self.carried.count as u32 + made.count as u32
                            <= made.item.max_stack() as u32;
                if fits {
                    self.carried.fill(&mut left, u8::MAX);
                    self.use_up();
                }
            }
            ClickKind::QuickMove => {
                // As often as there is enough for it, and a place.
                for _ in 0..64 {
                    let mut left = self.slots[self.menu.result().unwrap_or(0)];
                    if !left.stacks_with(made) {
                        break;
                    }
                    self.move_to(&mut left, self.player(), true);
                    if left.count == made.count {
                        break;
                    }
                    self.thrown.push(left);
                    self.use_up();
                }
            }
            ClickKind::Swap if matches!(c.button, 0..=8) => {
                let to = self.hotbar().start + c.button as usize;
                if self.slots[to].is_empty() {
                    self.set(to, made);
                    self.use_up();
                }
            }
            ClickKind::Throw if self.carried.is_empty() => {
                self.thrown.push(made);
                self.use_up();
            }
            ClickKind::Clone if self.creative && self.carried.is_empty() => {
                self.carried = ItemStack::new(made.item, u8::MAX);
            }
            _ => {}
        }
    }

    /// Shift-click: to the other part of the window, or on the body.
    fn quick_move(&mut self, slot: usize) {
        let mut s = self.slots[slot];
        if s.is_empty() {
            return;
        }
        let (main, hotbar) = (self.main(), self.hotbar());
        let mine = self.player().contains(&slot);
        let before = s.count;
        let own = self.menu.size();
        match self.menu {
            Menu::Inventory => {
                let worn = ARMOR.clone().find(|&a| self.room(a, s.item) > 0);
                if slot >= ARMOR.end
                    && let Some(a) = worn
                    && self.slots[a].is_empty()
                {
                    let one = s.split(1);
                    self.set(a, one);
                } else if !mine {
                    self.move_to(&mut s, self.player(), false);
                }
            }
            Menu::Rows(_) | Menu::Shulker | Menu::Square | Menu::Hopper => {
                if mine {
                    self.move_to(&mut s, 0..own, false);
                } else {
                    self.move_to(&mut s, self.player(), true);
                }
                // These windows do not sort between main inventory and hotbar.
                return self.set(slot, s);
            }
            _ if !mine => {
                let last = matches!(self.menu, Menu::Furnace(_)) && slot == COOKED;
                self.move_to(&mut s, self.player(), last);
            }
            Menu::Crafting => self.move_to(&mut s, 1..own, false),
            Menu::Furnace(kind) => {
                if game::cooked(kind, s.item).is_some() {
                    self.move_to(&mut s, 0..1, false);
                } else if s.item.fuel().is_some() {
                    self.move_to(&mut s, 1..2, false);
                }
            }
            Menu::Smithing => self.move_to(&mut s, 0..SMITHED, false),
        }
        if mine && s.count == before {
            let to = if main.contains(&slot) { hotbar } else { main };
            self.move_to(&mut s, to, false);
        }
        self.set(slot, s);
    }

    fn move_to(&mut self, s: &mut ItemStack, to: std::ops::Range<usize>, backwards: bool) {
        for free in [false, true] {
            for i in to.clone() {
                let i = if backwards {
                    to.start + to.end - 1 - i
                } else {
                    i
                };
                let mut t = self.slots[i];
                let room = self.room(i, s.item);
                if t.is_empty() == free && !s.is_empty() && room > 0 {
                    t.fill(s, room);
                    self.set(i, t);
                }
            }
        }
    }

    fn drag(&mut self, c: &Click) {
        let (step, kind) = (c.button & 3, (c.button >> 2 & 3) as u8 + 1);
        let started = self.drag.kind == kind && !self.carried.is_empty();
        match step {
            0 if kind <= 2 || kind == 3 && self.creative => *self.drag = Drag { kind, slots: 0 },
            1 if started => {
                let slot = usize::try_from(c.slot).unwrap_or(usize::MAX);
                let free = slot < self.slots.len().min(128) && {
                    let s = self.slots[slot];
                    s.is_empty() || s.stacks_with(self.carried)
                };
                if free
                    && self.room(slot, self.carried.item) > 0
                    && self.carried.count as u32 > self.drag.slots.count_ones()
                {
                    self.drag.slots |= 1 << slot;
                }
            }
            2 if started => {
                let Drag { kind, slots } = std::mem::take(&mut *self.drag);
                let n = slots.count_ones() as u8;
                if n == 0 {
                    return;
                }
                if n == 1 && kind < 3 {
                    // One slot only: an ordinary click.
                    return self.pickup(slots.trailing_zeros() as usize, kind == 2);
                }
                let share = match kind {
                    1 => self.carried.count / n,
                    2 => 1,
                    _ => self.carried.item.max_stack(),
                };
                let whole = self.carried;
                for i in (0..self.slots.len()).filter(|i| slots >> i & 1 != 0) {
                    let mut part = if kind == 3 {
                        whole.sized(share)
                    } else {
                        self.carried.split(share)
                    };
                    let mut s = self.slots[i];
                    let room = self.room(i, whole.item);
                    s.fill(&mut part, room);
                    self.set(i, s);
                    if kind < 3 && !part.is_empty() {
                        // No room for all of its share: back to the pointer.
                        self.carried = whole.sized(self.carried.count + part.count);
                    }
                }
            }
            _ => *self.drag = Drag::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::item;

    fn stone(n: u8) -> ItemStack {
        ItemStack::new(item::STONE, n)
    }

    fn dirt(n: u8) -> ItemStack {
        ItemStack::new(item::DIRT, n)
    }

    fn with(slots: &[(usize, ItemStack)]) -> Inventory {
        let mut inv = Inventory::default();
        slots.iter().for_each(|(i, s)| inv.set(*i, *s));
        inv.take_dirty().for_each(drop);
        inv
    }

    fn click(inv: &mut Inventory, kind: ClickKind, slot: i16, button: i8) -> Vec<ItemStack> {
        let c = Click {
            window: 0,
            slot,
            button,
            kind,
            changed: Vec::new(),
            carried: Claim::default(),
        };
        inv.click(&c, None, false, true).thrown
    }

    /// Items of every kind, wherever they are.
    fn total(inv: &Inventory) -> u32 {
        let slots = inv.slots.iter().map(|s| s.count as u32).sum::<u32>();
        slots + inv.carried.count as u32
    }

    #[test]
    fn stacks() {
        assert_eq!(ItemStack::new(item::STONE, 200).count, 64);
        assert_eq!(ItemStack::new(item::ENDER_PEARL, 64).count, 16);
        assert_eq!(ItemStack::new(item::STONE, 0), ItemStack::EMPTY);
        assert_eq!(ItemStack::new(item::AIR, 5), ItemStack::EMPTY);
        let mut a = stone(10);
        assert_eq!(a.split(4), stone(4));
        assert_eq!((a, a.split(9), a), (stone(6), stone(6), ItemStack::EMPTY));
        let (mut a, mut b) = (stone(60), stone(10));
        a.fill(&mut b, u8::MAX);
        assert_eq!((a, b), (stone(64), stone(6)));
        a.fill(&mut dirt(1), u8::MAX);
        assert_eq!(a, stone(64), "different items never mix");
        let worn = ItemStack::with_damage(item::IRON_PICKAXE, 1, 5);
        assert!(!worn.stacks_with(ItemStack::new(item::IRON_PICKAXE, 1)));
        assert!(size_of::<ItemStack>() <= 8);
    }

    #[test]
    fn adding_fills_stacks_before_free_slots() {
        let mut inv = with(&[(40, stone(60)), (20, stone(63)), (OFFHAND, stone(1))]);
        let mut s = stone(64);
        inv.add(&mut s);
        assert!(s.is_empty());
        assert_eq!(inv.get(OFFHAND), stone(64));
        assert_eq!(inv.get(40), stone(61));
        assert_eq!(inv.get(20), stone(63));
        let changed: Vec<_> = inv.take_dirty().map(|d| d.0).collect();
        assert_eq!(changed, [40, OFFHAND]);

        let mut s = dirt(3);
        inv.add(&mut s);
        assert_eq!(inv.get(36), dirt(3), "the hand in use, as it is free");

        // Full: what does not fit stays.
        let mut inv = Inventory::default();
        for i in MAIN.chain(HOTBAR) {
            inv.set(i, dirt(64));
        }
        inv.set(30, stone(60));
        let mut s = stone(10);
        inv.add(&mut s);
        assert_eq!((s, inv.get(OFFHAND)), (stone(6), ItemStack::EMPTY));
    }

    #[test]
    fn left_and_right_clicks() {
        let mut inv = with(&[(9, stone(7))]);
        click(&mut inv, ClickKind::Pickup, 9, 1);
        assert_eq!((inv.carried, inv.get(9)), (stone(4), stone(3)));
        click(&mut inv, ClickKind::Pickup, 10, 1);
        assert_eq!((inv.carried, inv.get(10)), (stone(3), stone(1)));
        click(&mut inv, ClickKind::Pickup, 9, 0);
        assert_eq!((inv.carried, inv.get(9)), (ItemStack::EMPTY, stone(6)));

        inv.set(11, dirt(2));
        click(&mut inv, ClickKind::Pickup, 11, 0);
        click(&mut inv, ClickKind::Pickup, 9, 0);
        assert_eq!((inv.carried, inv.get(9)), (stone(6), dirt(2)), "swapped");
        assert_eq!(click(&mut inv, ClickKind::Pickup, OUTSIDE, 1), [stone(1)]);
        assert_eq!(click(&mut inv, ClickKind::Pickup, OUTSIDE, 0), [stone(5)]);
        assert!(inv.carried.is_empty());

        // One more onto a full stack does nothing.
        let mut inv = with(&[(9, stone(64)), (10, stone(1))]);
        click(&mut inv, ClickKind::Pickup, 10, 0);
        click(&mut inv, ClickKind::Pickup, 9, 1);
        assert_eq!((inv.carried, inv.get(9)), (stone(1), stone(64)));
        // Nothing can be put into the crafting result.
        click(&mut inv, ClickKind::Pickup, 0, 0);
        assert_eq!((inv.carried, inv.get(0)), (stone(1), ItemStack::EMPTY));
    }

    #[test]
    fn armor_slots_take_only_their_piece() {
        let helmet = ItemStack::new(item::IRON_HELMET, 1);
        let mut inv = with(&[(9, helmet), (10, stone(5))]);
        click(&mut inv, ClickKind::QuickMove, 9, 0);
        assert_eq!((inv.get(5), inv.get(9)), (helmet, ItemStack::EMPTY));
        assert_eq!(inv.equipment()[5], helmet);
        click(&mut inv, ClickKind::Pickup, 10, 0);
        for slot in 5..9 {
            click(&mut inv, ClickKind::Pickup, slot, 0);
        }
        assert_eq!((inv.carried, inv.get(5)), (stone(5), helmet));
        inv.close();
        click(&mut inv, ClickKind::QuickMove, 5, 0);
        assert!(inv.get(5).is_empty());
        assert_eq!(total(&inv), 6);
    }

    #[test]
    fn shift_click_moves_between_parts() {
        let mut inv = with(&[(9, stone(40)), (36, stone(50)), (37, dirt(1))]);
        click(&mut inv, ClickKind::QuickMove, 9, 0);
        assert_eq!((inv.get(36), inv.get(38)), (stone(64), stone(26)));
        click(&mut inv, ClickKind::QuickMove, 37, 0);
        assert_eq!(inv.get(9), dirt(1));
        assert_eq!(total(&inv), 91);
    }

    #[test]
    fn number_keys_throwing_and_gathering() {
        let mut inv = with(&[
            (9, stone(5)),
            (38, dirt(3)),
            (12, stone(64)),
            (13, stone(9)),
        ]);
        click(&mut inv, ClickKind::Swap, 9, 2);
        assert_eq!((inv.get(9), inv.get(38)), (dirt(3), stone(5)));
        click(&mut inv, ClickKind::Swap, 9, 40);
        assert_eq!(inv.get(OFFHAND), dirt(3));
        for bad in [-1, 9, 39, 41, 127] {
            click(&mut inv, ClickKind::Swap, 38, bad);
        }
        assert_eq!(inv.get(38), stone(5));
        assert_eq!(click(&mut inv, ClickKind::Throw, 38, 0), [stone(1)]);
        assert_eq!(
            click(&mut inv, ClickKind::Throw, OFFHAND as i16, 1),
            [dirt(3)]
        );

        click(&mut inv, ClickKind::Pickup, 38, 0);
        click(&mut inv, ClickKind::PickupAll, 38, 0);
        assert_eq!(inv.carried, stone(64));
        assert_eq!((inv.get(12), inv.get(13)), (stone(13), ItemStack::EMPTY));
    }

    #[test]
    fn dragging_spreads_the_stack() {
        let mut inv = with(&[(9, stone(10))]);
        click(&mut inv, ClickKind::Pickup, 9, 0);
        let drag = |inv: &mut Inventory, kind: i8, slots: &[i16]| {
            click(inv, ClickKind::Drag, OUTSIDE, kind << 2);
            for s in slots {
                click(inv, ClickKind::Drag, *s, kind << 2 | 1);
            }
            click(inv, ClickKind::Drag, OUTSIDE, kind << 2 | 2);
        };
        drag(&mut inv, 0, &[10, 11, 12]);
        assert_eq!([10, 11, 12].map(|i| inv.get(i)), [stone(3); 3]);
        assert_eq!(inv.carried, stone(1));
        drag(&mut inv, 1, &[13, 14]);
        assert_eq!((inv.get(13), inv.get(14)), (stone(1), ItemStack::EMPTY));
        assert_eq!(total(&inv), 10);

        // A share that does not fit goes back to the pointer.
        let mut inv = with(&[(9, stone(20)), (10, stone(60)), (11, dirt(1))]);
        click(&mut inv, ClickKind::Pickup, 9, 0);
        drag(&mut inv, 0, &[10, 12, 11, 0]);
        assert_eq!((inv.get(10), inv.get(12)), (stone(64), stone(10)));
        assert_eq!((inv.carried, total(&inv)), (stone(6), 81));
        // Copying stacks is for creative mode.
        drag(&mut inv, 2, &[20, 21]);
        assert_eq!(total(&inv), 81);
    }

    #[test]
    fn wrong_predictions_are_noticed() {
        let mut inv = with(&[(9, stone(5))]);
        let claim = Claim::of;
        let mut c = Click {
            window: 0,
            slot: 9,
            button: 0,
            kind: ClickKind::Pickup,
            changed: vec![(9, Claim::default())],
            carried: claim(stone(5)),
        };
        let mut honest = inv.clone();
        let click = |inv: &mut Inventory, c: &Click| {
            let done = inv.click(c, None, false, true);
            assert!(done.thrown.is_empty() && done.result.is_none());
            done.wrong
        };
        assert!(!click(&mut honest, &c));
        c.carried = claim(ItemStack::new(item::DIAMOND, 5));
        assert!(click(&mut inv, &c));
        assert_eq!(inv.carried, stone(5), "the claim changes nothing");
        let mut inv = with(&[(9, stone(5))]);
        c.carried = claim(stone(5));
        c.changed
            .push((30, claim(ItemStack::new(item::DIAMOND, 64))));
        c.changed.push((-7, claim(stone(1))));
        c.changed.push((i16::MAX, claim(stone(1))));
        assert!(click(&mut inv, &c));
        assert!(inv.get(30).is_empty());
    }

    /// A click in a window with contents of its own.
    fn click_in(
        inv: &mut Inventory,
        menu: Menu,
        own: &mut [ItemStack],
        kind: ClickKind,
        slot: i16,
        button: i8,
    ) -> Vec<ItemStack> {
        let c = Click {
            window: 1,
            slot,
            button,
            kind,
            changed: Vec::new(),
            carried: Claim::default(),
        };
        inv.click(&c, Some((menu, own)), false, true).thrown
    }

    #[test]
    fn crafting_in_the_inventory() {
        let logs = ItemStack::new(item::OAK_LOG, 3);
        let mut inv = with(&[(36, logs)]);
        click(&mut inv, ClickKind::Pickup, 36, 0);
        click(&mut inv, ClickKind::Pickup, 1, 0);
        let planks = |n| ItemStack::new(item::OAK_PLANKS, n);
        assert_eq!(inv.get(0), planks(4));
        click(&mut inv, ClickKind::Pickup, 0, 0);
        assert_eq!((inv.carried, inv.get(1).count), (planks(4), 2));
        // Shift-click makes as many as there are, into the end of the hotbar.
        click(&mut inv, ClickKind::QuickMove, 0, 0);
        assert_eq!((inv.get(44), inv.get(0)), (planks(8), ItemStack::EMPTY));
        assert!(inv.get(1).is_empty());
        // What is in the grid comes back, what it could have made does not.
        click(&mut inv, ClickKind::Pickup, 1, 0);
        assert_eq!(inv.get(0), ItemStack::new(item::OAK_BUTTON, 1));
        click(&mut inv, ClickKind::Pickup, 1, 0);
        for i in 1..5 {
            click(&mut inv, ClickKind::Pickup, i, 1);
        }
        assert_eq!(inv.get(0), ItemStack::new(item::CRAFTING_TABLE, 1));
        assert!(inv.close().is_empty());
        assert_eq!(total(&inv), 12);
        // Without the feature nothing comes out.
        let mut inv = with(&[(1, logs)]);
        inv.update_result(false);
        assert!(inv.get(0).is_empty());
        inv.update_result(true);
        assert_eq!(inv.get(0), planks(4));
    }

    #[test]
    fn worn_tools_and_buckets() {
        let worn = |d| ItemStack::with_damage(item::IRON_PICKAXE, 1, d);
        let mut inv = with(&[(1, worn(200)), (2, worn(150))]);
        inv.update_result(true);
        // 50 + 100 left, and 5% of 250 on top.
        assert_eq!(inv.get(0), worn(250 - 162));

        let one = |i| ItemStack::new(i, 1);
        let mut table = vec![ItemStack::EMPTY; 10];
        let (m, s, w) = (item::MILK_BUCKET, item::SUGAR, item::WHEAT);
        for (i, x) in [m, m, m, s, item::EGG, s, w, w, w].into_iter().enumerate() {
            table[i + 1] = one(x);
        }
        let mut inv = Inventory::default();
        click_in(
            &mut inv,
            Menu::Crafting,
            &mut table,
            ClickKind::Pickup,
            20,
            0,
        );
        assert_eq!(table[0], one(item::CAKE));
        click_in(
            &mut inv,
            Menu::Crafting,
            &mut table,
            ClickKind::QuickMove,
            0,
            0,
        );
        assert_eq!(inv.get(44), one(item::CAKE));
        let left = [1, 2, 3].map(|i: usize| table[i]);
        assert_eq!(left, [one(item::BUCKET); 3]);
        assert!(table[4..].iter().all(|s| s.is_empty()));
    }

    #[test]
    fn chests_and_furnaces() {
        let menu = Menu::Rows(3);
        let mut chest = vec![ItemStack::EMPTY; 27];
        let mut inv = with(&[(9, stone(10)), (36, dirt(5))]);
        use ClickKind::*;
        // The player's slots follow those of the chest.
        click_in(&mut inv, menu, &mut chest, QuickMove, 27, 0);
        click_in(&mut inv, menu, &mut chest, QuickMove, 54, 0);
        assert_eq!((chest[0], chest[1]), (stone(10), dirt(5)));
        assert!(inv.get(9).is_empty() && inv.get(36).is_empty());
        click_in(&mut inv, menu, &mut chest, QuickMove, 0, 0);
        assert_eq!(inv.get(44), stone(10), "to the end of the hotbar");
        click_in(&mut inv, menu, &mut chest, Swap, 1, 40);
        assert_eq!((inv.get(OFFHAND), chest[1]), (dirt(5), ItemStack::EMPTY));
        click_in(&mut inv, menu, &mut chest, Swap, 2, 8);
        assert_eq!((inv.get(44), chest[2]), (ItemStack::EMPTY, stone(10)));
        // Out of the window's range nothing happens.
        click_in(&mut inv, menu, &mut chest, Pickup, 63, 0);
        assert!(inv.carried.is_empty());

        let menu = Menu::Furnace(Cooking::Smelting);
        let mut own = vec![ItemStack::EMPTY; 3];
        let ore = ItemStack::new(item::RAW_IRON, 4);
        let coal = ItemStack::new(item::COAL, 2);
        let mut inv = with(&[(9, ore), (10, coal), (11, stone(3))]);
        for slot in [3, 4, 5] {
            click_in(&mut inv, menu, &mut own, QuickMove, slot, 0);
        }
        // Stone melts too, but the place is taken: it goes to the hotbar.
        assert_eq!(own, [ore, coal, ItemStack::EMPTY]);
        assert_eq!(inv.get(36), stone(3));
        // Stone does not burn, and nothing goes where the result comes out.
        click_in(&mut inv, menu, &mut own, Pickup, 30, 0);
        click_in(&mut inv, menu, &mut own, Pickup, 1, 0);
        click_in(&mut inv, menu, &mut own, Pickup, 2, 0);
        assert_eq!((own[1], own[2]), (coal, ItemStack::EMPTY));
        assert_eq!(inv.carried, stone(3));
    }

    #[test]
    fn smithing_keeps_the_wear() {
        let mut own = vec![ItemStack::EMPTY; 4];
        own[0] = ItemStack::new(item::NETHERITE_UPGRADE_SMITHING_TEMPLATE, 1);
        own[1] = ItemStack::with_damage(item::DIAMOND_SWORD, 1, 100);
        own[2] = ItemStack::new(item::NETHERITE_INGOT, 2);
        let mut inv = Inventory::default();
        let menu = Menu::Smithing;
        click_in(&mut inv, menu, &mut own, ClickKind::Pickup, 20, 0);
        click_in(&mut inv, menu, &mut own, ClickKind::Pickup, 3, 0);
        let sword = ItemStack::with_damage(item::NETHERITE_SWORD, 1, 100);
        assert_eq!(inv.carried, sword);
        assert_eq!(own[2], ItemStack::new(item::NETHERITE_INGOT, 1));
        assert!(own[0].is_empty() && own[1].is_empty() && own[3].is_empty());
    }

    #[test]
    fn no_click_makes_or_loses_items() {
        let mut inv = with(&[
            (9, stone(64)),
            (10, dirt(33)),
            (36, stone(5)),
            (44, ItemStack::new(item::IRON_BOOTS, 1)),
        ]);
        let all = total(&inv);
        let mut thrown = 0;
        let mut r = 1u32;
        let mut next = |n: u32| {
            r = r.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (r >> 8) % n
        };
        let kinds = [
            ClickKind::Pickup,
            ClickKind::QuickMove,
            ClickKind::Swap,
            ClickKind::Clone,
            ClickKind::Throw,
            ClickKind::Drag,
            ClickKind::PickupAll,
        ];
        for step in 0..200_000 {
            let kind = kinds[next(7) as usize];
            let slot = match next(12) {
                0 => OUTSIDE,
                1 => next(65_536) as u16 as i16,
                _ => next(SLOTS as u32) as i16,
            };
            let button = match next(4) {
                0 => next(256) as u8 as i8,
                _ => next(12) as i8,
            };
            let c = Click {
                window: 0,
                slot,
                button,
                kind,
                changed: Vec::new(),
                carried: Claim::default(),
            };
            // Crafting does make items.
            let out = inv.click(&c, None, false, false).thrown;
            thrown += out.iter().map(|s| s.count as u32).sum::<u32>();
            assert_eq!(
                total(&inv) + thrown,
                all,
                "step {step}: {kind:?} {slot} {button}"
            );
            for s in inv.slots.iter().chain([&inv.carried]) {
                assert!(s.count <= s.item.max_stack());
                assert_eq!(s.count == 0, *s == ItemStack::EMPTY);
            }
            // Throwing would soon leave nothing to click on.
            for mut s in out {
                thrown -= s.count as u32;
                inv.add(&mut s);
                thrown += s.count as u32;
            }
        }
    }

    #[test]
    fn closing_returns_the_loose_items() {
        let mut inv = with(&[(1, stone(5)), (9, dirt(2))]);
        click(&mut inv, ClickKind::Pickup, 9, 0);
        assert!(inv.close().is_empty());
        assert_eq!((inv.get(36), inv.get(37)), (dirt(2), stone(5)));
        assert_eq!(inv.take_all().len(), 2);
        assert_eq!(total(&inv), 0);
    }

    #[test]
    fn tools_wear_out() {
        let mut inv = with(&[(36, ItemStack::with_damage(item::IRON_PICKAXE, 1, 248))]);
        assert!(!inv.wear_out(36, 1));
        assert_eq!(inv.get(36).damage, 249);
        assert!(inv.wear_out(36, 1));
        assert!(inv.get(36).is_empty());
        assert!(!inv.wear_out(36, 1));
    }

    #[test]
    fn pick_block() {
        let mut inv = with(&[(36, dirt(1)), (40, stone(1)), (20, dirt(9))]);
        inv.pick(item::STONE, true);
        assert_eq!(inv.selected(), 4);
        inv.pick(item::GLASS, false);
        assert_eq!(inv.selected(), 4, "survival players need to have it");
        inv.pick(item::GLASS, true);
        assert_eq!(inv.get(inv.hand(false)).item, item::GLASS);
        assert_eq!(inv.selected(), 1, "in a free slot");
    }
}
