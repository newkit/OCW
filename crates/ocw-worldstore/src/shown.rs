//! File paths and URLs as the apps show them on screen (user, 2026-12-16:
//! the art project publishes screenshots, so no panel may show the user
//! name or the checkout's folders): the home folder as `~`, the app's
//! data folder as `<data>`, any other absolute path as `…/<last two
//! components>`, a URL without user info and query. Console output and
//! logs keep full paths; only what is drawn goes through here.

use std::path::Path;

/// The folders that are replaced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub home: Option<String>,
    pub data: Option<String>,
}

impl Shown {
    pub fn new(home: Option<&str>, data: Option<&str>) -> Self {
        let clean = |s: &str| {
            let t = s.trim_end_matches(['/', '\\']);
            (!t.is_empty()).then(|| t.to_string())
        };
        Self {
            home: home.and_then(clean),
            data: data.and_then(clean),
        }
    }

    /// This machine's home folder and the app's data folder
    /// (`OCW_DATA_DIR`, else `<system data dir>/ocw`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn current() -> Self {
        let home = dirs::home_dir();
        let data = std::env::var_os(crate::home::ENV_DATA)
            .map(std::path::PathBuf::from)
            .or_else(|| dirs::data_dir().map(|d| d.join("ocw")));
        Self::new(
            home.as_deref().and_then(Path::to_str),
            data.as_deref().and_then(Path::to_str),
        )
    }

    /// A path for the screen.
    pub fn path(&self, p: &Path) -> String {
        self.path_str(&p.to_string_lossy())
    }

    /// A path given as text (either separator).
    pub fn path_str(&self, s: &str) -> String {
        if is_url(s) {
            return url(s);
        }
        let n = norm(s);
        for (root, label) in [(&self.data, "<data>"), (&self.home, "~")] {
            let rest = root.as_ref().and_then(|r| strip_root(&n, &norm(r)));
            if let Some(rest) = rest {
                return if rest.is_empty() {
                    label.into()
                } else {
                    format!("{label}/{rest}")
                };
            }
        }
        if let Some(rest) = foreign_home(&n) {
            return if rest.is_empty() {
                "~".into()
            } else {
                format!("~/{rest}")
            };
        }
        if is_absolute(&n) {
            let parts: Vec<&str> = n
                .split('/')
                .filter(|c| !c.is_empty() && !c.ends_with(':'))
                .collect();
            return match parts.len() {
                0 => "/".into(),
                1 => format!("…/{}", parts[0]),
                k => format!("…/{}/{}", parts[k - 2], parts[k - 1]),
            };
        }
        s.to_string()
    }

    /// A world or grid spec: a path or URL, maybe with `#ZONE`. A local
    /// path below the home folder shows only its last two parts (the
    /// checkout's folders are as private as the user name).
    pub fn spec(&self, s: &str) -> String {
        let (a, zone) = match s.split_once('#') {
            Some((a, z)) => (a, format!("#{z}")),
            None => (s, String::new()),
        };
        let shown = self.path_str(a);
        let shown = if shown.starts_with("~/") {
            let parts: Vec<&str> = shown.split('/').collect();
            match parts.len() {
                n if n > 3 => format!("…/{}/{}", parts[n - 2], parts[n - 1]),
                _ => shown,
            }
        } else {
            shown
        };
        format!("{shown}{zone}")
    }

    /// Free text (a status message): every place the home or data folder
    /// (or any `/home/NAME`, `C:\Users\NAME`) occurs is replaced and the
    /// rest of that path is shown with `/`.
    pub fn text(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let chars: Vec<char> = s.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let at_start = i == 0 || !is_path_char(chars[i - 1]);
            if at_start {
                let rest: String = chars[i..].iter().collect();
                if let Some(len) = starts_with_private(&rest, self) {
                    let token: String = chars[i..i + len].iter().collect();
                    out.push_str(&self.path_str(&token));
                    i += len;
                    continue;
                }
            }
            out.push(chars[i]);
            i += 1;
        }
        out
    }
}

/// How many chars of `rest` form a path token that starts at a private
/// root (0 = no).
fn starts_with_private(rest: &str, sh: &Shown) -> Option<usize> {
    let n = norm(rest);
    let private = [&sh.data, &sh.home]
        .into_iter()
        .flatten()
        .any(|r| strip_root(&n, &norm(r)).is_some())
        || foreign_home(&n).is_some();
    if !private {
        return None;
    }
    // The token ends at whitespace, a quote or a closing bracket.
    let len = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && !"\"'`),;<>|".contains(*c))
        .count();
    (len > 0).then_some(len)
}

fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || "/\\.-_~:".contains(c)
}

fn norm(s: &str) -> String {
    s.replace('\\', "/")
}

