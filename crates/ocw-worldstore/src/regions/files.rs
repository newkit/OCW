//! Region downloads on the desktop (spec 4.7.4, R-2): the chunks in a
//! directory, packages from local files, the engine on its own thread.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ocw_world::manifest::Chunk;

use super::{
    Command, Engine, RECORD_FILE, RegionDownloader, RegionSource, RegionStore, SourcePackage,
    Status,
};

/// Where the regions go: `<world cache>/regions` (beside 4.7.2's package
/// cache; `$OCW_WORLD_CACHE` moves both).
pub fn default_dir() -> PathBuf {
    crate::WorldCache::default_root().join("regions")
}

/// Chunks as files named by their SHA-256 in folders by its first two hex
/// digits (`ab/abcdef…`), the record beside them; every write goes to a
/// temporary name first and is renamed (never half a chunk).
#[derive(Debug, Clone)]
pub struct DirStore {
    root: PathBuf,
}

impl DirStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A stored chunk's bytes (the far view reads its kept tiles, spec
    /// 4.7.4 S-3b).
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(key)).ok()
    }

    fn path(&self, key: &str) -> PathBuf {
        let k: String = key
            .chars()
            .filter(char::is_ascii_hexdigit)
            .collect::<String>()
            .to_ascii_lowercase();
        let pre = k.get(..2).unwrap_or("00").to_owned();
        self.root.join("chunks").join(pre).join(k)
    }

    fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl RegionStore for DirStore {
    fn has(&self, key: &str) -> bool {
        self.path(key).is_file()
    }
    fn put(&mut self, key: &str, bytes: &[u8]) -> Result<(), String> {
        Self::write_atomic(&self.path(key), bytes)
    }
    fn remove(&mut self, key: &str) {
        let _ = std::fs::remove_file(self.path(key));
    }
    fn load_record(&self) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(RECORD_FILE)).ok()
    }
    fn save_record(&mut self, bytes: &[u8]) -> Result<(), String> {
        Self::write_atomic(&self.root.join(RECORD_FILE), bytes)
    }
    fn free_bytes(&self) -> Option<u64> {
        // The nearest existing folder (the store's may not exist yet).
        let mut p = self.root.as_path();
        loop {
            if p.exists() {
                return fs2::available_space(p).ok();
            }
            p = p.parent()?;
        }
    }
}

/// Finds a world's package file by the area index's world id.
pub type Resolver = Box<dyn FnMut(&str) -> Option<PathBuf> + Send>;

/// Packages from local files (the worlds this computer has: the cache,
/// `--world` and the files beside it, the data folders). The chunks and
/// their SHA-256 come from the file itself ([`crate::stream::file::scan_package`],
/// once per file); the file was verified when it was installed or
/// loaded. An HTTP source (4.7.1 W1) takes them from the signed manifest.
pub struct PackageFiles {
    resolve: Resolver,
    scanned: BTreeMap<String, (PathBuf, SourcePackage)>,
}

impl PackageFiles {
    pub fn new(resolve: Resolver) -> Self {
        Self {
            resolve,
            scanned: BTreeMap::new(),
        }
    }

    /// Package files by world id (tests; a fixed set).
    pub fn fixed(files: BTreeMap<String, PathBuf>) -> Self {
        Self::new(Box::new(move |w| files.get(w).cloned()))
    }

    /// The package's id and version: its manifest's when one lies beside
    /// it, else `local/<file name>` and 0.
    fn identity(path: &Path) -> (String, u64) {
        if let Some(m) = crate::load::manifest_path_for(path)
            && let Ok(text) = std::fs::read_to_string(&m)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
        {
            let signed = v.get("signed").unwrap_or(&v);
            if let (Some(id), Some(ver)) = (
                signed.get("id").and_then(|x| x.as_str()),
                signed.get("version").and_then(serde_json::Value::as_u64),
            ) {
                return (id.to_owned(), ver);
            }
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("world.ocwpkg");
        (format!("local/{name}"), 0)
    }
}

impl RegionSource for PackageFiles {
    fn package(&mut self, world: &str) -> Result<SourcePackage, String> {
        let path =
            (self.resolve)(world).ok_or_else(|| "no package file for it here".to_string())?;
        let meta = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some((p, pkg)) = self.scanned.get(world)
            && *p == path
            && pkg.file.size == meta.len()
        {
            return Ok(pkg.clone());
        }
        let file = crate::stream::file::scan_package(&path)?;
        let (id, version) = Self::identity(&path);
        let pkg = SourcePackage { id, version, file };
        self.scanned.insert(world.into(), (path, pkg.clone()));
        Ok(pkg)
    }

