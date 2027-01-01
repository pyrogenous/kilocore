//! Names of blocks, items, properties and values, for files that say what something is
//! in words.
//!
//! `names.txt` is generated together with the tables: one line each for the blocks and
//! the items in the order of their IDs, and for [`Prop`](super::Prop) and
//! [`Value`](super::Value) in the order of the enums. The maps are made when the first
//! file is read or written.

use super::{BlockId, BlockState, ItemId};
use std::collections::HashMap;
use std::sync::OnceLock;

const TEXT: &str = include_str!("names.txt");
const PREFIX: &str = "minecraft:";

struct Names {
    blocks: Vec<&'static str>,
    items: Vec<&'static str>,
    props: Vec<&'static str>,
    values: Vec<&'static str>,
    block_ids: HashMap<&'static str, u16>,
    item_ids: HashMap<&'static str, u16>,
}

fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut lines = TEXT
            .lines()
            .map(|l| l.split(' ').collect::<Vec<&'static str>>());
        let mut line = || lines.next().unwrap_or_default();
        let (blocks, items, props, values) = (line(), line(), line(), line());
        let ids = |names: &[&'static str]| {
            let ids = names.iter().enumerate();
            ids.map(|(i, n)| (*n, i as u16)).collect()
        };
        Names {
            block_ids: ids(&blocks),
            item_ids: ids(&items),
            blocks,
            items,
            props,
            values,
        }
    })
}

/// The name without `minecraft:`, which is also what no namespace means.
fn plain(name: &str) -> &str {
    name.strip_prefix(PREFIX).unwrap_or(name)
}

impl BlockId {
    pub fn by_name(name: &str) -> Option<Self> {
        names().block_ids.get(plain(name)).copied().map(Self)
    }

    /// Without `minecraft:`.
    pub fn name(self) -> &'static str {
        names().blocks[self.0 as usize]
    }
}

impl ItemId {
    pub fn by_name(name: &str) -> Option<Self> {
        names().item_ids.get(plain(name)).copied().map(Self)
    }

    /// Without `minecraft:`.
    pub fn name(self) -> &'static str {
        names().items[self.0 as usize]
    }
}

impl BlockState {
    /// Names of the block's properties and of the values they have.
    pub fn properties(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let index = self.0 - self.block().info().first;
        self.props().map(move |(p, values, stride)| {
            let value = values[(index / stride) as usize % values.len()];
            (names().props[p as usize], names().values[value as usize])
        })
    }

    /// The block's default state with these properties. Names the block does not know
    /// are ignored, as vanilla does.
    pub fn named<'a>(
        block: BlockId,
        properties: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        let mut state = block.state();
        for (name, value) in properties {
            let known = state.props().find(|p| names().props[p.0 as usize] == name);
            if let Some((p, values, _)) = known {
                let value = values
                    .iter()
                    .find(|v| names().values[**v as usize] == value);
                state = value.map_or(state, |v| state.with(p, *v));
            }
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Prop, Value, block, item};
    use super::*;

    #[test]
    fn every_state_has_a_name_of_its_own() {
        for id in 0..super::super::tables::STATE_COUNT {
            let s = BlockState(id);
            let block = BlockId::by_name(s.block().name()).unwrap();
            assert_eq!(BlockState::named(block, s.properties()), s);
        }
    }

    #[test]
    fn known_names() {
        assert_eq!(BlockId::by_name("minecraft:stone"), Some(block::STONE));
        assert_eq!(BlockId::by_name("other:stone"), None);
        assert_eq!(
            ItemId::by_name("diamond_pickaxe"),
            Some(item::DIAMOND_PICKAXE)
        );
        assert_eq!(item::TORCH.name(), "torch");
        let stairs = block::OAK_STAIRS.state().with(Prop::Half, Value::Top);
        assert!(stairs.properties().any(|p| p == ("half", "top")));
        let odd = [("half", "sideways"), ("colour", "red"), ("facing", "east")];
        let s = BlockState::named(block::OAK_STAIRS, odd);
        assert!(s.is(Prop::Facing, Value::East) && s.is(Prop::Half, Value::Bottom));
    }
}
