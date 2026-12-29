//! The command line: made by the installer, read strictly.

/// What the program is to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// The page, then the uninstall of this product (Settings > Apps).
    Page { product: String },
    /// Close the programs that run from this folder (every install,
    /// change, upgrade and uninstall).
    Close { folder: String },
    /// Delete the data of these kinds (the end of an uninstall).
    Delete { kinds: String, upgrading: String },
    /// Print what there is; deletes nothing.
    List,
}

/// A Windows Installer product code, `{8-4-4-4-12}`.
pub fn is_product_code(s: &str) -> bool {
    let Some(inner) = s.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
        return false;
    };
    let lens: Vec<_> = inner.split('-').map(str::len).collect();
    lens == [8, 4, 4, 4, 12] && inner.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
}

pub fn parse(args: &[String]) -> Result<Mode, String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["--product", code] if is_product_code(code) => Ok(Mode::Page {
            product: code.into(),
        }),
        ["--close", folder] => Ok(Mode::Close {
            folder: folder.into(),
        }),
        ["--delete", kinds, "--upgrading", upgrading] => Ok(Mode::Delete {
            kinds: kinds.into(),
            upgrading: upgrading.into(),
        }),
        ["--list"] => Ok(Mode::List),
        _ => Err(format!("not understood: {args:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Mode, String> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn only_the_installers_lines_are_understood() {
        let code = "{0D6E1C1A-3C1B-4B0E-9E42-0123456789AB}";
        assert!(matches!(p(&["--product", code]), Ok(Mode::Page { .. })));
        assert!(matches!(p(&["--close", "C:\\x"]), Ok(Mode::Close { .. })));
        assert_eq!(p(&["--list"]), Ok(Mode::List));
        assert_eq!(
            p(&["--delete", "worlds", "--upgrading", ""]),
            Ok(Mode::Delete {
                kinds: "worlds".into(),
                upgrading: String::new()
            })
        );
        for bad in [
            &[][..],
            &["--product", "x"],
            &["--product", "{0D6E1C1A} /qn"],
            &["--delete", "worlds"],
            &["--delete", "worlds", "C:\\"],
            &["--delete", "worlds", "--upgrading", "", "more"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
