//! The junction rules and places as a package holds them (spec 10G *Where
//! a phone's memory goes*): a list that is either decoded (what the world
//! builder makes and changes) or stays the section's bytes, each record
//! decoded when it is asked for.
//!
//! A ride needs the few hundred junctions around the rider; a part of six
//! dense graph blocks holds 40 000 rules and 25 000 places. Decoded they
//! took 84 MB, and the copy with the part's numbers 61 to 110 MB more
//! (Black Forest north); as bytes they take 46 MB, shared by every part
//! that holds the block, and a part's own list 16 bytes a record.

use std::borrow::Cow;
use std::sync::Arc;

use super::place::StoredPlace;
use super::section::StoredRule;

/// No such vertex or edge here.
pub(crate) const NO_NAME: u32 = u32::MAX;

/// What the vertices and edges a block's records name are called in the
/// part that holds it (by their number in the block's tables; [`NO_NAME`]:
/// not in the part).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Names {
    pub vertices: Vec<u32>,
    pub edges: Vec<u32>,
}

impl Names {
    pub fn vertex(&self, w: u32) -> Option<u32> {
        let v = self.vertices.get(w as usize).copied()?;
        (v != NO_NAME).then_some(v)
    }

    pub fn edge(&self, w: u32) -> Option<u32> {
        let e = self.edges.get(w as usize).copied()?;
        (e != NO_NAME).then_some(e)
    }
}

/// A section's bytes and what its records' numbers mean here (`None`: as
/// written).
#[derive(Debug, Clone)]
pub struct Part {
    pub(super) bytes: Arc<Vec<u8>>,
    pub(super) names: Option<Arc<Names>>,
}

/// The [`Item::part`] of a record held decoded among packed ones.
const CHANGED: u32 = u32::MAX;

/// A record in the bytes of a [`Part`].
#[derive(Debug, Clone, Copy)]
struct Item {
    /// The rule's vertex, renamed (a place: 0).
    key: u32,
    /// Its part; [`CHANGED`]: record `at` of the changed ones.
    part: u32,
    /// Where its bytes start and how many they are.
    at: u32,
    len: u32,
}

/// What a [`Records`] holds.
pub trait Record: Clone + PartialEq + std::fmt::Debug {
    /// The number it is found by ([`Records::find`]).
    fn key(&self) -> u32;
    /// The record in `bytes` (which decoded when the section was read)
    /// with the names of the part.
    fn decode(bytes: &[u8], names: Option<&Names>) -> Option<Self>;
    /// The key of the record in `bytes` in the part; `None` when it names
    /// a vertex or an edge the part does not have.
    fn named(bytes: &[u8], names: Option<&Names>) -> Option<u32>;
}

#[derive(Debug, Clone)]
enum Store<T> {
    Own(Vec<T>),
    Packed {
        parts: Vec<Part>,
        items: Vec<Item>,
        /// The few that are more than renamed ([`Records::renamed_or`]).
        changed: Vec<T>,
    },
}

/// A list of records, decoded or as bytes (see the module).
#[derive(Debug, Clone)]
pub struct Records<T>(Store<T>);

/// The rules, by growing vertex.
pub type Rules = Records<(u32, StoredRule)>;
/// The places.
pub type StoredPlaces = Records<StoredPlace>;

impl<T> Default for Records<T> {
    fn default() -> Self {
        Self(Store::Own(Vec::new()))
    }
}

impl<T> From<Vec<T>> for Records<T> {
    fn from(v: Vec<T>) -> Self {
        Self(Store::Own(v))
    }
}

impl<T: Record> PartialEq for Records<T> {
    fn eq(&self, o: &Self) -> bool {
        self.len() == o.len() && self.iter().zip(o.iter()).all(|(a, b)| *a == *b)
    }
}

