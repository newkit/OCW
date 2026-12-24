//! Many short lists of numbers in two arrays (spec 10G *Where a phone's
//! memory goes*): a surface's triangles by grid cell or by sector. As a
//! `Vec` per list each took 12 bytes and a block of its own (at least 24
//! more), most of them for one or two numbers.

/// Lists of `u32`, by their number.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lists {
    /// Where each list starts in `items`, and the end of the last.
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl Lists {
    /// `n` lists filled by `each`, which calls its argument with (list,
    /// number) for every number, in the order they stand in their list. It
    /// is run twice and must do the same both times.
    pub fn new(n: usize, each: impl Fn(&mut dyn FnMut(usize, u32))) -> Self {
        let mut starts = vec![0u32; n + 1];
        each(&mut |k, _| starts[k + 1] += 1);
        for k in 0..n {
            starts[k + 1] += starts[k];
        }
        let mut next = starts.clone();
        let mut items = vec![0u32; starts[n] as usize];
        each(&mut |k, v| {
            items[next[k] as usize] = v;
            next[k] += 1;
        });
        Self { starts, items }
    }

    /// How many lists.
    pub fn count(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }

    /// List `k` (empty: out of range).
    pub fn get(&self, k: usize) -> &[u32] {
        match (self.starts.get(k), self.starts.get(k + 1)) {
            (Some(&a), Some(&b)) => &self.items[a as usize..b as usize],
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_hold_what_a_vec_of_vecs_does() {
        let put = [(2usize, 7u32), (0, 1), (2, 3), (4, 9), (2, 7)];
        let mut want = vec![Vec::new(); 6];
        for (k, v) in put {
            want[k].push(v);
        }
        let l = Lists::new(6, |f| put.iter().for_each(|&(k, v)| f(k, v)));
        assert_eq!(l.count(), 6);
        for (k, w) in want.iter().enumerate() {
            assert_eq!(l.get(k), &w[..], "list {k}");
        }
        assert!(l.get(6).is_empty() && Lists::default().get(0).is_empty());
        assert_eq!(Lists::default().count(), 0);
    }
}
