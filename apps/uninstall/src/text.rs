//! The page's words, English and German (the installer's two languages).

use crate::data::Kind;

/// One language's texts.
pub struct Text {
    pub german: bool,
    pub title: &'static str,
    pub intro: &'static str,
    /// Per kind, in the order of [`Kind::ALL`].
    pub kinds: [&'static str; 4],
    pub measuring: &'static str,
    pub nothing: &'static str,
    /// `{}`: the link.
    pub link: &'static str,
    /// `{}`: a user's folder the program does not trust.
    pub odd: &'static str,
    pub keys: &'static str,
    /// `{}`: the folder.
    pub moved: &'static str,
    pub uninstall: &'static str,
    pub cancel: &'static str,
    /// `{}`: the kinds, one per line.
    pub confirm: &'static str,
    pub failed: &'static str,
    pub no_product: &'static str,
}

pub const ENGLISH: Text = Text {
    german: false,
    title: "Uninstall Open Cycling World",
    intro: "Open Cycling World is removed from this computer. Tick the data that is to be deleted too. What is deleted cannot be brought back; what is not ticked stays and is there again after a new installation.",
    kinds: [
        "&Rides, photos, rider profiles and the workshop",
        "&Settings, sign-ins, secrets and logs",
        "R&outes, workouts and OCW Studio's work: patches, built worlds, autosaves",
        "Downloaded &worlds (they can be downloaded again)",
    ],
    measuring: "looking \u{2026}",
    nothing: "nothing there",
    link: "{} is a link: it stays and is not followed.",
    odd: "Nothing can be deleted: {} is an unusual place for a user's folder.",
    keys: "The signing keys of worlds you built yourself always stay.",
    moved: "Your OCW folder is at {}. It stays; delete it yourself if you no longer need it.",
    uninstall: "&Uninstall",
    cancel: "Cancel",
    confirm: "This is deleted for good:\n\n{}\n\nContinue?",
    failed: "Windows Installer could not be started.",
    no_product: "This program belongs to the installed Open Cycling World. Uninstall it in Settings > Apps.",
};

pub const GERMAN: Text = Text {
    german: true,
    title: "Open Cycling World deinstallieren",
    intro: "Open Cycling World wird von diesem Computer entfernt. Kreuze an, welche Daten mit gelöscht werden sollen. Gelöschtes lässt sich nicht zurückholen; was nicht angekreuzt ist, bleibt und ist nach einer neuen Installation wieder da.",
    kinds: [
        "&Fahrten, Fotos, Fahrerprofile und die Werkstatt",
        "&Einstellungen, Anmeldungen, Zugangsdaten und Protokolle",
        "&Routen, Workouts und OCW Studio: Patches, gebaute Welten, Sicherungen",
        "Heruntergeladene &Welten (lassen sich erneut herunterladen)",
    ],
    measuring: "wird ermittelt \u{2026}",
    nothing: "nichts vorhanden",
    link: "{} ist eine Verknüpfung: Sie bleibt, ihr wird nicht gefolgt.",
    odd: "Hier lässt sich nichts löschen: {} ist ein ungewöhnlicher Ort für einen Benutzerordner.",
    keys: "Die Signaturschlüssel selbst gebauter Welten bleiben immer.",
    moved: "Dein OCW-Ordner liegt in {}. Er bleibt; lösche ihn selbst, wenn du ihn nicht mehr brauchst.",
    uninstall: "&Deinstallieren",
    cancel: "Abbrechen",
    confirm: "Das wird endgültig gelöscht:\n\n{}\n\nFortfahren?",
    failed: "Der Windows Installer ließ sich nicht starten.",
    no_product: "Dieses Programm gehört zum installierten Open Cycling World. Deinstalliere es unter Einstellungen > Apps.",
};

/// By the Windows display language's id: German, else English.
pub fn for_language(langid: u16) -> &'static Text {
    if langid & 0x3FF == 0x07 {
        &GERMAN
    } else {
        &ENGLISH
    }
}

impl Text {
    pub fn kind(&self, k: Kind) -> &'static str {
        self.kinds[Kind::ALL.iter().position(|x| *x == k).unwrap_or(0)]
    }

    /// A kind without the `&` of its key.
    pub fn plain(&self, k: Kind) -> String {
        self.kind(k).replace('&', "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_follows_windows() {
        for (id, german) in [
            (0x0407, true),
            (0x0807, true),
            (0x0C07, true),
            (0x0409, false),
            (0x040C, false),
        ] {
            assert_eq!(for_language(id).german, german, "{id:#x}");
        }
    }

    /// Placeholders in both; every key (`&`) of a page once.
    #[test]
    fn both_languages_are_complete() {
        for t in [&ENGLISH, &GERMAN] {
            for s in [t.link, t.odd, t.moved, t.confirm] {
                assert_eq!(s.matches("{}").count(), 1, "{s}");
            }
            let mut keys: Vec<char> = t
                .kinds
                .iter()
                .chain([&t.uninstall])
                .map(|s| {
                    assert_eq!(s.matches('&').count(), 1, "{s}");
                    s[s.find('&').unwrap() + 1..]
                        .chars()
                        .next()
                        .unwrap()
                        .to_ascii_lowercase()
                })
                .collect();
            keys.sort();
            let n = keys.len();
            keys.dedup();
            assert_eq!(keys.len(), n, "{keys:?}");
        }
    }
}
