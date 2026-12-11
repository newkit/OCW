//! Every file of `data/` has an entry in `data/manifest.toml` with its
//! licence, and the recorded size and SHA-256 match (spec 3.4.3, 13).

use sha2::{Digest, Sha256};
use std::path::Path;

fn value<'a>(entry: &'a str, key: &str) -> Option<&'a str> {
    entry.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"'))
    })
}

#[test]
fn every_data_file_is_in_the_manifest_with_its_checksum() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let manifest = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
    let entries: Vec<&str> = manifest.split("[[file]]").skip(1).collect();
    let mut listed = Vec::new();
    for e in &entries {
        let path = value(e, "path").expect("an entry has a path");
        assert!(value(e, "licence").is_some(), "{path}: no licence");
        assert!(value(e, "source").is_some(), "{path}: no source");
        let bytes = std::fs::read(dir.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        if let Some(size) = value(e, "size") {
            assert_eq!(bytes.len(), size.parse::<usize>().unwrap(), "{path}: size");
        }
        if let Some(sum) = value(e, "sha256") {
            let got: String = Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(got, sum, "{path}: SHA-256");
        }
        if let Some(text) = value(e, "licence_text") {
            assert!(dir.join(text).is_file(), "{path}: licence text {text}");
        }
        listed.push(path.to_owned());
    }
    for f in std::fs::read_dir(&dir).unwrap() {
        let name = f.unwrap().file_name().to_string_lossy().into_owned();
        if name != "manifest.toml" {
            assert!(
                listed.contains(&name),
                "{name} is not in data/manifest.toml"
            );
        }
    }
    // The answer table is listed with its checksum.
    assert!(manifest.contains("b31d56e06619e908bd853a2ab4397903f87595949d10636866f021c384d9a954"));
}
