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
