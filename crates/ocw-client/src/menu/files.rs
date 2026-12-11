//! The OCW folder's rows (spec 3.2.4a, the desktop): *Settings → Account
//! → Folders* shows where the folder is (*OCW folder: change* opens a
//! folder picker, *OCW folder: default* goes back to `~/OCW`); changing it
//! asks whether the data moves along ([`move_rows`]); and the first start
//! of the new version asks once to move the data from the old places
//! ([`migrate_rows`]). Every answer is a console line (`files.home`,
//! `files.move`, `files.migrate`), so keys, gamepad, mouse and touch work
//! as on every page.

use super::pages::{Activate, Row};

/// The Folders page's note.
pub const FOLDERS_NOTE: &str =
    "One folder for all you save: activities, routes, workouts, profiles, config.";
/// The move question (the page's first line; the app adds the folders).
pub const MOVE_QUESTION: &str =
    "Move your existing data (config, activities, routes, …) to the new folder?";
/// The first-start question (the page's first line; the app adds the old
/// places).
pub const MIGRATE_QUESTION: &str = "OCW now keeps everything it saves for you in one folder. Move your data (config, activities, routes, …) there from the old places?";

/// Settings → Account → Folders: the folder (`shown`, e.g. `~/OCW`) and
/// whether it is the default.
pub fn folder_rows(shown: &str, default: bool) -> Vec<Row> {
    let value = if default {
        format!("{shown} (default)")
    } else {
        shown.to_string()
    };
    let mut rows = vec![Row {
        label: "OCW folder: change".into(),
        value: Some(value),
        left: None,
        right: None,
        confirm: Some(Activate::Command("files.home choose".into())),
    }];
    if !default {
        rows.push(Row::action(
            "OCW folder: default (~/OCW)",
            "files.home default",
        ));
    }
    rows
}

/// "Move your existing data … to the new folder?" – *Move* (copy, check,
/// delete; the app starts again there), *Keep it where it is* (the new
/// folder starts empty), *Cancel* (nothing changes).
pub fn move_rows(to: &str) -> Vec<Row> {
    vec![
        Row {
            label: format!("Move it to {to}"),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Command("files.move yes".into())),
        },
        Row::action("Keep it where it is", "files.move no"),
        Row {
            label: "Cancel".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::CommandBack("files.move cancel".into())),
        },
    ]
}

/// The first start's question: *Move* (into `to`), *Not now* (asked again
/// at the next start), *Never* (the old places stay; remembered in
/// `ocw.toml`).
pub fn migrate_rows(to: &str) -> Vec<Row> {
    vec![
        Row {
            label: format!("Move it to {to}"),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Command("files.migrate yes".into())),
        },
        Row {
            label: "Not now (ask at the next start)".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Run("files.migrate no".into())),
        },
        Row {
            label: "Never (keep the old places)".into(),
            value: None,
            left: None,
            right: None,
            confirm: Some(Activate::Run("files.migrate never".into())),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_page_shows_the_folder() {
        let r = folder_rows("~/OCW", true);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].label, "OCW folder: change");
        assert_eq!(r[0].value.as_deref(), Some("~/OCW (default)"));
        assert_eq!(
            r[0].confirm,
            Some(Activate::Command("files.home choose".into()))
        );
        let r = folder_rows("/data/Ada OCW", false);
        assert_eq!(r[0].value.as_deref(), Some("/data/Ada OCW"));
        assert_eq!(
            r[1].confirm,
            Some(Activate::Command("files.home default".into()))
        );
        // The old row is gone.
        assert!(r.iter().all(|r| !r.label.contains("Activities folder")));
    }

    #[test]
    fn the_questions_rows_answer_by_console_lines() {
        let lines = |rows: Vec<Row>| -> Vec<Option<Activate>> {
            rows.into_iter().map(|r| r.confirm).collect()
        };
        assert_eq!(
            lines(move_rows("~/Rides")),
            [
                Some(Activate::Command("files.move yes".into())),
                Some(Activate::Command("files.move no".into())),
                Some(Activate::CommandBack("files.move cancel".into())),
            ]
        );
        assert_eq!(move_rows("~/Rides")[0].label, "Move it to ~/Rides");
        assert_eq!(
            lines(migrate_rows("~/OCW")),
            [
                Some(Activate::Command("files.migrate yes".into())),
                Some(Activate::Run("files.migrate no".into())),
                Some(Activate::Run("files.migrate never".into())),
            ]
        );
    }
}