/// `rest` after `root` when `s` is `root` or below it (a whole component;
/// the drive letter ignores case).
fn strip_root<'a>(s: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches('/');
    if s.len() < root.len() || !s.is_char_boundary(root.len()) {
        return None;
    }
    let (head, tail) = s.split_at(root.len());
    if !head.eq_ignore_ascii_case(root) && head != root {
        return None;
    }
    if tail.is_empty() {
        return Some("");
    }
    tail.strip_prefix('/').map(|t| t.trim_end_matches('/'))
}

/// `/home/NAME/…`, `/Users/NAME/…`, `C:/Users/NAME/…` of another account.
fn foreign_home(n: &str) -> Option<&str> {
    let body = match n.as_bytes() {
        [d, b':', b'/', ..] if d.is_ascii_alphabetic() => &n[3..],
        _ => n.strip_prefix('/')?,
    };
    let rest = ["home/", "Users/", "users/"]
        .iter()
        .find_map(|p| body.strip_prefix(p))?;
    let (name, tail) = rest.split_once('/').unwrap_or((rest, ""));
    (!name.is_empty()).then_some(tail.trim_end_matches('/'))
}

fn is_absolute(n: &str) -> bool {
    n.starts_with('/') || matches!(n.as_bytes(), [d, b':', b'/', ..] if d.is_ascii_alphabetic())
}

fn is_url(s: &str) -> bool {
    s.split_once("://").is_some_and(|(sch, _)| {
        !sch.is_empty()
            && sch
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// A URL without user info, query and fragment.
pub fn url(s: &str) -> String {
    let Some((scheme, rest)) = s.split_once("://") else {
        return s.to_string();
    };
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (auth, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let host = auth.rsplit('@').next().unwrap_or(auth);
    format!("{scheme}://{host}{path}")
}

/// [`Shown::path`] for this machine.
#[cfg(not(target_arch = "wasm32"))]
pub fn path(p: &Path) -> String {
    Shown::current().path(p)
}

/// [`Shown::spec`] for this machine.
#[cfg(not(target_arch = "wasm32"))]
pub fn spec(s: &str) -> String {
    Shown::current().spec(s)
}

/// [`Shown::text`] for this machine.
#[cfg(not(target_arch = "wasm32"))]
pub fn text(s: &str) -> String {
    Shown::current().text(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh() -> Shown {
        Shown::new(Some("/home/ada"), Some("/home/ada/.local/share/ocw"))
    }

    #[test]
    fn home_data_and_others() {
        let s = sh();
        assert_eq!(s.path(Path::new("/home/ada")), "~");
        assert_eq!(
            s.path(Path::new("/home/ada/src/OCW/x.pkg")),
            "~/src/OCW/x.pkg"
        );
        assert_eq!(
            s.path(Path::new("/home/ada/.local/share/ocw/cache/a")),
            "<data>/cache/a"
        );
        assert_eq!(
            s.path(Path::new("/var/tmp/ocw/worlds/li.ocwpkg")),
            "…/worlds/li.ocwpkg"
        );
        assert_eq!(s.path(Path::new("/home/adam/x")), "~/x");
        assert_eq!(s.path_str("relative/dir"), "relative/dir");
    }

    #[test]
    fn windows_paths() {
        let s = Shown::new(
            Some(r"C:\Users\Ada"),
            Some(r"C:\Users\Ada\AppData\Roaming\ocw"),
        );
        assert_eq!(s.path_str(r"C:\Users\Ada\OCW\Studio"), "~/OCW/Studio");
        assert_eq!(s.path_str(r"c:\users\ada\x"), "~/x");
        assert_eq!(
            s.path_str(r"C:\Users\Ada\AppData\Roaming\ocw\cache"),
            "<data>/cache"
        );
        assert_eq!(s.path_str(r"C:\Users\Bea\Desktop\a.pkg"), "~/Desktop/a.pkg");
        assert_eq!(s.path_str(r"D:\src\OCW\grid\root.json"), "…/grid/root.json");
        // Another user on a Linux-style path with a Mac home.
        assert_eq!(sh().path_str("/Users/bea/Documents/a"), "~/Documents/a");
    }

    #[test]
    fn urls_lose_user_info_and_query() {
        assert_eq!(
            url("https://ada:secret@files.example.invalid:44433/grid/latest?token=abc#32N"),
            "https://files.example.invalid:44433/grid/latest"
        );
        let s = sh();
        assert_eq!(
            s.spec("https://u@h.example.invalid/worlds/root.json?k=1#32N"),
            "https://h.example.invalid/worlds/root.json#32N"
        );
        assert_eq!(
            s.spec("/home/ada/grid/1/root.json#32N"),
            "~/grid/1/root.json#32N"
        );
    }

    #[test]
    fn free_text_is_scrubbed() {
        let s = sh();
        assert_eq!(
            s.text("saved /home/ada/OCW/Studio/a.json (3 ops) and /srv/x/y/z"),
            "saved ~/OCW/Studio/a.json (3 ops) and /srv/x/y/z"
        );
        assert_eq!(s.text("no paths here"), "no paths here");
        assert_eq!(
            s.text("open '/home/ada/p.pkg': missing"),
            "open '~/p.pkg': missing"
        );
    }
}
