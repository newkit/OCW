//! `ocw-portrait`: renders riders' portraits headlessly (spec 9.2.1 P1,
//! P4) – the shared portrait scene of `ocw_render::portrait`, on any
//! Vulkan device, also Mesa's software one (lavapipe) on the deploy server
//! that has no GPU. No window, no input, no network beyond the accounts
//! service on the loopback interface.
//!
//! - `ocw-portrait render (--rider RIDER.json | --seed N) [--kit a,b]
//!   [--helmet-off] --out DIR [--repeat N]`: writes `<hash>-512.png`,
//!   `-128.png`, `-64.png` (the look hash of the service,
//!   `ocw_account_api::portrait::look_hash`); `--repeat` renders the same
//!   look again and fails when a pixel differs,
//! - `ocw-portrait serve --accounts http://127.0.0.1:PORT [--token-env
//!   OCW_PORTRAIT_TOKEN] [--poll-s 2]`: the worker – asks the service for
//!   the next job, renders it, hands the PNGs back; one at a time, the
//!   renderer kept between jobs,
//! - `ocw-portrait compare GOLDEN.png NEW.png`: the golden images'
//!   tolerance (at most 2 % of the pixels off by more than 8 levels).

mod seed;
mod worker;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::window::ExitCondition;
use clap::{Parser, Subcommand};
use ocw_account_api::portrait::{PortraitJob, SIZES, look_hash};
use ocw_core::RiderLook;
use ocw_render::portrait::{
    GOLDEN_LEVEL, GOLDEN_SHARE, PortraitPlugin, PortraitRequest, Portraits, decode_png, differs,
    encode_png, sizes,
};

#[derive(Parser, Debug)]
#[command(
    name = "ocw-portrait",
    version,
    about = "Open Cycling World portrait worker (spec 9.2.1)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Render one look into DIR as <hash>-512.png, -128.png and -64.png.
    Render {
        /// The rider document's `rider` object (JSON, as the apps write it).
        #[arg(
            long,
            value_name = "FILE",
            conflicts_with = "seed",
            required_unless_present = "seed"
        )]
        rider: Option<PathBuf>,
        /// A seeded varied look instead (made-up name).
        #[arg(long)]
        seed: Option<u64>,
        /// The worn kit's rider variants, comma-separated (cap-cotton,
        /// jersey-long-sleeve, helmet-tt …); with --seed added to its own.
        #[arg(long, value_delimiter = ',')]
        kit: Vec<String>,
        /// The bare head (the account's default, spec 9.2.1 Q3).
        #[arg(long)]
        helmet_off: bool,
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
        /// Render the same look this many times (timings; every rendering
        /// must give the same pixels).
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=50))]
        repeat: u32,
    },
    /// The worker: render the accounts service's jobs.
    Serve {
        /// The accounts service on the loopback interface
        /// (http://127.0.0.1:8480 on the deploy server).
        #[arg(long, value_name = "URL")]
        accounts: String,
        /// The environment variable with the worker's token.
        #[arg(long, default_value = "OCW_PORTRAIT_TOKEN")]
        token_env: String,
        /// Seconds between asks while there is nothing to do.
        #[arg(long, default_value_t = 2.0)]
        poll_s: f64,
    },
    /// Compare a rendering with its golden image (exit 1 beyond the
    /// tolerance).
    Compare { golden: PathBuf, new: PathBuf },
    /// Put a portrait on a page's light or dark backdrop (pictures of how
    /// the account page shows it; the files themselves stay transparent).
    Backdrop {
        png: PathBuf,
        out: PathBuf,
        #[arg(long)]
        dark: bool,
    },
}

/// The account page's backdrops behind the transparent portrait (light,
/// dark).
const BACKDROPS: [[u8; 3]; 2] = [[0xEC, 0xEF, 0xF3], [0x20, 0x24, 0x2C]];

