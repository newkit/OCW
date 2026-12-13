//! Every file of `data/` (the announcer's clips, spec 6.2 *Start pen*) has
//! an entry in `data/manifest.toml` with its licence and source, and the
//! recorded size and SHA-256 match (spec 13).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn value<'a>(entry: &'a str, key: &str) -> Option<&'a str> {
    entry.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"'))
    })
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn every_data_file_is_in_the_manifest_with_its_checksum() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let manifest = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
    let mut listed = Vec::new();
    for e in manifest.split("[[file]]").skip(1) {
        let path = value(e, "path").expect("an entry has a path");
        assert!(value(e, "licence").is_some(), "{path}: no licence");
        assert!(value(e, "source").is_some(), "{path}: no source");
        assert!(value(e, "attribution").is_some(), "{path}: no attribution");
        let bytes = std::fs::read(dir.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        let size: usize = value(e, "size").expect("a size").parse().unwrap();
        assert_eq!(bytes.len(), size, "{path}: size");
        let got: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(Some(got.as_str()), value(e, "sha256"), "{path}: SHA-256");
        listed.push(path.to_owned());
    }
    let mut all = Vec::new();
    files(&dir, &mut all);
    for f in all {
        let rel = f
            .strip_prefix(&dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel != "manifest.toml" {
            assert!(listed.contains(&rel), "{rel} is not in data/manifest.toml");
        }
    }
    // Both voices, every call: 2 × 14 clips.
    assert_eq!(listed.len(), 28);
}
