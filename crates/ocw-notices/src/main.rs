//! `ocw-notices`: the licences of what others wrote and our programs
//! contain, as one text file for a release (spec 11.7).
//!
//! ```text
//! ocw-notices --out THIRD-PARTY-NOTICES.txt --target x86_64-pc-windows-msvc
//!   --features ocw-desktop/voice --package ocw-desktop --package ocw-server
//!   --extra "WebRTC=path/to/LICENSE.md"
//! ```
//!
//! The crates are those `cargo metadata` names for the target and features:
//! everything the packages need to run, without tools of the build and of
//! the tests. Each crate's own licence files are read from its source; the
//! same text is printed once. `--extra NAME=FILE` adds what is no crate. A
//! crate that names no licence at all ends the run with an error.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::Value;

#[derive(Debug, Default)]
struct Args {
    out: PathBuf,
    target: String,
    features: Vec<String>,
    packages: Vec<String>,
    extra: Vec<(String, PathBuf)>,
}

fn args(list: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    let mut list = list;
    while let Some(k) = list.next() {
        let v = list
            .next()
            .ok_or_else(|| format!("{k}: a value is missing"))?;
        match k.as_str() {
            "--out" => a.out = v.into(),
            "--target" => a.target = v,
            "--features" => a.features.push(v),
            "--package" => a.packages.push(v),
            "--extra" => {
                let (name, file) = v.split_once('=').ok_or("--extra NAME=FILE")?;
                a.extra.push((name.into(), file.into()));
            }
            _ => return Err(format!("unknown: {k}")),
        }
    }
    if a.out.as_os_str().is_empty() || a.target.is_empty() || a.packages.is_empty() {
        return Err("--out, --target and --package are needed".into());
    }
    Ok(a)
}

/// Something of others: what the list says about it, and its texts.
#[derive(Debug, Clone, PartialEq)]
struct Work {
    name: String,
    /// The licence as its authors name it (`MIT OR Apache-2.0`).
    licence: String,
    url: String,
    authors: String,
    texts: Vec<String>,
}

/// Whether a package is ours: a member of the workspace. (`vendor/` holds
/// changed copies of others' crates.)
fn ours(p: &Value, members: &BTreeSet<&str>) -> bool {
    p["id"].as_str().is_some_and(|id| members.contains(id))
}

/// The ids of every package `roots` need at run time, themselves included.
fn needed<'a>(meta: &'a Value, roots: &[String]) -> Result<BTreeSet<&'a str>, String> {
    let nodes: HashMap<&str, &Value> = meta["resolve"]["nodes"]
        .as_array()
        .ok_or("cargo metadata has no graph")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let packages = meta["packages"].as_array().ok_or("no packages")?;
    let mut todo = Vec::new();
    for r in roots {
        let p = packages
            .iter()
            .find(|p| p["name"] == r.as_str() && p["source"].is_null())
            .ok_or_else(|| format!("no package {r}"))?;
        todo.push(p["id"].as_str().unwrap_or_default());
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        for d in nodes[id]["deps"].as_array().into_iter().flatten() {
            let normal = d["dep_kinds"]
                .as_array()
                .is_some_and(|k| k.iter().any(|k| k["kind"].is_null()));
            if normal && let Some(p) = d["pkg"].as_str() {
                todo.push(p);
            }
        }
    }
    Ok(seen)
}

/// `LICENSE`, `LICENCE-MIT.txt`, `COPYING`, `NOTICE`, … – not source code.
fn is_licence_file(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    let starts = [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "COPYRIGHT",
        "NOTICE",
        "UNLICENSE",
        "OFL",
        "UFL",
    ];
    let code = [".RS", ".TOML", ".PY", ".SH", ".HTML", ".JSON"];
    starts.iter().any(|s| n.starts_with(s)) && !code.iter().any(|c| n.ends_with(c))
}

fn read(p: &Path) -> Result<String, String> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let s = String::from_utf8_lossy(&b).replace("\r\n", "\n");
    Ok(s.trim_start_matches('\u{feff}').trim_end().to_string())
}

/// The licence files of a crate: beside its Cargo.toml, in `LICENSES/`,
/// beside its fonts in `fonts/`, and the one its `license-file` names.
fn texts(dir: &Path, named: Option<&str>) -> Result<Vec<String>, String> {
    let mut files = BTreeSet::new();
    for d in [
        dir.to_path_buf(),
        dir.join("fonts"),
        dir.join("LICENSES"),
        dir.join("licenses"),
    ] {
        let all = d != dir && !d.ends_with("fonts");
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // Beside a font any text is about the font.
            let font = d.ends_with("fonts") && name.ends_with(".txt");
            if e.path().is_file() && (all || font || is_licence_file(&name)) {
                files.insert(e.path());
            }
        }
    }
    if let Some(n) = named {
        files.insert(dir.join(n));
    }
    let mut out: Vec<String> = Vec::new();
    for f in files {
        let t = read(&f)?;
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(out)
}