/// RGBA (straight alpha) over a plain colour.
fn on_backdrop(rgba: &[u8], bg: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for p in rgba.as_chunks::<4>().0 {
        let a = u32::from(p[3]);
        for c in 0..3 {
            out.push(((u32::from(p[c]) * a + u32::from(bg[c]) * (255 - a) + 127) / 255) as u8);
        }
        out.push(255);
    }
    out
}

fn backdrop(png: &std::path::Path, out: &std::path::Path, dark: bool) -> i32 {
    let res = std::fs::read(png)
        .map_err(|e| e.to_string())
        .and_then(|b| decode_png(&b))
        .and_then(|(px, w, h)| {
            if w != h {
                return Err("not square".into());
            }
            encode_png(&on_backdrop(&px, BACKDROPS[usize::from(dark)]), w)
        })
        .and_then(|b| std::fs::write(out, b).map_err(|e| e.to_string()));
    match res {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}: {e}", png.display());
            2
        }
    }
}

/// The look of a rider document's `rider` object (the default look when it
/// is not one).
fn look_of(rider: &serde_json::Value) -> RiderLook {
    match serde_json::from_value::<ocw_client::riders::Rider>(rider.clone()) {
        Ok(r) => r.look(),
        Err(e) => {
            warn!("the rider is not one ({e}): the default look");
            RiderLook::default()
        }
    }
}

/// What the app does.
#[derive(Resource)]
enum Mode {
    Render {
        hash: String,
        look: RiderLook,
        kit: Vec<String>,
        out: PathBuf,
        repeat: u32,
        asked: bool,
        done: u32,
        last: Instant,
        first: Option<Vec<u8>>,
        failed: bool,
    },
    Serve {
        jobs: Mutex<Receiver<PortraitJob>>,
        done: Sender<worker::Rendered>,
        current: Option<(PortraitJob, Instant)>,
        next_id: u64,
    },
}

fn main() -> AppExit {
    let _ = STARTED.set(Instant::now());
    let cli = Cli::parse();
    let mode = match cli.cmd {
        Cmd::Compare { golden, new } => std::process::exit(compare(&golden, &new)),
        Cmd::Backdrop { png, out, dark } => std::process::exit(backdrop(&png, &out, dark)),
        Cmd::Render {
            rider,
            seed,
            mut kit,
            helmet_off,
            out,
            repeat,
        } => {
            let rider = match (rider, seed) {
                (Some(path), _) => {
                    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
                        eprintln!("{}: {e}", path.display());
                        std::process::exit(2)
                    });
                    serde_json::from_str::<serde_json::Value>(&text).unwrap_or_else(|e| {
                        eprintln!("{}: {e}", path.display());
                        std::process::exit(2)
                    })
                }
                (None, Some(s)) => {
                    let (r, k) = seed::rider(s);
                    kit.splice(0..0, k);
                    serde_json::to_value(&r).expect("a rider is JSON")
                }
                (None, None) => unreachable!("clap requires one"),
            };
            if helmet_off {
                kit.push(ocw_assets::rider::HELMET_OFF.to_string());
            }
            if let Err(e) = std::fs::create_dir_all(&out) {
                eprintln!("{}: {e}", out.display());
                std::process::exit(2);
            }
            Mode::Render {
                hash: look_hash(&rider, &kit),
                look: look_of(&rider),
                kit,
                out,
                repeat,
                asked: false,
                done: 0,
                last: Instant::now(),
                first: None,
                failed: false,
            }
        }
        Cmd::Serve {
            accounts,
            token_env,
            poll_s,
        } => {
            let Ok(token) = std::env::var(&token_env) else {
                eprintln!("no token: set {token_env} (the accounts service's worker token)");
                std::process::exit(2);
            };
            if token.trim().is_empty() {
                eprintln!("{token_env} is empty");
                std::process::exit(2);
            }
            let (job_tx, job_rx) = channel();
            let (done_tx, done_rx) = channel();
            let poll = Duration::from_secs_f64(poll_s.clamp(0.2, 60.0));
            std::thread::Builder::new()
                .name("ocw-portrait-http".into())
                .spawn(move || {
                    worker::run(accounts, token.trim().to_owned(), poll, job_tx, done_rx)
                })
                .expect("a thread");
            Mode::Serve {
                jobs: Mutex::new(job_rx),
                done: done_tx,
                current: None,
                next_id: 0,
            }
        }
    };
    // Serving waits between frames (idle most of the time); a single
    // rendering runs as fast as it can.
    let frame = match mode {
        Mode::Serve { .. } => Duration::from_millis(16),
        Mode::Render { .. } => Duration::from_millis(1),
    };
    App::new()
        .add_plugins(
            DefaultPlugins
                .build()
                .disable::<bevy::winit::WinitPlugin>()
                .disable::<bevy::gilrs::GilrsPlugin>()
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    close_when_requested: false,
                    ..default()
                }),
        )
        .add_plugins(ScheduleRunnerPlugin::run_loop(frame))
        .add_plugins((ocw_render::gear::GearMaterialPlugin, PortraitPlugin))
        .insert_resource(mode)
        .add_systems(Update, drive)
        .run()
}