    fn chunk(&mut self, world: &str, version: u64, chunk: &Chunk) -> Result<Vec<u8>, String> {
        let (path, pkg) = self
            .scanned
            .get(world)
            .ok_or_else(|| "not planned".to_string())?;
        if pkg.version != version {
            return Err(format!("version {version} is gone (now {})", pkg.version));
        }
        let c = pkg
            .file
            .chunks
            .iter()
            .find(|c| c.name == chunk.name)
            .ok_or_else(|| format!("no chunk {}", chunk.name))?;
        let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        f.seek(SeekFrom::Start(c.offset))
            .map_err(|e| e.to_string())?;
        let mut out = vec![0; c.size as usize];
        f.read_exact(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// The `lod.json` beside the package file (spec 4.7.4 S-3b).
    fn far_view(&mut self, world: &str) -> Option<ocw_world::lod::index::LodIndex> {
        let path = (self.resolve)(world)?;
        let ix = path.parent()?.join(ocw_world::lod::index::LOD_INDEX_FILE);
        let text = std::fs::read_to_string(ix).ok()?;
        ocw_world::lod::index::LodIndex::from_json(&text).ok()
    }

    fn far_file(&mut self, world: &str, rel: &str) -> Result<Vec<u8>, String> {
        let path =
            (self.resolve)(world).ok_or_else(|| "no package file for it here".to_string())?;
        if rel.split(['/', '\\']).any(|p| p == ".." || p.is_empty()) {
            return Err(format!("{rel}: not a path in the pyramid"));
        }
        let f = path.parent().unwrap_or(Path::new(".")).join(rel);
        std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))
    }
}

/// Bytes fetched between two looks at the commands (a pause is quick).
const STEP_BYTES: u64 = 4 << 20;

/// The engine on its own thread (the desktop's [`RegionDownloader`]): the
/// menu's commands go in, the status comes out; the thread waits while
/// nothing downloads.
pub struct Worker {
    tx: Mutex<Sender<Command>>,
    status: Arc<Mutex<Status>>,
}

impl Worker {
    pub fn spawn<Src, St>(source: Src, store: St) -> Self
    where
        Src: RegionSource + Send + 'static,
        St: RegionStore + Send + 'static,
    {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let shared = status.clone();
        std::thread::Builder::new()
            .name("ocw-regions".into())
            .spawn(move || run(Engine::open(source, store), &rx, &shared))
            .expect("a thread");
        Self {
            tx: Mutex::new(tx),
            status,
        }
    }
}

fn run<Src: RegionSource, St: RegionStore>(
    mut engine: Engine<Src, St>,
    rx: &Receiver<Command>,
    shared: &Mutex<Status>,
) {
    // Bytes and time of the last few seconds: the speed shown.
    let mut window: Vec<(Instant, u64)> = Vec::new();
    let publish = |engine: &Engine<Src, St>, window: &[(Instant, u64)]| {
        let mut s = engine.status();
        if let (Some(first), Some(last)) = (window.first(), window.last()) {
            let secs = last.0.duration_since(first.0).as_secs_f64();
            let bytes: u64 = window.iter().skip(1).map(|w| w.1).sum();
            if secs > 0.5 {
                s.speed = Some(bytes as f64 / secs);
            }
        }
        if let Ok(mut st) = shared.lock() {
            *st = s;
        }
    };
    publish(&engine, &window);
    loop {
        let busy = engine.record().regions.iter().any(|r| r.state.active());
        let cmd = if busy {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        } else {
            window.clear();
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(c) => Some(c),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        };
        if let Some(c) = cmd {
            engine.handle(c);
            publish(&engine, &window);
            continue;
        }
        if let Some(bytes) = engine.step(STEP_BYTES) {
            let now = Instant::now();
            window.push((now, bytes));
            window.retain(|w| now.duration_since(w.0) < Duration::from_secs(5));
            publish(&engine, &window);
        }
    }
}

impl RegionDownloader for Worker {
    fn send(&self, command: Command) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(command);
        }
    }

    fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regions::{RegionRequest, State};

    fn request(id: &str, tiles: Vec<(i32, i32)>) -> RegionRequest {
        RegionRequest {
            id: id.into(),
            name: format!("Kreis {id}"),
            worlds: [("test/mini".to_string(), tiles)].into(),
            estimate: 1000,
            far_points: Vec::new(),
            far_km: None,
        }
    }

    /// A region installed from a local package file on its own thread: the
    /// chunks land in the directory named by their hashes, the record
    /// survives a restart, delete removes them.
    #[test]
    fn a_region_installs_from_a_local_package_file() {
        let tmp = tempfile::tempdir().unwrap();
        let (pkg, bytes) = crate::stream::file::tests::write(tmp.path(), true);
        let files: BTreeMap<String, PathBuf> = [("test/mini".to_string(), pkg)].into();
        let store_dir = tmp.path().join("regions");
        let w = Worker::spawn(
            PackageFiles::fixed(files.clone()),
            DirStore::new(&store_dir),
        );
        let all = ocw_world::WorldPackage::from_bytes(&bytes).unwrap();
        let tiles: Vec<(i32, i32)> = all.tiles.keys().map(|k| (k.x, k.z)).take(1).collect();
        w.send(Command::Download(request("a", tiles)));
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let s = w.status();
            if s.region("a").and_then(|r| r.state.clone()) == Some(State::Done) {
                let r = s.region("a").unwrap();
                assert_eq!(r.done, r.total);
                assert!(r.total > 0 && r.total < bytes.len() as u64, "{r:?}");
                assert_eq!(s.stored, r.total);
                break;
            }
            assert!(Instant::now() < deadline, "{s:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(w);
        // The id comes from the manifest beside the file.
        let rec: crate::regions::Record =
            serde_json::from_slice(&std::fs::read(store_dir.join(RECORD_FILE)).unwrap()).unwrap();
        assert_eq!(rec.regions[0].plan[0].id, "test/mini");
        assert_eq!(rec.regions[0].plan[0].version, 3);
        // Every chunk is a file named by its hash, with those bytes.
        let store = DirStore::new(&store_dir);
        for c in &rec.regions[0].plan[0].chunks {
            let b = std::fs::read(store.path(&c.key)).unwrap();
            assert_eq!(ocw_world::manifest::sha256(&b).to_string(), c.key);
        }
        // After a restart it is still here; delete removes its files.
        let mut e = Engine::open(PackageFiles::fixed(files), DirStore::new(&store_dir));
        assert_eq!(e.status().region("a").unwrap().state, Some(State::Done));
        e.handle(Command::Delete("a".into()));
        assert!(e.status().regions.is_empty());
        for c in &rec.regions[0].plan[0].chunks {
            assert!(!store.has(&c.key));
        }
        assert!(store.free_bytes().is_some_and(|f| f > 0));
    }

    /// A world the computer has no package for stops the region with the
    /// reason (and *Resume* tries again).
    #[test]
    fn a_missing_package_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let mut e = Engine::open(
            PackageFiles::fixed(BTreeMap::new()),
            DirStore::new(tmp.path().join("r")),
        );
        e.handle(Command::Download(request("a", vec![(0, 0)])));
        e.step(1 << 20);
        let s = e.status();
        assert!(
            matches!(&s.region("a").unwrap().state, Some(State::Failed(m)) if m.contains("no package file")),
            "{s:?}"
        );
        assert!(s.message.unwrap().contains("Kreis a"));
    }
}
