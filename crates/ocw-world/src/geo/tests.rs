use super::*;

#[test]
fn unproject_inverts_project() {
    let p = LocalProjection::new(47.15, 9.55);
    assert_eq!(p.unproject([0.0, 0.0]), (47.15, 9.55));
    let (lat, lon) = p.unproject(p.project(47.2, 9.6));
    assert!((lat - 47.2).abs() < 1e-12 && (lon - 9.6).abs() < 1e-12);
    // 1 km south-east of the centre.
    let (lat, lon) = p.unproject([1000.0, 1000.0]);
    assert!(lat < 47.15 && lon > 9.55);
    assert!(((47.15 - lat) * 111_195.0 - 1000.0).abs() < 1.0);
}

/// A reference point: (lat, lon) in WGS84, its UTM zone, easting,
/// northing, point scale factor and grid convergence (degrees) computed
/// with PROJ 9.8.1 (pyproj 3.8.0, EPSG:4326 → EPSG:326zz / 327zz,
/// `Proj.get_factors`: `meridional_scale`, `meridian_convergence`) – the
/// reference implementation of the exact transverse Mercator (Karney 2011).
struct Ref {
    name: &'static str,
    lat: f64,
    lon: f64,
    zone: (u8, bool),
    e: f64,
    n: f64,
    k: f64,
    conv: f64,
}

const REFS: &[Ref] = &[
    Ref {
        name: "Karlsruhe Schloss",
        lat: 49.01396,
        lon: 8.40442,
        zone: (32, false),
        e: 456_450.059_6,
        n: 5_429_178.515_5,
        k: 0.999_623_299,
        conv: -0.449_592,
    },
    Ref {
        name: "Feldberg",
        lat: 47.87381,
        lon: 8.00444,
        zone: (32, false),
        e: 425_555.145_1,
        n: 5_302_754.597_0,
        k: 0.999_668_099,
        conv: -0.738_410,
    },
    Ref {
        name: "Vaduz",
        lat: 47.14105,
        lon: 9.52092,
        zone: (32, false),
        e: 539_498.858_7,
        n: 5_220_970.301_7,
        k: 0.999_619_174,
        conv: 0.381_855,
    },
    Ref {
        name: "Teide",
        lat: 28.27222,
        lon: -16.64250,
        zone: (28, false),
        e: 338_900.662_1,
        n: 3_128_452.107_1,
        k: 0.999_920_316,
        conv: -0.778_157,
    },
    Ref {
        name: "Andorra la Vella",
        lat: 42.50779,
        lon: 1.52109,
        zone: (31, false),
        e: 378_497.572_6,
        n: 4_707_217.745_4,
        k: 0.999_781_634,
        conv: -0.999_407,
    },
    Ref {
        name: "Table Mountain (southern hemisphere)",
        lat: -33.96280,
        lon: 18.40380,
        zone: (34, true),
        e: 260_111.000_9,
        n: 6_238_931.164_2,
        k: 1.000_309_458,
        conv: 1.451_072,
    },
    Ref {
        name: "zone 32's western edge at 48 N",
        lat: 48.0,
        lon: 6.0001,
        zone: (32, false),
        e: 276_231.543_1,
        n: 5_320_655.498_7,
        k: 1.000_215_311,
        conv: -2.230_281,
    },
    Ref {
        name: "Bergen (zone 32V exception)",
        lat: 60.39,
        lon: 5.32,
        zone: (32, false),
        e: 297_230.220_2,
        n: 6_700_510.175_3,
        k: 1.000_103_855,
        conv: -3.200_503,
    },
    Ref {
        name: "Black Forest box, north-west corner",
        lat: 49.30,
        lon: 7.50,
        zone: (32, false),
        e: 390_948.505_2,
        n: 5_461_888.565_6,
        k: 0.999_746_082,
        conv: -1.137_313,
    },
    Ref {
        name: "Black Forest box, south-east corner",
        lat: 47.50,
        lon: 8.90,
        zone: (32, false),
        e: 492_468.657_3,
        n: 5_260_734.578_7,
        k: 0.999_600_697,
        conv: -0.073_728,
    },
];