impl<T: Record> Records<T> {
    /// The records at `spans` (start and length) of `bytes`, each of which
    /// was decoded once to check it.
    pub(super) fn packed(bytes: Arc<Vec<u8>>, spans: Vec<(u32, u32)>) -> Self {
        let items = spans
            .into_iter()
            .filter_map(|(at, len)| {
                let rec = &bytes[at as usize..(at + len) as usize];
                Some(Item {
                    key: T::named(rec, None)?,
                    part: 0,
                    at,
                    len,
                })
            })
            .collect();
        Self(Store::Packed {
            parts: vec![Part { bytes, names: None }],
            items,
            changed: Vec::new(),
        })
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Store::Own(v) => v.len(),
            Store::Packed { items, .. } => items.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the records are still the section's bytes.
    pub fn is_packed(&self) -> bool {
        matches!(self.0, Store::Packed { .. })
    }

    /// The decoded records, where they are held so.
    pub fn as_slice(&self) -> Option<&[T]> {
        match &self.0 {
            Store::Own(v) => Some(v),
            Store::Packed { .. } => None,
        }
    }

    /// Record `i` where it is held decoded.
    fn decoded(&self, i: usize) -> Option<&T> {
        match &self.0 {
            Store::Own(v) => v.get(i),
            Store::Packed { items, changed, .. } => {
                let it = items.get(i).filter(|it| it.part == CHANGED)?;
                changed.get(it.at as usize)
            }
        }
    }

    /// The bytes and names of record `i` where it is held as bytes.
    fn raw(&self, i: usize) -> Option<(&[u8], Option<&Names>)> {
        match &self.0 {
            Store::Own(_) => None,
            Store::Packed { parts, items, .. } => {
                let it = items.get(i)?;
                let p = parts.get(it.part as usize)?;
                let rec = p.bytes.get(it.at as usize..(it.at + it.len) as usize)?;
                Some((rec, p.names.as_deref()))
            }
        }
    }

    pub fn get(&self, i: usize) -> Option<Cow<'_, T>> {
        if let Some(r) = self.decoded(i) {
            return Some(Cow::Borrowed(r));
        }
        let (rec, names) = self.raw(i)?;
        T::decode(rec, names).map(Cow::Owned)
    }

    /// Record `i`; panics out of range.
    pub fn at(&self, i: usize) -> Cow<'_, T> {
        self.get(i).expect("a stored junction record")
    }

    pub fn iter(&self) -> impl Iterator<Item = Cow<'_, T>> {
        (0..self.len()).map(|i| self.at(i))
    }

    /// The record with key `k` (the list grows by key).
    pub fn find(&self, k: u32) -> Option<Cow<'_, T>> {
        let i = match &self.0 {
            Store::Own(v) => v.binary_search_by_key(&k, T::key),
            Store::Packed { items, .. } => items.binary_search_by_key(&k, |i| i.key),
        };
        self.get(i.ok()?)
    }

    /// The records decoded, to change them.
    pub fn make_mut(&mut self) -> &mut Vec<T> {
        if self.is_packed() {
            self.0 = Store::Own(self.iter().map(Cow::into_owned).collect());
        }
        match &mut self.0 {
            Store::Own(v) => v,
            Store::Packed { .. } => unreachable!("made decoded"),
        }
    }

    /// `o`'s records after these.
    pub fn append(&mut self, o: Self) {
        match (&mut self.0, o.0) {
            (
                Store::Packed {
                    parts,
                    items,
                    changed,
                },
                Store::Packed {
                    parts: p,
                    items: more,
                    changed: c,
                },
            ) => {
                let (n, m) = (parts.len() as u32, changed.len() as u32);
                parts.extend(p);
                changed.extend(c);
                items.extend(more.into_iter().map(|i| match i.part {
                    CHANGED => Item { at: i.at + m, ..i },
                    part => Item {
                        part: part + n,
                        ..i
                    },
                }));
            }
            (_, o) => {
                let mut o = Self(o);
                self.make_mut().append(o.make_mut());
            }
        }
    }

    /// Ordered by key; of two records with one key the first stays when
    /// `unique`.
    pub fn sort(&mut self, unique: bool) {
        match &mut self.0 {
            Store::Own(v) => {
                v.sort_by_key(T::key);
                if unique {
                    v.dedup_by_key(|r| r.key());
                }
            }
            Store::Packed { items, .. } => {
                items.sort_by_key(|i| i.key);
                if unique {
                    items.dedup_by_key(|i| i.key);
                }
            }
        }
    }

    /// The same records with their vertices and edges called `names`,
    /// sharing the bytes. A record that names one `names` does not have is
    /// `other`'s: decoded as written, what it is here (held decoded), or
    /// `None` to leave it out. Records decoded or renamed already all go
    /// through `other`.
    pub fn renamed_or(&self, names: &Arc<Names>, other: impl Fn(&T) -> Option<T>) -> Self {
        let (parts, items) = match &self.0 {
            Store::Packed {
                parts,
                items,
                changed,
            } if changed.is_empty() && parts.iter().all(|p| p.names.is_none()) => (parts, items),
            _ => return Self(Store::Own(self.iter().filter_map(|r| other(&r)).collect())),
        };
        let mut changed: Vec<T> = Vec::new();
        let items = items
            .iter()
            .filter_map(|i| {
                let p = &parts[i.part as usize];
                let rec = &p.bytes[i.at as usize..(i.at + i.len) as usize];
                if let Some(key) = T::named(rec, Some(names)) {
                    return Some(Item { key, ..*i });
                }
                let r = other(&T::decode(rec, None)?)?;
                changed.push(r);
                Some(Item {
                    key: changed[changed.len() - 1].key(),
                    part: CHANGED,
                    at: changed.len() as u32 - 1,
                    len: 0,
                })
            })
            .collect();
        let parts = parts
            .iter()
            .map(|p| Part {
                bytes: p.bytes.clone(),
                names: Some(names.clone()),
            })
            .collect();
        Self(Store::Packed {
            parts,
            items,
            changed,
        })
    }
}

