//! A set of places that goes through them in the order in which the game's sets do. Some
//! random choices are made for one place after the other, so that order is part of the
//! world.

use super::blocks::Pos;

/// A hash table with chains. As in the game's language, a long chain is turned into a
/// search tree, which changes its order.
#[derive(Default)]
pub struct Places {
    slots: Vec<Chain>,
    len: usize,
    /// Nothing is in the slots before this one.
    first: usize,
}

/// Chains become trees at this length, if the table is not small.
const LONG: usize = 8;
const SMALL_TABLE: usize = 64;
/// Trees that are cut in two become chains again at this length.
const SHORT: usize = 6;

fn hash([x, y, z]: Pos) -> i32 {
    let hash = y.wrapping_add(z.wrapping_mul(31)).wrapping_mul(31);
    let hash = hash.wrapping_add(x);
    hash ^ (hash as u32 >> 16) as i32
}

impl Places {
    fn slot(&self, p: Pos) -> usize {
        hash(p) as usize & (self.slots.len() - 1)
    }

    pub fn has(&self, p: Pos) -> bool {
        !self.slots.is_empty() && self.slots[self.slot(p)].order.contains(&p)
    }

    pub fn add(&mut self, p: Pos) {
        if self.slots.is_empty() {
            self.slots.resize_with(16, Chain::default);
        }
        let slot = self.slot(p);
        if self.slots[slot].order.contains(&p) {
            return;
        }
        self.slots[slot].add(p);
        self.first = self.first.min(slot);
        self.len += 1;
        if self.slots[slot].tree.is_none() && self.slots[slot].order.len() > LONG {
            if self.slots.len() < SMALL_TABLE {
                self.grow();
            } else {
                self.slots[slot].make_tree();
            }
        }
        if self.len > self.slots.len() / 4 * 3 {
            self.grow();
        }
    }

    fn grow(&mut self) {
        let size = self.slots.len();
        self.first = 0;
        for slot in 0..size {
            let chain = &mut self.slots[slot];
            let moves = |p: &Pos| hash(*p) as usize & size != 0;
            if chain.tree.is_some()
                && (chain.order.iter().all(moves) || !chain.order.iter().any(moves))
            {
                let all_move = chain.order.first().is_some_and(moves);
                let chain = if all_move {
                    std::mem::take(chain)
                } else {
                    Chain::default()
                };
                self.slots.push(chain);
                continue;
            }
            let was_tree = chain.tree.take().is_some();
            let (high, low) = chain.order.drain(..).partition::<Vec<_>, _>(moves);
            let half = |order: Vec<Pos>| {
                let mut half = Chain { order, tree: None };
                if was_tree && half.order.len() > SHORT {
                    half.make_tree();
                }
                half
            };
            self.slots[slot] = half(low);
            self.slots.push(half(high));
        }
    }

    /// Takes out the first one.
    pub fn pop(&mut self) -> Option<Pos> {
        if self.len == 0 {
            return None;
        }
        while self.slots[self.first].order.is_empty() {
            self.first += 1;
        }
        self.len -= 1;
        Some(self.slots[self.first].order.remove(0))
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = Pos> {
        self.slots.iter().flat_map(|c| &c.order).copied()
    }

    /// From the lowest to the highest.
    pub fn by_height(&self) -> Vec<Pos> {
        let mut all: Vec<_> = self.iter().collect();
        all.sort_by_key(|p| p[1]);
        all
    }
}

#[derive(Default)]
struct Chain {
    order: Vec<Pos>,
    tree: Option<Tree>,
}

impl Chain {
    fn add(&mut self, p: Pos) {
        let Some(tree) = &mut self.tree else {
            self.order.push(p);
            return;
        };
        let parent = tree.add(p).map(|n| tree.nodes[n].place);
        let after = parent.and_then(|p| self.order.iter().position(|o| *o == p));
        self.order.insert(after.map_or(0, |i| i + 1), p);
        self.root_to_front();
    }

    fn make_tree(&mut self) {
        let mut tree = Tree::default();
        for p in &self.order {
            tree.add(*p);
        }
        self.tree = Some(tree);
        self.root_to_front();
    }

    fn root_to_front(&mut self) {
        let root = self.tree.as_ref().map(|t| t.nodes[t.root].place);
        if let Some(i) = self.order.iter().position(|p| Some(*p) == root) {
            self.order[..=i].rotate_right(1);
        }
    }
}

/// A red-black tree by hash. Only its shape matters, for it decides the order above.
#[derive(Default)]
struct Tree {
    nodes: Vec<Node>,
    root: usize,
}

struct Node {
    place: Pos,
    parent: Option<usize>,
    /// Left and right.
    children: [Option<usize>; 2],
    red: bool,
}

impl Tree {
    /// Adds a node and returns what it was put under.
    fn add(&mut self, place: Pos) -> Option<usize> {
        let new = self.nodes.len();
        let mut parent = None;
        let mut at = (new > 0).then_some(self.root);
        let mut side = 0;
        while let Some(n) = at {
            parent = at;
            side = usize::from(hash(place) > hash(self.nodes[n].place));
            at = self.nodes[n].children[side];
        }
        self.nodes.push(Node {
            place,
            parent,
            children: [None; 2],
            red: true,
        });
        match parent {
            Some(p) => self.nodes[p].children[side] = Some(new),
            None => self.root = new,
        }
        self.balance(new);
        parent
    }

    fn balance(&mut self, mut n: usize) {
        loop {
            let Some(parent) = self.nodes[n].parent else {
                self.nodes[n].red = false;
                return;
            };
            let Some(grand) = self.nodes[parent].parent else {
                return;
            };
            if !self.nodes[parent].red {
                return;
            }
            let side = usize::from(self.nodes[grand].children[1] == Some(parent));
            let uncle = self.nodes[grand].children[1 - side];
            if let Some(uncle) = uncle.filter(|u| self.nodes[*u].red) {
                self.nodes[uncle].red = false;
                self.nodes[parent].red = false;
                self.nodes[grand].red = true;
                n = grand;
                continue;
            }
            let mut parent = parent;
            if self.nodes[parent].children[1 - side] == Some(n) {
                self.rotate(parent, side);
                (n, parent) = (parent, n);
            }
            self.nodes[parent].red = false;
            self.nodes[grand].red = true;
            self.rotate(grand, 1 - side);
        }
    }

    /// Lets a node go down to a side, and the child from the other side up.
    fn rotate(&mut self, n: usize, side: usize) {
        let Some(up) = self.nodes[n].children[1 - side] else {
            return;
        };
        let inner = self.nodes[up].children[side];
        self.nodes[n].children[1 - side] = inner;
        if let Some(i) = inner {
            self.nodes[i].parent = Some(n);
        }
        let parent = self.nodes[n].parent;
        self.nodes[up].parent = parent;
        match parent {
            Some(p) => {
                let side = usize::from(self.nodes[p].children[1] == Some(n));
                self.nodes[p].children[side] = Some(up);
            }
            None => self.root = up,
        }
        self.nodes[up].children[side] = Some(n);
        self.nodes[n].parent = Some(up);
    }
}
