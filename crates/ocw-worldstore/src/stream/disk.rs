//! The desktop's chunk cache on disk (spec 4.7.4 S-2, *The cache*): the
//! streamed chunks of the packages ridden over HTTP, each a file in
//! `<world cache>/stream/<aa>/<sha256>` named by its content
//! ([`super::cache::content_name`], spec 4.7.4 S-3c), with the cache's
//! index beside them.
//! Every file is written to a temporary name and renamed (never half a
//! chunk on disk after a crash or a quit mid-write), and every read is
//! checked against the manifest's SHA-256 by [`super::ChunkCache`] (a
//! damaged file is removed and the chunk fetched again).
//!
//! The limit is `world.cache_gb` (4.7.4 Q5, 5 GB by default): beyond it
//! the least recently used streamed chunks go first. The downloaded
//! regions are **pinned** ([`RegionChunks`]): read from their own store,
//! never evicted by this limit, shown beside it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ocw_world::manifest::Chunk;

use super::cache::{ChunkStore, PinnedChunks};

/// The streamed chunks' folder under the world cache.
pub const STREAM_DIR: &str = "stream";

/// Where the index documents of streamed worlds (manifests, a grid's or
/// far view's signed root and block manifests, spec 4.7.4 S-2 / S-3c) are
/// kept for offline rides: `<world cache>/stream/meta`.
pub fn meta_dir(cache_root: &std::path::Path) -> std::path::PathBuf {
    cache_root.join(STREAM_DIR).join("meta")
}

/// `world.cache_gb` in bytes (GB = 10^9 bytes, as disks are sold).
pub fn budget_of_gb(gb: i64) -> u64 {
    (gb.max(0) as u64).saturating_mul(1_000_000_000)
}

/// Chunk files in one folder.
#[derive(Debug, Clone)]
pub struct DiskStore {
    dir: PathBuf,
}

impl DiskStore {
    /// The store in `dir` (made when the first file is written).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `<world cache>/stream`.
    pub fn in_cache(cache_root: &Path) -> Self {
        Self::new(cache_root.join(STREAM_DIR))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        // The cache's names are single segments of safe characters.
        if name.is_empty()
            || name.contains(['/', '\\'])
            || name == "."
            || name == ".."
            || name.contains(':')
        {
            return Err(format!("{name}: not a cache file name"));
        }
        // Content names (spec 4.7.4 S-3c) in folders by their first two hex
        // digits, as the regions' store keeps them.
        if super::cache::is_content_name(name) {
            return Ok(self.dir.join(&name[..2]).join(name));
        }
        Ok(self.dir.join(name))
    }

    /// Whether the file `name` is here with `size` bytes (it is not read).
    pub fn has(&self, name: &str, size: u64) -> bool {
        self.path(name)
            .and_then(|p| p.metadata().map_err(|e| e.to_string()))
            .is_ok_and(|m| m.is_file() && m.len() == size)
    }

    /// Bytes of the chunk files here (not the index, not the kept copies
    /// of manifests).
    pub fn bytes_on_disk(&self) -> u64 {
        fn files(dir: &Path) -> u64 {
            std::fs::read_dir(dir)
                .map(|d| {
                    d.filter_map(Result::ok)
                        .filter(|e| e.file_name() != super::cache::INDEX_FILE)
                        .filter_map(|e| e.metadata().ok())
                        .filter(|m| m.is_file())
                        .map(|m| m.len())
                        .sum()
                })
                .unwrap_or(0)
        }
        let mut n = files(&self.dir);
        if let Ok(d) = std::fs::read_dir(&self.dir) {
            for e in d.filter_map(Result::ok) {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
                    n += files(&e.path());
                }
            }
        }
        n
    }
}

/// Writes `bytes` to `path` through a temporary file and a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

impl ChunkStore for DiskStore {
    async fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let p = self.path(name)?;
        match std::fs::read(&p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }
    async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        write_atomic(&self.path(name)?, bytes)
    }
    async fn remove(&self, name: &str) -> Result<(), String> {
        let p = self.path(name)?;
        match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }
}

/// The downloaded regions' chunks (spec 4.7.4 R-2: `<world
/// cache>/regions/chunks/<first two hex digits>/<SHA-256>`), pinned: the
/// stream reads them before its own cache and the network, and never
/// evicts them.
pub struct RegionChunks {
    dir: PathBuf,
    bytes: Mutex<Option<(Instant, u64)>>,
}

/// How long [`RegionChunks::bytes`] keeps its sum.
const BYTES_TTL: Duration = Duration::from_secs(30);

impl RegionChunks {
    /// The chunks under `<regions dir>/chunks`.
    pub fn new(regions_dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: regions_dir.into().join("chunks"),
            bytes: Mutex::new(None),
        }
    }

    /// `<world cache>/regions`.
    pub fn in_cache(cache_root: &Path) -> Self {
        Self::new(cache_root.join("regions"))
    }

    fn path(&self, chunk: &Chunk) -> PathBuf {
        let k = chunk.sha256.to_string();
        self.dir.join(&k[..2]).join(&k)
    }

    /// Stores a verified chunk (the HTTP region download of 4.7.4 S-2;
    /// tests).
    pub fn put(&self, chunk: &Chunk, bytes: &[u8]) -> Result<(), String> {
        *self.bytes.lock().expect("not poisoned") = None;
        write_atomic(&self.path(chunk), bytes)
    }

    fn sum(&self) -> u64 {
        let Ok(top) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        top.filter_map(Result::ok)
            .filter_map(|d| std::fs::read_dir(d.path()).ok())
            .flat_map(|d| d.filter_map(Result::ok))
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .sum()
    }
}