/// The same look rendered again on the same machine: at most this share
/// of the pixels may differ (0.01 %, 26 of 512 × 512 – measured on
/// lavapipe: one edge pixel where two meshes meet at the same depth flips
/// with the draw order).
const SAME_SHARE: f32 = 0.0001;

/// When the process started (the measurement of spec 9.2.1 P1).
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// The process's peak memory and threads (Linux: `/proc/self/status`).
fn process_report() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |k: &str| {
        status
            .lines()
            .find(|l| l.starts_with(k))
            .map(|l| l[k.len()..].trim().to_owned())
            .unwrap_or_else(|| "?".into())
    };
    format!(
        "peak memory (VmHWM) {}, threads {}",
        field("VmHWM:"),
        field("Threads:")
    )
}

fn drive(
    mut mode: ResMut<Mode>,
    mut portraits: ResMut<Portraits>,
    mut exit: MessageWriter<AppExit>,
) {
    let done = portraits.take_done();
    match &mut *mode {
        Mode::Render {
            hash,
            look,
            kit,
            out,
            repeat,
            asked,
            done: n,
            last,
            first,
            failed,
        } => {
            if !*asked {
                *asked = true;
                *last = Instant::now();
                portraits.request(PortraitRequest {
                    id: 0,
                    look: *look,
                    kit: kit.clone(),
                });
            }
            for px in done {
                let ms = last.elapsed().as_millis();
                *n += 1;
                println!(
                    "portrait {hash} #{n}: {ms} ms ({} frames){}",
                    px.frames,
                    if *n == 1 {
                        ", with the pipelines' start"
                    } else {
                        ""
                    }
                );
                match first {
                    None => {
                        if let Err(e) = write_sizes(out, hash, &px.rgba) {
                            eprintln!("{e}");
                            *failed = true;
                        }
                        *first = Some(px.rgba);
                    }
                    Some(f) => {
                        let d = differs(f, &px.rgba, 0);
                        if d > 0.0 {
                            let n_px = (d * (f.len() / 4) as f32).round();
                            let max = f
                                .iter()
                                .zip(&px.rgba)
                                .map(|(a, b)| a.abs_diff(*b))
                                .max()
                                .unwrap_or(0);
                            let at: Vec<usize> = f
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .zip(px.rgba.as_chunks::<4>().0)
                                .enumerate()
                                .filter(|(_, (a, b))| a != b)
                                .map(|(i, _)| i)
                                .take(5)
                                .collect();
                            eprintln!(
                                "rendering #{n} differs from the first in {n_px} pixels (at most {max} levels; first at {at:?})"
                            );
                            // A pixel or two where two meshes meet at the
                            // same depth may flip with the draw order (the
                            // entities differ per rendering): at most
                            // SAME_SHARE of the pixels.
                            if d > SAME_SHARE {
                                *failed = true;
                            }
                        }
                    }
                }
                if *n < *repeat {
                    *last = Instant::now();
                    portraits.request(PortraitRequest {
                        id: u64::from(*n),
                        look: *look,
                        kit: kit.clone(),
                    });
                } else {
                    println!(
                        "{:.2} s since the start; {}",
                        STARTED.get().map_or(0.0, |s| s.elapsed().as_secs_f64()),
                        process_report()
                    );
                    exit.write(if *failed {
                        AppExit::error()
                    } else {
                        AppExit::Success
                    });
                }
            }
        }
        Mode::Serve {
            jobs,
            done: tx,
            current,
            next_id,
        } => {
            for px in done {
                let Some((job, started)) = current.take() else {
                    continue;
                };
                let render_ms = started.elapsed().as_millis() as u64;
                let pngs = sizes(&px.rgba);
                let encoded: Result<Vec<Vec<u8>>, String> = pngs
                    .iter()
                    .zip(SIZES)
                    .map(|(p, s)| encode_png(p, s))
                    .collect();
                match encoded {
                    Ok(v) => {
                        let pngs: [Vec<u8>; 3] = v.try_into().expect("three sizes");
                        let _ = tx.send(worker::Rendered {
                            job,
                            pngs,
                            render_ms,
                        });
                    }
                    Err(e) => error!("portrait {}: {e}", job.job),
                }
            }
            if current.is_none()
                && let Some(job) = next_job(
                    jobs.get_mut().unwrap_or_else(|e| e.into_inner()),
                    portraits.pending() == 0,
                )
            {
                *next_id += 1;
                portraits.request(PortraitRequest {
                    id: *next_id,
                    look: look_of(&job.rider),
                    kit: job.kit.clone(),
                });
                *current = Some((job, Instant::now()));
            }
        }
    }
}