fn works(meta: &Value, roots: &[String]) -> Result<Vec<Work>, String> {
    let needed = needed(meta, roots)?;
    let members: BTreeSet<&str> = meta["workspace_members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut out = Vec::new();
    for p in meta["packages"].as_array().into_iter().flatten() {
        if !p["id"].as_str().is_some_and(|id| needed.contains(id)) || ours(p, &members) {
            continue;
        }
        let s = |k: &str| p[k].as_str().unwrap_or_default().to_string();
        let name = format!("{} {}", s("name"), s("version"));
        let manifest = PathBuf::from(s("manifest_path"));
        let dir = manifest.parent().ok_or("a package without a folder")?;
        let texts = texts(dir, p["license_file"].as_str())?;
        let licence = match (s("license"), texts.is_empty()) {
            (l, _) if !l.is_empty() => l,
            (_, false) => "see its text".into(),
            _ => return Err(format!("{name} names no licence and has no licence file")),
        };
        let authors: Vec<_> = p["authors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            // Names without the addresses.
            .map(|a| a.split('<').next().unwrap_or(a).trim())
            .filter(|a| !a.is_empty())
            .collect();
        out.push(Work {
            name,
            licence,
            url: s("repository"),
            authors: authors.join(", "),
            texts,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Crates without a text of their own whose licence's text is nowhere in
/// the release: neither ours (MIT, Apache-2.0) nor another crate's.
fn without_text(works: &[Work]) -> Vec<&str> {
    let in_a_text = |words: &str| {
        works
            .iter()
            .any(|w| w.texts.iter().any(|t| t.contains(words)))
    };
    works
        .iter()
        .filter(|w| w.texts.is_empty())
        .filter(|w| {
            !w.licence
                .split([' ', '/', '(', ')'])
                .any(|word| match word {
                    "MIT" | "Apache-2.0" => true,
                    "MIT-0" => in_a_text("MIT No Attribution"),
                    "BSL-1.0" => in_a_text("Boost Software License - Version 1.0"),
                    _ => false,
                })
        })
        .map(|w| w.name.as_str())
        .collect()
}

const LINE: &str = "------------------------------------------------------------------------";

fn page(works: &[Work]) -> String {
    let mut s = String::from(
        "Third-party notices of Open Cycling World\n\
         =========================================\n\n\
         The programs contain work of others, listed here with its licence. Where\n\
         a licence lets one choose (\"MIT OR Apache-2.0\"), any of them applies. The\n\
         licences' texts follow, each once, with the names of what it is for.\n\n",
    );
    for w in works {
        s += &format!("{}  -  {}\n", w.name, w.licence);
        if !w.url.is_empty() {
            s += &format!("    {}\n", w.url);
        }
        if w.texts.is_empty() {
            let by = if w.authors.is_empty() {
                "its authors"
            } else {
                &w.authors
            };
            s += &format!(
                "    Copyright {by}. It comes without a licence text of its own: the text\n    \
                 of the licence named here is below or in LICENSE-MIT / LICENSE-APACHE.\n"
            );
        }
    }
    // The same text with other line breaks is the same.
    let mut by_text: BTreeMap<String, (&str, Vec<&str>)> = BTreeMap::new();
    for w in works {
        for t in &w.texts {
            let key = t.split_whitespace().collect::<Vec<_>>().join(" ");
            by_text.entry(key).or_insert((t, vec![])).1.push(&w.name);
        }
    }
    let mut texts: Vec<_> = by_text.into_values().collect();
    texts.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(b.0)));
    for (t, names) in texts {
        s += &format!("\n{LINE}\nFor: {}\n{LINE}\n\n{t}\n", names.join(", "));
    }
    s
}

fn run() -> Result<String, String> {
    let a = args(std::env::args().skip(1))?;
    let mut c = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    c.args(["metadata", "--format-version", "1", "--locked"]);
    c.args(["--filter-platform", &a.target]);
    if !a.features.is_empty() {
        c.args(["--features", &a.features.join(",")]);
    }
    let out = c.output().map_err(|e| format!("cargo: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let meta: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let mut all = works(&meta, &a.packages)?;
    let crates = all.len();
    for (name, file) in &a.extra {
        let text = read(file)?;
        if text.is_empty() {
            return Err(format!("{} is empty", file.display()));
        }
        all.push(Work {
            name: name.clone(),
            licence: "see its text".into(),
            url: String::new(),
            authors: String::new(),
            texts: vec![text],
        });
    }
    let missing = without_text(&all);
    if !missing.is_empty() {
        return Err(format!(
            "no text of the licence of {} (add it with --extra)",
            missing.join(", ")
        ));
    }
    let text = page(&all);
    std::fs::write(&a.out, &text).map_err(|e| format!("{}: {e}", a.out.display()))?;
    let bare = all.iter().filter(|w| w.texts.is_empty()).count();
    Ok(format!(
        "{crates} crates ({bare} without a text of their own) and {} others, {} KB",
        a.extra.len(),
        text.len() / 1000
    ))
}

fn main() -> ExitCode {
    match run() {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ocw-notices: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pkg(dir: &Path, name: &str, source: Option<&str>, licence: Option<&str>) -> Value {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        json!({"id": name, "name": name, "version": "1.0.0", "source": source,
               "license": licence, "license_file": null, "repository": "https://example.org/r",
               "authors": ["Ada Rider <ada@example.org>"],
               "manifest_path": d.join("Cargo.toml")})
    }

    fn node(id: &str, deps: &[(&str, Option<&str>)]) -> Value {
        let deps: Vec<_> = deps
            .iter()
            .map(|(p, k)| json!({"pkg": p, "dep_kinds": [{"kind": k}]}))
            .collect();
        json!({"id": id, "deps": deps})
    }

    /// Two crates with the same text, a changed copy in `vendor/`, a tool of
    /// the build, a crate no program needs.
    fn meta(dir: &Path) -> Value {
        let r = Some("registry");
        let mit = Some("MIT");
        json!({
            "workspace_members": ["app", "own"],
            "packages": [
                pkg(dir, "app", None, mit), pkg(dir, "own", None, mit),
                pkg(dir, "vendored", None, mit), pkg(dir, "one", r, mit),
                pkg(dir, "two", r, mit), pkg(dir, "bare", r, Some("MIT OR Apache-2.0")),
                pkg(dir, "builder", r, mit), pkg(dir, "unused", r, mit),
            ],
            "resolve": {"nodes": [
                node("app", &[("own", None), ("builder", Some("build")), ("bare", None)]),
                node("own", &[("one", None), ("two", None), ("vendored", None)]),
                node("vendored", &[]), node("one", &[]), node("two", &[]),
                node("bare", &[]), node("builder", &[]), node("unused", &[]),
            ]},
        })
    }

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("ocw-notices-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    #[test]
    fn what_the_programs_contain_is_listed_with_its_texts() {
        let d = dir("list");
        let m = meta(&d.0);
        for (f, t) in [
            ("one/LICENSE-MIT", "MIT\r\ntext of Ada\r\n"),
            ("two/license", "MIT text\nof Ada\n"),
            ("two/license.rs", "code"),
            ("vendored/COPYING", "vendored text"),
        ] {
            std::fs::write(d.0.join(f), t).unwrap();
        }
        let w = works(&m, &["app".into()]).unwrap();
        let names: Vec<_> = w.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(
            names,
            ["bare 1.0.0", "one 1.0.0", "two 1.0.0", "vendored 1.0.0"]
        );
        let s = page(&w);
        assert!(s.contains("bare 1.0.0  -  MIT OR Apache-2.0"));
        assert!(s.contains("Copyright Ada Rider. It comes without"));
        assert!(!s.contains("ada@"), "no addresses");
        // Once for both, whatever the line breaks.
        assert!(s.contains("For: one 1.0.0, two 1.0.0\n"));
        assert_eq!(
            s.matches("text of Ada").count() + s.matches("text\nof Ada").count(),
            1
        );
        assert!(s.contains("vendored text") && !s.contains("builder") && !s.contains("code"));
        assert!(works(&m, &["nothing".into()]).is_err());
    }

    #[test]
    fn a_crate_without_any_licence_is_an_error() {
        let d = dir("none");
        let mut m = meta(&d.0);
        m["packages"][3]["license"] = Value::Null;
        let e = works(&m, &["app".into()]).unwrap_err();
        assert!(e.contains("one 1.0.0 names no licence"), "{e}");
        std::fs::write(d.0.join("one/LICENSE"), "own terms").unwrap();
        let w = works(&m, &["app".into()]).unwrap();
        assert_eq!(w[1].licence, "see its text");
    }

    #[test]
    fn a_licence_without_its_text_anywhere_is_an_error() {
        let w = |name: &str, licence: &str, texts: &[&str]| Work {
            name: name.into(),
            licence: licence.into(),
            url: String::new(),
            authors: String::new(),
            texts: texts.iter().map(|t| t.to_string()).collect(),
        };
        let mut all = vec![
            w("a", "MIT/Apache-2.0", &[]),
            w("b", "BSL-1.0", &[]),
            w("c", "MIT-0", &[]),
            w("d", "Odd-1.0", &["odd"]),
        ];
        assert_eq!(without_text(&all), ["b", "c"]);
        all.push(w("e", "BSL-1.0", &["Boost Software License - Version 1.0"]));
        assert_eq!(without_text(&all), ["c"]);
    }

    #[test]
    fn the_command_line() {
        let a = |s: &str| args(s.split(' ').map(String::from));
        let ok = a("--out o --target t --package p --package q --extra A=b=c").unwrap();
        assert_eq!(ok.packages, ["p", "q"]);
        assert_eq!(ok.extra, [("A".to_string(), PathBuf::from("b=c"))]);
        for bad in [
            "--out o",
            "--out",
            "--what x",
            "--out o --target t --package p --extra A",
        ] {
            assert!(a(bad).is_err(), "{bad}");
        }
    }
}