#[test]
fn utm_matches_the_reference_points_to_a_fifth_of_a_millimetre() {
    for r in REFS {
        let zone = UtmZone::of(r.lat, r.lon);
        assert_eq!((zone.number, zone.south), r.zone, "{}", r.name);
        let (e, n) = zone.forward(r.lat, r.lon);
        assert!(
            (e - r.e).abs() < 2e-4 && (n - r.n).abs() < 2e-4,
            "{}: E {e:.4} N {n:.4}, PROJ E {} N {}",
            r.name,
            r.e,
            r.n
        );
        // Inverse of PROJ's coordinates: back within a millimetre.
        let (lat, lon) = zone.inverse(r.e, r.n);
        let dn = (lat - r.lat).to_radians() * meridional_radius(r.lat);
        let de =
            (lon - r.lon).to_radians() * prime_vertical_radius(r.lat) * r.lat.to_radians().cos();
        assert!(dn.abs() < 2e-4 && de.abs() < 2e-4, "{}: {dn} {de}", r.name);
    }
}

#[test]
fn utm_scale_factor_and_convergence_match_the_reference() {
    for r in REFS {
        let zone = UtmZone::of(r.lat, r.lon);
        let k = zone.scale_factor(r.lat, r.lon);
        assert!((k - r.k).abs() < 1e-7, "{}: k {k} vs {}", r.name, r.k);
        let c = zone.convergence_deg(r.lat, r.lon);
        assert!((c - r.conv).abs() < 1e-4, "{}: γ {c} vs {}", r.name, r.conv);
    }
    // 0.9996 on the central meridian.
    let z32 = UtmZone::new(32, false).unwrap();
    assert!((z32.scale_factor(48.0, 9.0) - UTM_K0).abs() < 1e-9);
}

#[test]
fn utm_is_within_a_tenth_of_a_percent_across_the_black_forest_box() {
    // The box of the Black Forest set (4.7.3): 47.5 – 49.3 N, 7.5 – 8.9 E.
    let z = UtmZone::of(48.4, 8.2);
    assert_eq!(z.label(), "32N");
    let mut worst: f64 = 0.0;
    for i in 0..=18 {
        for j in 0..=14 {
            let (lat, lon) = (47.5 + 0.1 * f64::from(i), 7.5 + 0.1 * f64::from(j));
            worst = worst.max((z.scale_factor(lat, lon) - 1.0).abs());
        }
    }
    assert!(worst < 4.1e-4, "worst scale error {worst}");
    // The local rule around the set's origin 47.92 N in Karlsruhe: the
    // cosine ratio is +2.2 %, +1.9 % against the ellipsoid.
    let local = Projection::local(47.92, 7.96);
    let k = local.scale_east_west(49.01396, 8.40442);
    assert!((k - 1.0187).abs() < 0.0005, "{k}");
}

#[test]
fn utm_round_trips_across_a_zone() {
    for zone in [
        UtmZone::new(32, false).unwrap(),
        UtmZone::new(28, false).unwrap(),
        UtmZone::new(34, true).unwrap(),
    ] {
        let cm = zone.central_meridian();
        let lats: &[f64] = if zone.south {
            &[-60.0, -33.9, -0.5]
        } else {
            &[0.5, 28.3, 47.9, 60.4, 80.0]
        };
        for &lat in lats {
            for dl in [-3.2, -1.0, 0.0, 0.7, 3.0] {
                let (e, n) = zone.forward(lat, cm + dl);
                let (la, lo) = zone.inverse(e, n);
                assert!(
                    (la - lat).abs() < 1e-10 && (lo - (cm + dl)).abs() < 1e-10,
                    "{} {lat} {dl}: {la} {lo}",
                    zone.label()
                );
            }
        }
    }
}