/// How long an idle serving app waits for a job between two frames: with
/// no job nothing is rendered, so the loop runs at about 4 frames a second
/// instead of 60 (the render world on software Vulkan took 35 % of a core
/// for nothing), and a job that arrives ends the wait at once.
const IDLE_WAIT: Duration = Duration::from_millis(250);

/// The next job, if one is there. When the app is `idle` (no job under way
/// or waiting) this blocks up to [`IDLE_WAIT`] on the channel, which slows
/// the frame loop; while a job renders it only looks.
fn next_job(rx: &mut Receiver<PortraitJob>, idle: bool) -> Option<PortraitJob> {
    if idle {
        rx.recv_timeout(IDLE_WAIT).ok()
    } else {
        rx.try_recv().ok()
    }
}

/// Writes the three sizes as `<hash>-<size>.png`.
fn write_sizes(out: &std::path::Path, hash: &str, rgba: &[u8]) -> Result<(), String> {
    for (px, size) in sizes(rgba).iter().zip(SIZES) {
        let png = encode_png(px, size)?;
        let path = out.join(ocw_account_api::portrait::file_name(hash, size, false));
        std::fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("{}", path.display());
    }
    Ok(())
}

/// `compare`: 0 within the tolerance, 1 beyond it, 2 unreadable.
fn compare(golden: &std::path::Path, new: &std::path::Path) -> i32 {
    let read = |p: &std::path::Path| {
        std::fs::read(p)
            .map_err(|e| e.to_string())
            .and_then(|b| decode_png(&b))
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    match (read(golden), read(new)) {
        (Ok((a, aw, ah)), Ok((b, bw, bh))) => {
            if (aw, ah) != (bw, bh) {
                println!(
                    "{}: {bw} × {bh}, the golden image {aw} × {ah}",
                    new.display()
                );
                return 1;
            }
            let d = differs(&a, &b, GOLDEN_LEVEL);
            let ok = d <= GOLDEN_SHARE;
            println!(
                "{}: {:.3} % of the pixels off by more than {GOLDEN_LEVEL} levels ({})",
                new.display(),
                d * 100.0,
                if ok {
                    "within the 2 % tolerance"
                } else {
                    "BEYOND the 2 % tolerance"
                }
            );
            i32::from(!ok)
        }
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("{e}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line() {
        let c = Cli::try_parse_from([
            "ocw-portrait",
            "render",
            "--seed",
            "3",
            "--out",
            "d",
            "--kit",
            "cap-cotton,helmet-tt",
        ])
        .unwrap();
        match c.cmd {
            Cmd::Render { seed, kit, .. } => {
                assert_eq!(seed, Some(3));
                assert_eq!(kit, vec!["cap-cotton", "helmet-tt"]);
            }
            _ => panic!(),
        }
        assert!(Cli::try_parse_from(["ocw-portrait", "render", "--out", "d"]).is_err());
        assert!(
            Cli::try_parse_from([
                "ocw-portrait",
                "render",
                "--seed",
                "1",
                "--rider",
                "r.json",
                "--out",
                "d"
            ])
            .is_err()
        );
        let c = Cli::try_parse_from([
            "ocw-portrait",
            "serve",
            "--accounts",
            "http://127.0.0.1:8480",
        ])
        .unwrap();
        assert!(
            matches!(c.cmd, Cmd::Serve { ref token_env, poll_s, .. } if token_env == "OCW_PORTRAIT_TOKEN" && poll_s == 2.0)
        );
    }

    #[test]
    fn backdrops() {
        let px = [10, 20, 30, 255, 200, 200, 200, 0, 255, 0, 0, 128];
        let out = on_backdrop(&px, [0, 0, 255]);
        assert_eq!(out, vec![10, 20, 30, 255, 0, 0, 255, 255, 128, 0, 127, 255]);
    }

    #[test]
    fn a_job_look_or_the_default() {
        let (r, _) = seed::rider(5);
        assert_eq!(look_of(&serde_json::to_value(&r).unwrap()), r.look());
        assert_eq!(look_of(&serde_json::json!([1])), RiderLook::default());
        // An app's document with keys this worker does not know.
        let mut v = serde_json::to_value(&r).unwrap();
        v["a_newer_key"] = serde_json::json!(1);
        assert_eq!(look_of(&v), r.look());
    }

    fn test_job(id: &str) -> PortraitJob {
        PortraitJob {
            job: id.into(),
            hash: "0123456789abcdef".into(),
            rider: serde_json::json!({"name": "Ada Rider"}),
            kit: vec![],
        }
    }

    /// An idle serving app runs few frames (no busy 60 Hz loop), and a job
    /// that arrives is taken up at once and runs at full speed.
    #[test]
    fn an_idle_serve_app_runs_few_frames_and_takes_a_job() {
        #[derive(Resource, Default)]
        struct Frames(u32);
        let (job_tx, job_rx) = channel();
        let (done_tx, _done_rx) = channel();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Portraits>()
            .init_resource::<Frames>()
            .insert_resource(Mode::Serve {
                jobs: Mutex::new(job_rx),
                done: done_tx,
                current: None,
                next_id: 0,
            })
            .add_systems(Update, (drive, |mut f: ResMut<Frames>| f.0 += 1));
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(1) {
            app.update();
        }
        let idle_frames = app.world().resource::<Frames>().0;
        assert!(
            idle_frames <= 6,
            "{idle_frames} frames in an idle second (60 before the fix)"
        );
        // A job arriving wakes the wait and is queued by the next frame.
        job_tx.send(test_job("p1")).unwrap();
        let t = Instant::now();
        app.update();
        assert!(t.elapsed() < Duration::from_millis(100));
        assert_eq!(app.world().resource::<Portraits>().pending(), 1);
        // With a job under way the frames are not slowed.
        let t = Instant::now();
        for _ in 0..20 {
            app.update();
        }
        assert!(
            t.elapsed() < Duration::from_millis(500),
            "{:?}",
            t.elapsed()
        );
    }
}