impl Record for (u32, StoredRule) {
    fn key(&self) -> u32 {
        self.0
    }

    fn decode(bytes: &[u8], names: Option<&Names>) -> Option<Self> {
        let (v, mut rule) = super::section::read_rule(bytes).ok()??;
        let Some(n) = names else {
            return Some((v, rule));
        };
        match &mut rule {
            StoredRule::Mitre => {}
            StoredRule::Member(m) => *m = n.vertex(*m)?,
            StoredRule::Patch(p) => {
                for a in &mut p.arms {
                    a.edge = n.edge(a.edge)?;
                }
                for m in p.members.iter_mut().chain(&mut p.run_on) {
                    *m = n.vertex(*m)?;
                }
                for e in &mut p.inner {
                    *e = n.edge(*e)?;
                }
                p.run_on.sort_unstable();
            }
        }
        Some((n.vertex(v)?, rule))
    }

    fn named(bytes: &[u8], names: Option<&Names>) -> Option<u32> {
        super::section::rule_named(bytes, names)
    }
}

impl Record for StoredPlace {
    fn key(&self) -> u32 {
        0
    }

    fn decode(bytes: &[u8], names: Option<&Names>) -> Option<Self> {
        let mut p = super::place::read_place(bytes).ok()?;
        if let Some(n) = names {
            for m in &mut p.members {
                m.edge = n.edge(m.edge)?;
            }
            for e in p.mouths.iter_mut().flat_map(|m| &mut m.edges) {
                *e = n.edge(*e)?;
            }
            for s in &mut p.sides {
                s.edge = n.edge(s.edge)?;
            }
            for v in &mut p.surfaces {
                *v = n.vertex(*v)?;
            }
        }
        Some(p)
    }

    fn named(bytes: &[u8], names: Option<&Names>) -> Option<u32> {
        super::place::scan_place(bytes, names).map(|_| 0)
    }
}

impl StoredPlaces {
    /// Where place `i` lies and which roads and junction surfaces it takes
    /// in, without decoding its points.
    pub fn scan(&self, i: usize) -> Option<super::place::PlaceScan> {
        match self.decoded(i) {
            Some(p) => Some(super::place::PlaceScan::of(p)),
            None => {
                let (rec, names) = self.raw(i)?;
                super::place::scan_place(rec, names)
            }
        }
    }

    /// Place `i`'s centre (package metres).
    pub fn centre(&self, i: usize) -> Option<[f64; 2]> {
        match self.decoded(i) {
            Some(p) => Some(p.centre),
            None => super::place::centre_of(self.raw(i)?.0),
        }
    }
}

#[cfg(test)]
mod tests;
