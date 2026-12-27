//! What changed between two versions of a list of blocks, told by identity: a block that nothing
//! touched is the same shared data in both ([`Block::same`]), so finding the others compares
//! addresses and reads no text.

use crate::model::Block;
use rustc_hash::FxHashMap as HashMap;
use std::ops::Range;

/// The blocks at `old` made way for those at `new` (either may be empty). Between two changes the
/// blocks are the same ones in the same order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change { pub old: Range<usize>, pub new: Range<usize> }

/// From `old` to `new`, in order. A block moved elsewhere is gone from one place and new in another.
pub fn changes(old: &[Block], new: &[Block]) -> Vec<Change> {
    let head = old.iter().zip(new).take_while(|(a, b)| a.same(b)).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a.same(b)).count();
    let (olds, news) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    if olds.is_empty() && news.is_empty() { return vec![] }
    // The longest run of blocks that kept their order: `ends[n]` is the pair ending the best run of
    // n + 1 so far, each pair knows the one before it.
    let at: HashMap<*const crate::model::BlockData, usize> = olds.iter().enumerate().map(|(i, b)| (&**b as *const _, i)).collect();
    let (mut pairs, mut ends): (Vec<(usize, usize, Option<usize>)>, Vec<usize>) = (vec![], vec![]);
    for (j, b) in news.iter().enumerate() {
        let Some(&i) = at.get(&(&**b as *const _)) else { continue };
        let n = ends.partition_point(|&e| pairs[e].0 < i);
        pairs.push((i, j, n.checked_sub(1).map(|n| ends[n])));
        if n == ends.len() { ends.push(pairs.len() - 1) } else { ends[n] = pairs.len() - 1 }
    }
    let mut kept: Vec<(usize, usize)> = std::iter::successors(ends.last().copied(), |&e| pairs[e].2).map(|e| (pairs[e].0, pairs[e].1)).collect();
    kept.reverse();
    kept.push((olds.len(), news.len()));
    let (mut out, mut i, mut j) = (vec![], 0, 0);
    for (a, b) in kept {
        if a > i || b > j { out.push(Change { old: head + i..head + a, new: head + j..head + b }); }
        (i, j) = (a + 1, b + 1);
    }
    out
}

/// Bring a list with one entry per block of the old version up to the new one: the entry for each
/// new block `i` is `make(i)`. Returns the entries of the blocks that are gone, in order.
pub fn apply<T>(list: &mut Vec<T>, changes: &[Change], mut make: impl FnMut(usize) -> T) -> Vec<T> {
    let mut gone = vec![];
    if changes.iter().all(|c| c.old.len() == c.new.len()) {
        for c in changes { gone.extend(list.iter_mut().skip(c.old.start).take(c.old.len()).zip(c.new.clone()).map(|(t, i)| std::mem::replace(t, make(i)))); }
    } else if let [c] = changes {
        gone.extend(list.splice(c.old.clone(), c.new.clone().map(make)));
    } else {
        let grown = changes.iter().map(|c| c.new.len()).sum::<usize>();
        let mut rest = std::mem::take(list).into_iter();
        list.reserve(rest.len() + grown);
        let mut at = 0;
        for c in changes {
            list.extend(rest.by_ref().take(c.old.start - at));
            gone.extend(rest.by_ref().take(c.old.len()));
            list.extend(c.new.clone().map(&mut make));
            at = c.old.end;
        }
        list.extend(rest);
    }
    gone
}

/// Something worked out from each top-level block, kept from one version of a document to the next so
/// that only the blocks that changed are worked out again.
#[derive(Clone)]
pub struct PerBlock<T> { blocks: Vec<Block>, of: Vec<T> }

impl<T> Default for PerBlock<T> {
    fn default() -> Self { PerBlock { blocks: vec![], of: vec![] } }
}

impl<T> PerBlock<T> {
    /// The version `now`. Returns what changed since the last one, and what the blocks that are gone gave.
    pub fn update(&mut self, now: &[Block], mut make: impl FnMut(&Block) -> T) -> (Vec<Change>, Vec<T>) {
        let changes = changes(&self.blocks, now);
        apply(&mut self.blocks, &changes, |i| now[i].clone());
        let gone = apply(&mut self.of, &changes, |i| make(&now[i]));
        (changes, gone)
    }

    pub fn all(&self) -> &[T] { &self.of }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(blocks: &[Block]) -> Vec<String> { blocks.iter().map(|b| b.text.text.clone()).collect() }

    /// Changes lead from one list to the other, and leave nothing in them that both share in order.
    #[test]
    fn changes_lead_from_the_old_list_to_the_new_one() {
        let mut seed = 7u64;
        let mut roll = |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n.max(1) as u64) as usize };
        for round in 0..2000 {
            let old: Vec<Block> = (0..roll(12)).map(|i| Block::text(&i.to_string())).collect();
            let mut new = old.clone();
            for k in 0..roll(5) {
                let at = roll(new.len());
                match roll(5) {
                    0 => new.insert(at, Block::text(&format!("new {k}"))),
                    1 if !new.is_empty() => { new.remove(at); }
                    2 if !new.is_empty() => new[at].text.text.push('!'),
                    3 if !new.is_empty() => { let b = new.remove(at); let to = roll(new.len() + 1); new.insert(to, b); }
                    4 => new.drain(at..).for_each(drop),
                    _ => {}
                }
            }
            let found = changes(&old, &new);
            let mut list = names(&old);
            let gone = apply(&mut list, &found, |i| new[i].text.text.clone());
            assert_eq!(list, names(&new), "round {round}: {found:?}");
            assert_eq!(gone, found.iter().flat_map(|c| names(&old[c.old.clone()])).collect::<Vec<_>>());
            for pair in found.windows(2) { assert!(pair[0].old.end < pair[1].old.start && pair[0].new.end < pair[1].new.start, "{found:?}"); }
            for c in &found { assert!(!c.old.is_empty() || !c.new.is_empty()); }
            if old.iter().zip(&new).all(|(a, b)| a.same(b)) && old.len() == new.len() { assert!(found.is_empty()); }
        }
    }

    #[test]
    fn a_moved_block_leaves_the_others_alone() {
        let old: Vec<Block> = (0..50).map(|i| Block::text(&i.to_string())).collect();
        for (from, to) in [(0, 49), (49, 0), (10, 30), (30, 10)] {
            let mut new = old.clone();
            let b = new.remove(from);
            new.insert(to, b);
            let found = changes(&old, &new);
            assert_eq!(found.iter().map(|c| c.new.len()).sum::<usize>(), 1, "{from} to {to}: {found:?}");
        }
    }

    #[test]
    fn only_changed_blocks_are_worked_out_again() {
        let mut blocks: Vec<Block> = (0..100).map(|i| Block::text(&"x".repeat(i))).collect();
        let (mut kept, mut ran) = (PerBlock::default(), 0);
        kept.update(&blocks, |b| { ran += 1; b.text.len() });
        assert_eq!(ran, 100);
        blocks[40].text.text.push('x');
        blocks.remove(3);
        blocks.insert(70, Block::text("xx"));
        ran = 0;
        let (found, gone) = kept.update(&blocks, |b| { ran += 1; b.text.len() });
        assert_eq!((ran, found.len(), gone), (2, 3, vec![3, 40]));
        assert_eq!(kept.all(), blocks.iter().map(|b| b.text.len()).collect::<Vec<_>>());
        assert!(kept.update(&blocks, |_| unreachable!()).0.is_empty());
    }
}