impl PinnedChunks for RegionChunks {
    fn read(&self, chunk: &Chunk) -> Option<Vec<u8>> {
        std::fs::read(self.path(chunk)).ok()
    }
    fn has(&self, chunk: &Chunk) -> bool {
        self.path(chunk).is_file()
    }
    fn bytes(&self) -> u64 {
        let mut b = self.bytes.lock().expect("not poisoned");
        match *b {
            Some((at, n)) if at.elapsed() < BYTES_TTL => n,
            _ => {
                let n = self.sum();
                *b = Some((Instant::now(), n));
                n
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::cache::{ChunkCache, ready};
    use ocw_world::manifest::sha256;

    /// Every file under `dir` (one level of folders).
    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            } else {
                out.push(p);
            }
        }
        out
    }

    fn chunk(name: &str, bytes: &[u8]) -> Chunk {
        Chunk {
            name: name.into(),
            offset: 0,
            size: bytes.len() as u64,
            sha256: sha256(bytes),
        }
    }

    #[test]
    fn chunks_survive_a_restart_and_damaged_files_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let a = chunk("tile 0,0", b"first tile");
        let b = chunk("tile 1,0", b"second tile");
        {
            let cache = ready(ChunkCache::open(DiskStore::in_cache(dir.path()), 1 << 20));
            ready(cache.put(&a, b"first tile")).unwrap();
            ready(cache.put(&b, b"second tile")).unwrap();
        }
        // No temporary file is left behind; the index is on disk; the
        // chunks are named by their SHA-256 in folders by its first two
        // hex digits (spec 4.7.4 S-3c).
        let mut names: Vec<String> = Vec::new();
        for e in walk(&dir.path().join(STREAM_DIR)) {
            names.push(e.to_string_lossy().into_owned());
        }
        assert!(names.iter().all(|n| !n.ends_with(".part")), "{names:?}");
        assert_eq!(names.len(), 3, "{names:?}");
        let hex = super::super::cache::content_name(&b);
        let path = dir.path().join(STREAM_DIR).join(&hex[..2]).join(&hex);
        assert!(path.is_file());
        assert_eq!(
            DiskStore::in_cache(dir.path()).bytes_on_disk(),
            (b"first tile".len() + b"second tile".len()) as u64
        );
        // A restart reads the index; a damaged file is removed, not used.
        std::fs::write(&path, b"second tilX").unwrap();
        let cache = ready(ChunkCache::open(DiskStore::in_cache(dir.path()), 1 << 20));
        assert!(cache.contains(&a));
        assert_eq!(ready(cache.get(&a)).unwrap(), b"first tile");
        assert!(ready(cache.get(&b)).is_none());
        assert_eq!(cache.stats().damaged, 1);
        assert!(!path.exists());
    }

    #[test]
    fn the_limit_evicts_the_oldest_but_never_a_pinned_region() {
        let dir = tempfile::tempdir().unwrap();
        let regions = std::sync::Arc::new(RegionChunks::in_cache(dir.path()));
        let kept = chunk("tile 9,9", &[9u8; 400]);
        regions.put(&kept, &[9u8; 400]).unwrap();
        // A limit of 1,000 bytes: four 300-byte tiles do not fit.
        let cache = ready(ChunkCache::open(DiskStore::in_cache(dir.path()), 1000))
            .with_pinned(Some(regions.clone()));
        let tiles: Vec<(Chunk, Vec<u8>)> = (0..4)
            .map(|i| {
                let b = vec![i as u8; 300];
                (chunk(&format!("tile {i},0"), &b), b)
            })
            .collect();
        for (c, b) in &tiles {
            ready(cache.put(c, b)).unwrap();
        }
        assert!(cache.used() <= 1000);
        // The oldest went first.
        assert!(!cache.contains(&tiles[0].0));
        assert!(cache.contains(&tiles[3].0));
        // The pinned region's chunk is served and never counted or evicted.
        assert!(cache.contains(&kept));
        assert_eq!(ready(cache.get(&kept)).unwrap(), vec![9u8; 400]);
        assert_eq!(cache.stats().pinned_hits, 1);
        assert_eq!(cache.pinned_bytes(), 400);
        // Putting it again stores nothing (the region holds it).
        ready(cache.put(&kept, &[9u8; 400])).unwrap();
        assert!(cache.used() <= 1000);
        assert!(regions.has(&kept));
    }

    #[test]
    fn names_stay_inside_the_folder() {
        let s = DiskStore::new("/nowhere");
        for bad in ["", "..", "a/b", "a\\b", "C:x"] {
            assert!(s.path(bad).is_err(), "{bad}");
        }
        assert_eq!(budget_of_gb(5), 5_000_000_000);
        assert_eq!(budget_of_gb(-1), 0);
    }
}
