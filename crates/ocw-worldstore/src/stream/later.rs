//! Writing to the device's store later (spec 14I *The start on a
//! standalone headset*): in the browser every step of a file write – the
//! handle, the writable, the bytes, the close – answers through the page's
//! event loop, and while a world loads that loop turns about once a frame.
//! A tile written before it was handed on cost about nine turns with the
//! cache's index: the Quest 3 waited 14.7 s for 49 tiles whose bytes were
//! on the device long before.
//!
//! [`LaterStore`] takes the bytes at once and writes them when its owner
//! says so ([`LaterStore::flush_one`]: between tiles, once the ride has
//! what it asked for). A file waiting is read back from memory. At most
//! `limit` bytes wait; a write beyond it writes the oldest first.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::cache::ChunkStore;

type Waiting = (String, Arc<Vec<u8>>);

#[derive(Default)]
struct Queue {
    files: VecDeque<Waiting>,
    /// Being written now (still read from here).
    writing: Vec<Waiting>,
    /// The first write that failed, until it was told
    /// ([`LaterStore::take_error`]).
    error: Option<String>,
    failed: bool,
}

/// A [`ChunkStore`] that keeps writes in memory until they are flushed.
pub struct LaterStore<S> {
    store: S,
    limit: u64,
    queue: Mutex<Queue>,
}

impl<S: ChunkStore> LaterStore<S> {
    /// `limit`: the most bytes that wait.
    pub fn new(store: S, limit: u64) -> Self {
        Self {
            store,
            limit,
            queue: Mutex::default(),
        }
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().expect("not poisoned")
    }

    /// Bytes waiting to be written.
    pub fn waiting(&self) -> u64 {
        self.queue().files.iter().map(|f| f.1.len() as u64).sum()
    }

    /// Why the first write failed (no quota …), once: [`ChunkStore::write`]
    /// has long said yes then, so the owner logs it. Such files are simply
    /// not on the device; the cache finds that out when it reads them.
    pub fn take_error(&self) -> Option<String> {
        self.queue().error.take()
    }

    /// Writes the oldest waiting file; `false` when none waits.
    pub async fn flush_one(&self) -> bool {
        let Some(next) = ({
            let mut q = self.queue();
            let next = q.files.pop_front();
            q.writing.extend(next.clone());
            next
        }) else {
            return false;
        };
        let result = self.store.write(&next.0, &next.1).await;
        let mut q = self.queue();
        q.writing.retain(|w| !Arc::ptr_eq(&w.1, &next.1));
        if let Err(e) = result
            && !std::mem::replace(&mut q.failed, true)
        {
            q.error = Some(e);
        }
        true
    }
}

impl<S: ChunkStore> ChunkStore for LaterStore<S> {
    async fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let waiting = {
            let q = self.queue();
            q.files
                .iter()
                .rev()
                .chain(q.writing.iter().rev())
                .find(|f| f.0 == name)
                .map(|f| f.1.clone())
        };
        match waiting {
            Some(b) => Ok(Some(b.to_vec())),
            None => self.store.read(name).await,
        }
    }

    async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        {
            let mut q = self.queue();
            // The same file again (the cache's index after each tile):
            // only its last bytes are written, after what it names.
            q.files.retain(|f| f.0 != name);
            q.files.push_back((name.into(), Arc::new(bytes.to_vec())));
        }
        while self.waiting() > self.limit && self.flush_one().await {}
        Ok(())
    }

    async fn remove(&self, name: &str) -> Result<(), String> {
        self.queue().files.retain(|f| f.0 != name);
        self.store.remove(name).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::cache::{ChunkCache, MemoryStore, ready};
    use ocw_world::manifest::{Chunk, sha256};
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// Counts the writes that reach the device.
    #[derive(Default)]
    struct Device {
        files: MemoryStore,
        writes: AtomicU32,
    }

    impl ChunkStore for &Device {
        async fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
            self.files.read(name).await
        }
        async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
            self.writes.fetch_add(1, Relaxed);
            self.files.write(name, bytes).await
        }
        async fn remove(&self, name: &str) -> Result<(), String> {
            self.files.remove(name).await
        }
    }

    /// The first 49 tiles: nothing is written while they arrive (before:
    /// 98 writes, two a tile), all are read back meanwhile, and the flush
    /// writes each once and the index once, last.
    #[test]
    fn the_first_tiles_wait_for_no_write() {
        let device = Device::default();
        let later = Arc::new(LaterStore::new(&device, 1 << 20));
        let cache = ready(ChunkCache::open(later.clone(), 1 << 30));
        let tiles: Vec<(Chunk, Vec<u8>)> = (0..49u8)
            .map(|i| {
                let bytes = vec![i; 1000];
                let chunk = Chunk {
                    name: format!("tile {i},0"),
                    offset: 0,
                    size: 1000,
                    sha256: sha256(&bytes),
                };
                (chunk, bytes)
            })
            .collect();
        for (c, b) in &tiles {
            ready(cache.put(c, b)).unwrap();
        }
        assert_eq!(device.writes.load(Relaxed), 0, "no tile waits for a write");
        assert_eq!(ready(cache.get(&tiles[7].0)).as_ref(), Some(&tiles[7].1));
        while ready(later.flush_one()) {}
        assert_eq!(device.writes.load(Relaxed), 50, "49 tiles and one index");
        assert_eq!((later.waiting(), later.take_error()), (0, None));
        // The next visit finds them.
        let again = ready(ChunkCache::open(&device, 1 << 30));
        assert_eq!(ready(again.get(&tiles[48].0)).as_ref(), Some(&tiles[48].1));
    }

    /// A device without room: the ride goes on, and the first failure is
    /// told once.
    #[test]
    fn a_failed_write_is_told_once() {
        struct Full;
        impl ChunkStore for Full {
            async fn read(&self, _: &str) -> Result<Option<Vec<u8>>, String> {
                Ok(None)
            }
            async fn write(&self, _: &str, _: &[u8]) -> Result<(), String> {
                Err("no room".into())
            }
            async fn remove(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
        }
        let later = LaterStore::new(Full, 1000);
        for i in 0..3 {
            ready(later.write(&format!("f{i}"), &[i; 100])).unwrap();
        }
        assert_eq!(later.take_error(), None);
        while ready(later.flush_one()) {}
        assert_eq!(later.take_error().as_deref(), Some("no room"));
        assert_eq!(later.take_error(), None);
        assert_eq!(ready(later.read("f0")), Ok(None));
    }

    /// Beyond the limit the oldest are written at once (a phone's memory);
    /// a removed file that waited never reaches the device.
    #[test]
    fn at_most_the_limit_waits() {
        let device = Device::default();
        let later = LaterStore::new(&device, 2500);
        for i in 0..5 {
            ready(later.write(&format!("f{i}"), &[i; 1000])).unwrap();
        }
        assert!(later.waiting() <= 2500);
        assert_eq!(device.writes.load(Relaxed), 3);
        ready(later.remove("f4")).unwrap();
        while ready(later.flush_one()) {}
        assert_eq!(ready(later.read("f4")), Ok(None));
        assert_eq!(ready(later.read("f0")), Ok(Some(vec![0; 1000])));
    }
}
