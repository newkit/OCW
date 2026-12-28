//! Compact stores for a [`super::JunctionSet`]: the slots of what it makes
//! at its first use, and the edges at each vertex (spec 10G *Where a
//! phone's memory goes*). A set over a whole grid part has a slot of every
//! kind for each vertex and edge; a tile or a ride asks for a few hundred.

use std::sync::OnceLock;

/// Slots per chunk.
const CHUNK: usize = 64;

/// `len` values made at their first use. Their room is made in chunks of
/// [`CHUNK`] when one of them is asked for.
#[derive(Debug, Clone)]
pub(super) struct Slots<T> {
    len: usize,
    chunks: Vec<OnceLock<Box<[OnceLock<T>]>>>,
}

impl<T> Slots<T> {
    pub fn new(len: usize) -> Self {
        Self {
            len,
            chunks: (0..len.div_ceil(CHUNK)).map(|_| OnceLock::new()).collect(),
        }
    }

    /// The slot of `i` (`None`: out of range).
    pub fn get(&self, i: usize) -> Option<&OnceLock<T>> {
        if i >= self.len {
            return None;
        }
        let chunk =
            self.chunks[i / CHUNK].get_or_init(|| (0..CHUNK).map(|_| OnceLock::new()).collect());
        Some(&chunk[i % CHUNK])
    }

    /// Forgets every value and the room of its slot.
    pub fn clear(&mut self) {
        for c in &mut self.chunks {
            c.take();
        }
    }

    /// How many values are made (tests).
    pub fn made(&self) -> usize {
        self.chunks
            .iter()
            .filter_map(OnceLock::get)
            .flat_map(|c| c.iter())
            .filter(|s| s.get().is_some())
            .count()
    }
}

impl<T> std::ops::Index<usize> for Slots<T> {
    type Output = OnceLock<T>;
    fn index(&self, i: usize) -> &OnceLock<T> {
        self.get(i).expect("slot in range")
    }
}

/// The edges at each vertex, one list after the other.
#[derive(Debug, Clone, Default)]
pub(crate) struct EdgesAt {
    /// Where each vertex's list starts in `edges`, and the end.
    starts: Vec<u32>,
    edges: Vec<usize>,
}

impl EdgesAt {
    /// The edges `keep` takes of `g` at each vertex, growing.
    pub fn new(g: &crate::graph::RoadGraph, keep: impl Fn(usize) -> bool) -> Self {
        let ends = |e: &crate::graph::Edge| {
            let (f, t) = (e.from.0 as usize, e.to.0 as usize);
            [Some(f), (t != f).then_some(t)]
        };
        let mut starts = vec![0u32; g.vertices.len() + 1];
        for (_, e) in g.edges.iter().enumerate().filter(|(i, _)| keep(*i)) {
            for v in ends(e).into_iter().flatten() {
                starts[v + 1] += 1;
            }
        }
        for v in 1..starts.len() {
            starts[v] += starts[v - 1];
        }
        let mut next = starts.clone();
        let mut edges = vec![0usize; starts.last().copied().unwrap_or(0) as usize];
        for (i, e) in g.edges.iter().enumerate().filter(|(i, _)| keep(*i)) {
            for v in ends(e).into_iter().flatten() {
                edges[next[v] as usize] = i;
                next[v] += 1;
            }
        }
        Self { starts, edges }
    }
}

impl std::ops::Index<usize> for EdgesAt {
    type Output = [usize];
    fn index(&self, v: usize) -> &[usize] {
        &self.edges[self.starts[v] as usize..self.starts[v + 1] as usize]
    }
}

impl crate::graph::EdgesOf for EdgesAt {
    fn at(&self, vertex: usize) -> &[usize] {
        &self[vertex]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_make_their_room_when_asked() {
        let mut s: Slots<u32> = Slots::new(1000);
        assert!(s.get(1000).is_none());
        assert_eq!(*s[130].get_or_init(|| 7), 7);
        assert_eq!(*s[130].get_or_init(|| 8), 7, "made once");
        assert_eq!(
            (
                s.made(),
                s.chunks.iter().filter(|c| c.get().is_some()).count()
            ),
            (1, 1)
        );
        s.clear();
        assert_eq!(s.made(), 0);
        assert!(s.chunks.iter().all(|c| c.get().is_none()), "no room kept");
        assert_eq!(*s[130].get_or_init(|| 8), 8, "made again");
    }

    #[test]
    fn edges_at_is_the_graphs_adjacency() {
        let g = crate::junction::fixtures::ring_roundabout(20.0, 6.0, &[0.0, 100.0, 230.0]);
        let all = EdgesAt::new(&g, |_| true);
        let adj = g.adjacency();
        for (v, a) in adj.iter().enumerate() {
            assert_eq!(&all[v], &a[..]);
        }
        let odd = EdgesAt::new(&g, |e| e % 2 == 1);
        for (v, a) in adj.iter().enumerate() {
            let want: Vec<usize> = a.iter().copied().filter(|e| e % 2 == 1).collect();
            assert_eq!(&odd[v], &want[..]);
        }
    }
}