#[test]
fn zones_from_longitude_and_their_labels() {
    assert_eq!(UtmZone::of(47.9, 7.96).label(), "32N");
    assert_eq!(UtmZone::of(47.14, 9.52).label(), "32N");
    assert_eq!(UtmZone::of(42.5, 1.52).label(), "31N");
    assert_eq!(UtmZone::of(28.27, -16.64).label(), "28N");
    assert_eq!(UtmZone::of(-33.96, 18.4).label(), "34S");
    assert_eq!(UtmZone::of(0.0, -180.0).number, 1);
    assert_eq!(UtmZone::of(0.0, 179.99).number, 60);
    assert_eq!(UtmZone::of(0.0, 6.0).number, 32);
    assert_eq!(UtmZone::of(78.0, 15.0).number, 33);
    assert_eq!(UtmZone::parse("32N"), UtmZone::new(32, false));
    assert_eq!(UtmZone::parse("utm31n"), UtmZone::new(31, false));
    assert_eq!(UtmZone::parse("UTM 34S"), UtmZone::new(34, true));
    assert_eq!(UtmZone::parse("61N"), None);
    assert_eq!(UtmZone::parse("32"), None);
    assert_eq!(UtmZone::new(32, false).unwrap().central_meridian(), 9.0);
}

#[test]
fn utm_frames_sit_on_whole_kilometres_and_shift_exactly() {
    let a = UtmFrame::around(47.92, 7.96);
    assert_eq!(a.zone.label(), "32N");
    assert_eq!(a.easting0 % 1000.0, 0.0);
    assert_eq!(a.northing0 % 1000.0, 0.0);
    // Local metres: x east, z south, (0, 0) at the false origin.
    let p = Projection::Utm(a);
    let (lat0, lon0) = p.origin();
    let o = p.project(lat0, lon0);
    assert!(o[0].abs() < 1e-6 && o[1].abs() < 1e-6);
    let east = p.project(lat0, lon0 + 0.01);
    let north = p.project(lat0 + 0.01, lon0);
    assert!(east[0] > 700.0 && north[1] < -1000.0);
    // Another package of the zone: a pure shift of whole kilometres.
    let b = Projection::Utm(UtmFrame::around(49.0, 8.4));
    let d = p.utm_shift_to(&b).unwrap();
    assert_eq!(d[0] % 1000.0, 0.0);
    assert_eq!(d[1] % 1000.0, 0.0);
    let q = p.project(48.5, 8.2);
    let r = b.project(48.5, 8.2);
    assert!((q[0] + d[0] - r[0]).abs() < 1e-6 && (q[1] + d[1] - r[1]).abs() < 1e-6);
    // Other zones and the local rule have no shift.
    assert_eq!(p.utm_shift_to(&Projection::utm_around(42.5, 1.5)), None);
    assert_eq!(p.utm_shift_to(&Projection::local(47.92, 7.96)), None);
}

#[test]
fn projection_section_round_trips() {
    for p in [
        Projection::utm_around(47.92, 7.96),
        Projection::utm_around(-33.9, 18.4),
        Projection::local(47.15, 9.55),
    ] {
        let mut b = Vec::new();
        write_projection(&p, &mut b);
        assert_eq!(read_projection(&b).unwrap(), p);
    }
    let mut b = Vec::new();
    write_projection(&Projection::utm_around(47.92, 7.96), &mut b);
    assert!(read_projection(&b[..10]).is_err());
    let mut newer = b.clone();
    newer[0] = 2;
    assert!(
        read_projection(&newer)
            .unwrap_err()
            .contains("please update")
    );
    let mut kind = b.clone();
    kind[4] = 9;
    assert!(
        read_projection(&kind)
            .unwrap_err()
            .contains("please update")
    );
}

#[test]
fn ellipsoid_distance_is_the_local_metric() {
    // One minute of latitude at 48 N is 1853.2 m on WGS84.
    let d = ellipsoid_distance_m((48.0, 8.0), (48.0 + 1.0 / 60.0, 8.0));
    assert!((d - 1853.2).abs() < 0.2, "{d}");
    // One minute of longitude at 48 N: N·cos φ·dλ = 1243.76 m.
    let d = ellipsoid_distance_m((48.0, 8.0), (48.0, 8.0 + 1.0 / 60.0));
    assert!((d - 1243.76).abs() < 0.05, "{d}");
}
