//! How large a snapshot is (spec 6.2.1 N1, *Snapshots larger than a
//! datagram*): today every snapshot carries every rider's name, bike, look
//! and build hash and the clock and weather; above the datagram limit
//! (~1,200 bytes on QUIC; quinn's on a LAN path, less on WebTransport) it
//! goes on the reliable stream (head-of-line blocking). The numbers are
//! printed for 6.2.1 (`cargo test -p ocw-server --test snapshot_sizes --
//! --nocapture`) and the baseline is asserted, to be flipped by N6 (T1).

use ocw_protocol::decode_server;
use ocw_protocol::v1::server_message::Msg as S;
use ocw_server::{GameServer, ServerConfig};
use ocw_world::Route;

/// The usual datagram payload limit of a QUIC path (bytes).
const DATAGRAM: usize = 1200;

/// The largest snapshot in 2 s of a session with `riders` riders (bots).
fn snapshot_bytes(riders: u32) -> usize {
    let mut server = GameServer::new(
        Route::test_loop(),
        ServerConfig {
            bots: riders,
            start_m: 0.0,
            real_epoch_ms: Some(1_795_000_000_000),
            ..Default::default()
        },
    );
    let mut largest = 0;
    for _ in 0..100 {
        for m in server.tick() {
            if matches!(decode_server(&m), Ok(S::Snapshot(_))) {
                largest = largest.max(m.len());
            }
        }
    }
    largest
}

#[test]
fn snapshot_sizes_by_riders() {
    let mut sizes = Vec::new();
    for n in [1, 3, 5, 10, 30] {
        let b = snapshot_bytes(n);
        eprintln!(
            "SNAPSHOT {n:>2} riders: {b:>5} bytes ({:.0} per rider) – {}",
            b as f64 / f64::from(n),
            if b <= DATAGRAM {
                "a datagram"
            } else {
                "too large: the reliable stream"
            }
        );
        sizes.push((n, b));
    }
    // Today (N1, measured 2026-11-30): ~85 – 190 bytes a rider (rider
    // info in every snapshot); ten riders fit (~900 bytes), thirty do not
    // (~2.5 kB: the reliable stream). N6 makes the compact one fit for 30.
    assert!(sizes[3].1 <= DATAGRAM, "{sizes:?}");
    assert!(sizes[4].1 > DATAGRAM, "{sizes:?}");
    assert!(sizes.windows(2).all(|w| w[1].1 > w[0].1), "{sizes:?}");
}

/// The largest message a compact client gets in 2 s of a session with
/// `riders` riders (spec 6.2.1 N6 / N7): the parts of the snapshots (each
/// a datagram) and how many parts a tick takes at most; the `RiderInfo`
/// messages (reliable, once per change) are not counted.
fn compact_bytes(riders: u32) -> (usize, usize) {
    use ocw_protocol::v1::{self, client_message::Msg as C};
    use ocw_protocol::{PROTOCOL_VERSION, client_message, encode};
    let mut server = GameServer::new(
        Route::test_loop(),
        ServerConfig {
            bots: riders,
            start_m: 0.0,
            real_epoch_ms: Some(1_795_000_000_000),
            ..Default::default()
        },
    );
    let conn = server.connect();
    server.handle(
        conn,
        &encode(&client_message(C::Hello(v1::Hello {
            protocol_version: PROTOCOL_VERSION,
            display_name: "Ada Rider".into(),
            compact_snapshots: true,
            ..Default::default()
        }))),
    );
    let (mut largest, mut parts) = (0, 0);
    for _ in 0..100 {
        // One piece for everyone is broadcast, else each client's own.
        let out = server.tick();
        let mut tick_parts = 0;
        for m in out
            .into_iter()
            .chain(server.take_directed().into_iter().map(|(_, m)| m))
        {
            if let Ok(S::Snapshot(s)) = decode_server(&m) {
                largest = largest.max(m.len());
                tick_parts += 1;
                assert!(s.parts <= 1 || s.part < s.parts);
            }
        }
        parts = parts.max(tick_parts);
    }
    (largest, parts)
}

#[test]
fn compact_snapshots_fit_a_datagram() {
    // The browser's WebTransport datagram is the smallest (Chromium
    // ~1,150 bytes less the session id).
    const WEB_DATAGRAM: usize = 1100;
    let mut rows = Vec::new();
    for n in [1, 3, 5, 10, 30, 100] {
        let (b, parts) = compact_bytes(n);
        eprintln!(
            "COMPACT {n:>3} riders: largest piece {b:>5} bytes, {parts} piece(s) a tick ({:.0} bytes a rider)",
            (b * parts) as f64 / f64::from(n + 1)
        );
        rows.push((n, b, parts));
    }
    // Every piece is a datagram, also with 100 riders (spec 6.2.1 T2:
    // never on the stream); 30 riders fit one piece but in the tick
    // that also carries the clock and the weather (T1, once a second).
    assert!(rows.iter().all(|r| r.1 <= WEB_DATAGRAM), "{rows:?}");
    assert!(rows[..4].iter().all(|r| r.2 == 1), "{rows:?}");
    assert!(rows[4].2 <= 2, "{rows:?}");
    assert!(rows[5].2 > 1, "{rows:?}");
}
