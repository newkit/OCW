//! Navi → Routes, the same list in both apps (spec 2.7 *The route
//! library*, Q1 (a)): the loaded world package's routes, then the route
//! library's routes of that world – a kept one rides at once, the others
//! are fetched and checked by SHA-256 when chosen (`ride.library-route
//! ID`) –, then a note when the last library download failed. The desktop
//! adds the user's route files after the library's; the browser its
//! imported GPX routes kept in the page and *Import GPX …* (spec 2.7
//! stage 3, `gpx_preview`).

use super::pages::{Activate, Row, info_row, short_label};
use ocw_render::hud::Units;

/// The console command that rides a library route (both apps).
pub const LIBRARY_COMMAND: &str = "ride.library-route";

/// A route of the loaded package as the list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageRoute {
    pub name: String,
    pub length_m: f64,
    pub climb_m: Option<f64>,
}

/// A library route as the list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryEntry {
    pub id: String,
    pub name: String,
    pub length_m: f64,
    pub climb_m: f64,
    /// Its GPX file is kept here (rides without the network); `false`:
    /// fetched when chosen.
    pub kept: bool,
}

/// "12.4 km".
pub fn km(m: f64, units: Units) -> String {
    units.distance_text(m, 1)
}

/// "12.4 km, 830 m up" (no climb under 1 m).
pub fn route_value(length_m: f64, climb_m: Option<f64>, units: Units) -> String {
    match climb_m {
        Some(c) if c >= 1.0 => format!("{}, {} up", km(length_m, units), units.height_text(c)),
        _ => km(length_m, units),
    }
}

/// `ride.library-route "ID"`.
pub fn library_line(id: &str) -> String {
    format!("{LIBRARY_COMMAND} \"{id}\"")
}

fn ask(label: &str, value: String, line: String) -> Row {
    Row {
        label: short_label(label, 24),
        value: Some(value),
        left: None,
        right: None,
        confirm: Some(Activate::Ask(line)),
    }
}

/// The package's routes; `line` is the app's command that rides one.
pub fn package_rows(
    routes: &[PackageRoute],
    line: impl Fn(&str) -> String,
    units: Units,
) -> Vec<Row> {
    routes
        .iter()
        .map(|r| {
            ask(
                &r.name,
                route_value(r.length_m, r.climb_m, units),
                line(&r.name),
            )
        })
        .collect()
}

/// The library's routes: length, climb and *library* when kept,
/// *download* when not.
pub fn library_rows(entries: &[LibraryEntry], units: Units) -> Vec<Row> {
    entries
        .iter()
        .map(|r| {
            ask(
                &r.name,
                format!(
                    "{}, {}",
                    route_value(r.length_m, Some(r.climb_m), units),
                    if r.kept { "library" } else { "download" }
                ),
                library_line(&r.id),
            )
        })
        .collect()
}

/// The note after the routes when the last library download failed.
pub fn library_error_row(error: &str) -> Row {
    info_row("Library route failed", Some(short_label(error, 27)))
}

/// The browser's Navi → Routes: the package's routes, the library's, the
/// rider's imported ones (spec 2.7 stage 3) and the last download's error
/// – a line when there is no route –, then *Import GPX …* when `import`.
pub fn route_rows(
    package: &[PackageRoute],
    line: impl Fn(&str) -> String,
    library: &[LibraryEntry],
    imported: &[super::gpx_preview::ImportedEntry],
    error: Option<&str>,
    import: bool,
    units: Units,
) -> Vec<Row> {
    let mut out = package_rows(package, line, units);
    out.extend(library_rows(library, units));
    out.extend(super::gpx_preview::imported_rows(imported, units));
    if out.is_empty() {
        out.push(info_row("No routes in this world", None));
    }
    if let Some(e) = error {
        out.push(library_error_row(e));
    }
    if import {
        out.push(super::gpx_preview::import_row());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_the_package_then_the_library_then_the_note() {
        let package = [PackageRoute {
            name: "Valley".into(),
            length_m: 12_400.0,
            climb_m: None,
        }];
        let library = [
            LibraryEntry {
                id: "w1/ada-climb".into(),
                name: "Ada's climb".into(),
                length_m: 8_200.0,
                climb_m: 540.0,
                kept: false,
            },
            LibraryEntry {
                id: "w1/bea-ridge".into(),
                name: "Bea's ridge".into(),
                length_m: 21_000.0,
                climb_m: 0.0,
                kept: true,
            },
        ];
        let imported = [super::super::gpx_preview::ImportedEntry {
            key: "adas-ride".into(),
            name: "Ada's ride".into(),
            length_m: 5_000.0,
            climb_m: 20.0,
        }];
        let rows = route_rows(
            &package,
            |n| format!("ride.route \"{n}\""),
            &library,
            &imported,
            Some("bent"),
            true,
            Units::Metric,
        );
        let shown: Vec<String> = rows
            .iter()
            .map(|r| format!("{}: {}", r.label, r.value.clone().unwrap_or_default()))
            .collect();
        assert_eq!(
            shown,
            [
                "Valley: 12.4 km",
                "Ada's climb: 8.2 km, 540 m up, download",
                "Bea's ridge: 21.0 km, library",
                "Ada's ride: 5.0 km, 20 m up, imported",
                "Library route failed: bent",
                "Import GPX ...: ",
            ]
        );
        assert_eq!(
            rows[1].confirm,
            Some(Activate::Ask("ride.library-route \"w1/ada-climb\"".into()))
        );
        assert_eq!(
            route_rows(&[], |n| n.into(), &[], &[], None, false, Units::Metric)[0].label,
            "No routes in this world"
        );
    }
}
