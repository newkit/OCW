//! The browser app's ride session without Bevy (spec §14 Phase 10, B1 /
//! B3 / B4): the shared client loop ([`ClientCore`]), the devices
//! ([`WebDevices`]: Web Bluetooth trainers and sensors, SIM / ERG, workouts)
//! and the virtual trainer ([`FrameVirtualTrainer`], while no trainer or
//! power meter is connected) with either the local server on the frame
//! loop ([`FrameServer`]) or a remote game server over WebTransport
//! ([`RemoteLink`]: the wire's [`ClientLink`] state machine with a
//! [`Transport`] that moves its bytes – the browser's WebTransport, or a
//! fake in the tests). Wasm has no threads, so where the desktop runs the
//! server and the trainer on their own threads, [`WebSession::frame`]
//! advances both by the frame time. The Bevy glue (`crate::plugin`) only
//! calls it; the whole loop is unit-tested natively.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use ocw_client::client::{ClientCore, Notice};
use ocw_client::input::{KeyThrottle, ThrottleKeys};
use ocw_core::{RiderLook, RiderProfile};
use ocw_devices::{DeviceCommand, FrameVirtualTrainer};
use ocw_protocol::decode_server;
use ocw_protocol::v1::server_message::Msg as S;
use ocw_server::Course;
use ocw_server::local::FrameServer;
use ocw_server::timing::SnapshotTiming;
use ocw_server::wire::{ClientLink, LinkStatus, server_unreliable};
use ocw_world::Route;

use crate::devices::WebDevices;

/// Power of the virtual trainer at the start (W).
pub const DEFAULT_POWER_W: f64 = 200.0;
/// The virtual power stays within this range (W).
pub const MAX_POWER_W: f64 = 1500.0;
/// Test riders on the browser's local server.
pub const DEFAULT_BOTS: u32 = 5;

/// A remote game server (spec §14 Phase 10 B3; page options `server`,
/// `cert-hash`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteOptions {
    /// The WebTransport URL (`https://HOST:PORT/ocw/1`).
    pub url: String,
    /// SHA-256 hashes of the certificates to accept without a CA (the
    /// server's self-signed one, `serverCertificateHashes`); empty: the
    /// browser checks the certificate as for any https site.
    pub cert_hashes: Vec<[u8; 32]>,
}

/// What the session needs to start.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub route: Route,
    pub name: String,
    pub bots: u32,
    /// The bots' power range (`bots.power_*`).
    pub bot_power: ocw_server::botpower::BotPower,
    pub start_m: f64,
    pub power_w: f64,
    /// A world package streamed over HTTP (spec §14 Phase 10 B2): the
    /// session starts once its base and first tiles are there.
    pub world: Option<crate::world::WorldOptions>,
    /// Ride on a remote game server instead of the local one (B3).
    pub remote: Option<RemoteOptions>,
    /// The room of that server (spec 6.2 *Rooms*, page option `room`; a
    /// join link's `room=`): none, its room `main`.
    pub room: Option<String>,
    /// FTP for workouts (W; page option `ftp`, B4).
    pub ftp_w: f64,
    /// Record the ride for the FIT download (every ride, spec 3.2.4a; B6).
    pub record: bool,
    /// Autodrive at the start (setting `controls.autodrive`, B6).
    pub autodrive: bool,
    /// The exit of a roundabout with no key pressed (setting
    /// `ride.roundabout_exit`, spec 2.2.1).
    pub roundabout_exit: ocw_world::network::ring::RingExit,
    /// The quality preset for this visit (page option `quality`, B7: a
    /// temporary `display.quality`, not saved).
    pub quality: Option<String>,
    /// The level in an immersive session whatever `quality` and the
    /// headset say (page option `xrquality`, spec 14I *The headset level*:
    /// for comparisons, e.g. `xrquality=low` against the `headset` level).
    pub xr_quality: Option<ocw_render::quality::QualityLevel>,
    /// The app's reports in the page's log every 2 s (`?reports=1`; else
    /// seldom, `crate::reports`).
    pub reports: bool,
    /// Touch steering for this visit (page option `touch=auto|on|off`,
    /// spec §3.2.3: a temporary `controls.touch_steer`).
    pub touch: Option<String>,
    /// The world's memory for this visit (page option `memory`; `None`:
    /// by the device, `crate::memory`).
    pub memory: Option<crate::memory::MemoryMode>,
    /// The material library's textures (the page configuration's folder,
    /// the page option `materials`; `crate::materials`).
    pub materials: crate::materials::MaterialsOptions,
    /// The memory guard's budget in MB (page option `guard-mb`, for tests;
    /// `None`: the memory mode's).
    pub guard_mb: Option<u64>,
    /// The signed-in rider's access token for a remote ride's hello (spec
    /// §9.1; this tab's, from the account's sign-in).
    pub access_token: Option<String>,
    /// Why voice is off on this page (the page configuration, B8a: the
    /// preview has no voice server); `None`: the page's voice shim.
    pub voice_off: Option<String>,
    /// Who reads the WebTransport connections (page option `net-worker`,
    /// 10G *B3 worker*): the network worker where it can.
    pub net_reader: crate::netconn::ReaderMode,
    /// The address's bisect switches (spec 14 Phase 10, 10G *Bisecting a
    /// phone's crash*: `nosee=1`, `ios=safe`, …).
    pub bisect: crate::bisect::Bisect,
    /// `vrprofile=`, `noplants=` … (14I *Profiling*).
    pub profile: ocw_client::profile::Options,
    /// `gputimes=1`: the recorder also takes the GPU's time per pass (a
    /// perf run; spec 11.4.2 *GPU pass times*).
    pub gpu_times: bool,
    /// The join info the page rides together by (`together=1`, spec 11.5)
    /// and the world and route it named: a rejoin fetches it again (spec
    /// 6.2 *Rejoin*).
    pub join_info: Option<(String, ocw_client::reconnect::InfoWorld)>,
    /// `?pick=LAT,LON`: where the rider starts in the shared ride (degrees;
    /// spec 4.7.5 *A start picked in a room*).
    pub start_at: Option<(f64, f64)>,
    /// A deep link from the account page (spec 9.2.1 P6, `open=workshop`
    /// / `open=mirror`): the workshop opens signed in, no world is loaded.
    pub open: Option<crate::deep_link::Open>,
    /// `return=` as written (checked at the start against the page's and
    /// the accounts server's origins, [`crate::deep_link::resolve_return`]).
    pub return_to: Option<String>,
    /// The page shows its loading screen first: the ride begins when that
    /// goes (spec 3.2.8 stage 10).
    pub waits: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            // The desktop's default test route (`--route hills`).
            route: Route::test_hills(),
            name: "Rider".into(),
            bots: DEFAULT_BOTS,
            bot_power: Default::default(),
            start_m: 0.0,
            power_w: DEFAULT_POWER_W,
            world: None,
            remote: None,
            room: None,
            ftp_w: ocw_client::workout::DEFAULT_FTP_W,
            record: true,
            autodrive: true,
            roundabout_exit: Default::default(),
            quality: None,
            xr_quality: None,
            reports: false,
            touch: None,
            memory: None,
            materials: Default::default(),
            guard_mb: None,
            access_token: None,
            voice_off: None,
            net_reader: Default::default(),
            bisect: Default::default(),
            profile: Default::default(),
            gpu_times: false,
            join_info: None,
            start_at: None,
            open: None,
            return_to: None,
            waits: false,
        }
    }
}

/// Moves a [`ClientLink`]'s bytes: sends what it has to send and hands it
/// what arrived (the browser's WebTransport calls back on its own; the
/// test fake does both in `pump`).
pub trait Transport: Send + Sync {
    /// Sends the link's outgoing bytes (once per frame, and after the
    /// frame's messages).
    fn pump(&mut self, link: &Arc<Mutex<ClientLink>>, now_s: f64);
    /// Closes the connection ("client quit").
    fn close(&mut self) {}
    /// The link's clock now (the clock the messages are stamped with; the
    /// browser's is the wall clock, the test fake's the game time `now_s`).
    fn clock_s(&self, now_s: f64) -> f64 {
        now_s
    }
    /// Who reads the messages ("worker", "main thread"; empty: not known
    /// yet, or no such thing).
    fn reader(&self) -> &'static str {
        ""
    }
}

/// The link to a remote server and what it measured.
pub struct RemoteLink {
    pub url: String,
    pub link: Arc<Mutex<ClientLink>>,
    pub transport: Box<dyn Transport>,
    /// Snapshot interval, jitter and age (the same measurement as
    /// `ocw-bot`'s, for the comparison with native QUIC).
    pub timing: SnapshotTiming,
    /// Display names of the other riders seen in snapshots.
    pub others_seen: BTreeSet<String>,
    /// The riders' names from `RiderInfo` (compact snapshots, spec 6.2.1
    /// T1).
    info_names: std::collections::BTreeMap<u32, String>,
    /// Most riders in one snapshot (the own rider included).
    pub max_riders: usize,
    /// The highest sample sequence number the server applied (its own
    /// rider's `last_input_seq`): the server got the inputs.
    pub acked_seq: u32,
    /// How smoothly the riders move as drawn (v5.40's measure; 10G *B3
    /// worker*).
    pub motion: ocw_client::motion::MotionMeter,
}

/// Where a fetched join info lands (the browser's `fetch`, a test's fake).
pub type InfoSlot = Arc<Mutex<Option<Result<String, String>>>>;
/// Makes a transport for a server's options (a rejoin's new connection).
pub type MakeLink = Arc<dyn Fn(&RemoteOptions) -> Box<dyn Transport> + Send + Sync>;
/// Starts fetching a join info URL into the slot.
pub type FetchInfo = Arc<dyn Fn(&str, InfoSlot) + Send + Sync>;

/// The rejoin after a lost connection in the browser (spec 6.2 *Rejoin*;
/// the state machine is `ocw_client::reconnect`, the same as the
/// desktop's): the ride goes on offline, tries follow with backoff, each
/// with the join info fetched again where the page rode together by one.
#[derive(Default)]
pub struct WebRejoin {
    pub flow: ocw_client::reconnect::Reconnector,
    /// The server's options for the next try.
    pub options: Option<RemoteOptions>,
    /// The join info URL and the world it named at the start.
    pub info: Option<(String, ocw_client::reconnect::InfoWorld)>,
    /// Makes the new connections; without it a lost link stays lost (the
    /// old behaviour: "Disconnected: …").
    pub make: Option<MakeLink>,
    /// Fetches the join info (the browser's `fetch`).
    pub fetch: Option<FetchInfo>,
    pending: Option<InfoSlot>,
    /// Lost (`true`) and back (`false`) with their game time: the FIT
    /// recording's markers.
    pub marks: Vec<(bool, f64)>,
    /// The game time of the last frame (the HUD line's clock).
    now_s: f64,
}

/// The server the session rides on.
pub enum ServerLink {
    Local(Box<FrameServer>),
    Remote(Box<RemoteLink>),
}

/// Server, client and trainer of one ride in the browser.
pub struct WebSession {
    pub server: ServerLink,
    pub client: ClientCore,
    pub trainer: FrameVirtualTrainer,
    /// Web Bluetooth devices, SIM / ERG control and workouts (B4).
    pub devices: WebDevices,
    /// Server ticks run so far (for the start-up log and the tests; local
    /// server only).
    pub ticks: u64,
    /// The game time of the last prediction step (`Time<Fixed>`; 10G *B3
    /// worker*: how many steps were taken since a stamped message came).
    pub step_s: Option<f64>,
    /// The rejoin after a lost connection (spec 6.2 *Rejoin*).
    pub rejoin: WebRejoin,
    /// The virtual trainer holds its power (the start cover: the rider
    /// waits until the frames have settled, `ocw_ui::start_cover`).
    pub hold_trainer: bool,
    /// The remote server refused the join (before a Welcome: the name is
    /// taken, the server is full, another world): why. The link is closed
    /// then and the loading screen says it – before, the page kept sending
    /// and the server answered "send Hello first" four times a second
    /// under a start cover that never went (2026-12-21, a test rider whose
    /// name was still held by its last run).
    pub refused: Option<String>,
}

impl WebSession {
    /// Starts the session on its test route: the local server (the hello
    /// is sent at once), or – with `remote` – the connection to the remote
    /// server through `transport`.
    pub fn new(config: SessionConfig, transport: Option<Box<dyn Transport>>) -> Self {
        let client = ClientCore::new(
            config.route.clone(),
            config.name.clone(),
            RiderProfile::new_rider(),
        )
        .with_look(RiderLook::anonymous());
        Self::start(config.route.clone().into(), client, &config, transport)
    }

    /// A session on any course (a route, or a ride on a world package's
    /// road graph) with its client: local, or remote when the config has a
    /// server and a transport is given.
    pub fn start(
        course: Course,
        client: ClientCore,
        config: &SessionConfig,
        transport: Option<Box<dyn Transport>>,
    ) -> Self {
        let mut client = client;
        // Road traffic is desktop only (spec 14 Phase 18 Q9 (b)): a
        // server that sends vehicles anyway is ignored here.
        client.set_road_vehicles_shown(false);
        client.set_roundabout_exit(config.roundabout_exit);
        if config.waits {
            client.wait_at_start();
        }
        if let Some(remote) = &config.remote {
            client.set_access_token(config.access_token.clone());
            client.set_room(config.room.clone());
            client.set_start_at(config.start_at);
            // Voice choices by name are remembered per server (§7.1.7 Q9).
            client.set_server_scope(&remote.url);
        }
        let session = match (&config.remote, transport) {
            (Some(remote), Some(t)) => Self::remote(
                client,
                remote.url.clone(),
                Arc::default(),
                t,
                config.power_w,
            ),
            _ => Self::ride_with(
                course,
                client,
                (config.bots, config.bot_power),
                config.start_m,
                config.power_w,
            ),
        };
        let mut session = session.with_ftp(config.ftp_w);
        if !config.autodrive {
            session.client.set_autodrive(false);
        }
        if session.is_remote() {
            session.rejoin.options = config.remote.clone();
            session.rejoin.info = config.join_info.clone();
        }
        session
    }

    /// FTP for workouts (W).
    pub fn with_ftp(mut self, ftp_w: f64) -> Self {
        self.devices.ftp_w = ftp_w;
        self
    }

    /// A session on the local server.
    pub fn ride(course: Course, client: ClientCore, bots: u32, start_m: f64, power_w: f64) -> Self {
        Self::ride_with(course, client, (bots, Default::default()), start_m, power_w)
    }

    /// [`WebSession::ride`] with the bots' power range.
    pub fn ride_with(
        course: Course,
        client: ClientCore,
        (bots, bot_power): (u32, ocw_server::botpower::BotPower),
        start_m: f64,
        power_w: f64,
    ) -> Self {
        let mut server = FrameServer::with_config(
            course,
            ocw_server::ServerConfig {
                bot_power,
                ..ocw_server::local::local_config(bots, start_m)
            },
        );
        server.send(&client.hello());
        let devices = WebDevices::new(
            client.effective_profile(),
            ocw_client::workout::DEFAULT_FTP_W,
        );
        Self {
            server: ServerLink::Local(Box::new(server)),
            client,
            trainer: FrameVirtualTrainer::new(power_w),
            devices,
            ticks: 0,
            step_s: None,
            rejoin: WebRejoin::default(),
            hold_trainer: false,
            refused: None,
        }
    }

    /// A session on a remote server: the hello waits in `link` until the
    /// transport is up.
    pub fn remote(
        client: ClientCore,
        url: String,
        link: Arc<Mutex<ClientLink>>,
        transport: Box<dyn Transport>,
        power_w: f64,
    ) -> Self {
        link.lock().expect("not poisoned").send(client.hello());
        let devices = WebDevices::new(
            client.effective_profile(),
            ocw_client::workout::DEFAULT_FTP_W,
        );
        Self {
            server: ServerLink::Remote(Box::new(RemoteLink {
                url,
                link,
                transport,
                timing: SnapshotTiming::default(),
                others_seen: BTreeSet::new(),
                info_names: Default::default(),
                max_riders: 0,
                acked_seq: 0,
                motion: Default::default(),
            })),
            client,
            trainer: FrameVirtualTrainer::new(power_w),
            devices,
            ticks: 0,
            step_s: None,
            rejoin: WebRejoin::default(),
            hold_trainer: false,
            refused: None,
        }
    }

    /// A refusal of the join (a `Reject` before the Welcome) ends the
    /// remote session: kept in `refused`, the link closed without a rejoin
    /// (joining again would be refused the same way).
    fn note_refusal(&mut self, notices: &[Notice]) {
        // The first join only: a rejoin's tries judge their refusals
        // themselves (a name still held by the lost link: try again).
        let first_join = matches!(
            self.rejoin.flow.phase(),
            ocw_client::reconnect::Phase::Online
        );
        if self.refused.is_some()
            || !self.is_remote()
            || self.client.rider_id().is_some()
            || !first_join
        {
            return;
        }
        let Some(reason) = notices.iter().find_map(|n| match n {
            Notice::Rejected(r) => Some(r.clone()),
            _ => None,
        }) else {
            return;
        };
        self.refused = Some(reason);
        self.close();
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.server, ServerLink::Remote(_))
    }

    pub fn remote_link(&self) -> Option<&RemoteLink> {
        match &self.server {
            ServerLink::Remote(r) => Some(r),
            ServerLink::Local(_) => None,
        }
    }

    /// One frame of `dt_s` seconds, at game time `now_s` (after the
    /// frame's time step): the devices' samples (or the virtual trainer's)
    /// go to the server, SIM / ERG commands to the devices, the server
    /// runs its due ticks (local) or the transport moves the bytes
    /// (remote), and the server's messages go to the client. Returns the
    /// notices for the console.
    pub fn frame(&mut self, dt_s: f64, now_s: f64) -> Vec<Notice> {
        for sample in self.devices.poll(&mut self.client) {
            self.send(&sample);
        }
        // The virtual trainer runs on (its set power is kept) but gives the
        // power only while no trainer or power meter is connected.
        if let Some(event) = self.trainer.advance(dt_s)
            && self.devices.uses_virtual()
        {
            // The start cover holds the ride: the virtual trainer reports
            // 0 W (the server runs on – the join, the rider and the others
            // come in under the cover, their pipelines compile there).
            let event = match event {
                ocw_devices::DeviceEvent::Power {
                    timestamp,
                    cadence_rpm,
                    ..
                } if self.hold_trainer => ocw_devices::DeviceEvent::Power {
                    watts: 0.0,
                    cadence_rpm: cadence_rpm.map(|_| 0.0),
                    timestamp,
                },
                e => e,
            };
            self.client.set_virtual_device(true);
            if let Some(sample) = self.client.on_device_event(event) {
                self.send(&sample);
            }
        }
        if let Some(cmd) = self.devices.control(dt_s, now_s, &self.client) {
            // ERG: the virtual trainer reports the target, as on the desktop.
            self.trainer.command(cmd);
        }
        match &mut self.server {
            ServerLink::Local(s) => self.ticks += u64::from(s.advance(dt_s)),
            ServerLink::Remote(r) => r.transport.pump(&r.link, now_s),
        }
        let mut notices = self.receive(now_s);
        self.note_refusal(&notices);
        self.drive_rejoin(now_s, &mut notices);
        notices
    }

    /// The rejoin's step at `now_s` (see [`WebRejoin`]); its console lines
    /// join the frame's notices.
    fn drive_rejoin(&mut self, now_s: f64, notices: &mut Vec<Notice>) {
        use ocw_client::reconnect::Phase;
        self.rejoin.now_s = now_s;
        let Some(status) = self.link_status() else {
            return;
        };
        match self.rejoin.flow.phase().clone() {
            Phase::Online => {
                if let LinkStatus::Closed(reason) = status
                    && self.rejoin.make.is_some()
                    && self.rejoin.options.is_some()
                    && self.rejoin.flow.on_lost(&reason, now_s)
                {
                    self.client.on_link_lost();
                    self.rejoin.marks.push((true, now_s));
                    notices.push(Notice::CommandResult(format!(
                        "game server: connection lost: {reason} - reconnecting (riding on offline)"
                    )));
                }
            }
            Phase::Waiting { .. } => {
                if self.rejoin.flow.due(now_s).is_some() {
                    match (&self.rejoin.info, &self.rejoin.fetch) {
                        (Some((url, _)), Some(fetch)) => {
                            let slot = InfoSlot::default();
                            fetch(url, slot.clone());
                            self.rejoin.pending = Some(slot);
                        }
                        _ => {
                            if let Err(e) = self.rejoin_connect() {
                                self.rejoin.flow.on_try_failed(&e, now_s);
                            }
                        }
                    }
                }
            }
            Phase::Trying { .. } => self.rejoin_trying(status, now_s, notices),
            Phase::Stopped { .. } => {}
        }
    }

    /// The try under way: the join info, the answer, the link's end.
    fn rejoin_trying(&mut self, status: LinkStatus, now_s: f64, notices: &mut Vec<Notice>) {
        use ocw_client::reconnect::{self, Verdict};
        let joined = notices.iter().any(|n| matches!(n, Notice::Joined { .. }));
        let rejected = notices.iter().find_map(|n| match n {
            Notice::Rejected(r) => Some(r.clone()),
            _ => None,
        });
        if let Some(slot) = self.rejoin.pending.clone() {
            let got = slot.lock().expect("not poisoned").take();
            let Some(got) = got else {
                if self.rejoin.flow.timed_out(now_s) {
                    self.rejoin.pending = None;
                    self.rejoin
                        .flow
                        .on_try_failed("the join info did not come", now_s);
                }
                return;
            };
            self.rejoin.pending = None;
            let info = got.and_then(|t| ocw_client::public::JoinInfo::parse(&t));
            let info = match info {
                Ok(i) => i,
                Err(e) => {
                    self.rejoin.flow.on_try_failed(&e, now_s);
                    return;
                }
            };
            let joined_world = self.rejoin.info.as_ref().map(|(_, w)| w.clone());
            if let Some(why) = joined_world.and_then(|w| reconnect::world_changed(&w, &info)) {
                self.rejoin.flow.stop(&why);
                notices.push(Notice::CommandResult(format!(
                    "game server: Disconnected: {why}"
                )));
                return;
            }
            let url = match info.webtransport.as_deref().map(crate::server_url) {
                Some(Ok(url)) => url,
                Some(Err(e)) => {
                    self.rejoin.flow.on_try_failed(&e, now_s);
                    return;
                }
                None => {
                    self.rejoin
                        .flow
                        .on_try_failed("no WebTransport in the join info", now_s);
                    return;
                }
            };
            let cert_hashes = info
                .cert_hashes
                .iter()
                .filter_map(|h| ocw_world::manifest::Hex::<32>::parse(h).ok())
                .map(|h| h.0)
                .collect();
            self.rejoin.options = Some(RemoteOptions { url, cert_hashes });
            if let Err(e) = self.rejoin_connect() {
                self.rejoin.flow.on_try_failed(&e, now_s);
            }
            return;
        }
        if joined {
            let resumed = self.client.resumed();
            if let Some(gap) = self.rejoin.flow.on_rejoined(resumed, now_s) {
                self.rejoin.marks.push((false, now_s));
                let server = self
                    .remote_link()
                    .map(|r| r.url.clone())
                    .unwrap_or_default();
                notices.push(Notice::CommandResult(reconnect::rejoined_console(
                    &server, resumed, gap,
                )));
            }
            return;
        }
        if let Some(reason) = rejected {
            self.close_try();
            match reconnect::verdict(&reason) {
                Verdict::Retry => self
                    .rejoin
                    .flow
                    .on_try_failed(&format!("refused: {reason}"), now_s),
                Verdict::Stop(why) => {
                    self.rejoin.flow.stop(&why);
                    notices.push(Notice::CommandResult(format!(
                        "game server: Disconnected: {why}"
                    )));
                }
            }
            return;
        }
        if let LinkStatus::Closed(reason) = status {
            if reconnect::is_certificate_error(&reason) && self.rejoin.info.is_none() {
                let why = format!(
                    "the server's certificate changed ({reason}): join it again with its new link"
                );
                self.rejoin.flow.stop(&why);
                notices.push(Notice::CommandResult(format!(
                    "game server: Disconnected: {why}"
                )));
            } else {
                self.rejoin.flow.on_try_failed(&reason, now_s);
            }
            return;
        }
        if self.rejoin.flow.timed_out(now_s) {
            self.close_try();
            self.rejoin.flow.on_try_failed(
                &format!(
                    "no answer from the server within {:.0} s",
                    reconnect::TRY_TIMEOUT_S
                ),
                now_s,
            );
        }
    }

    /// A rejoin's new connection: a new link (its hello first, with the
    /// rejoin token) and transport in place of the lost ones.
    fn rejoin_connect(&mut self) -> Result<(), String> {
        let options = self.rejoin.options.clone().ok_or("no server to rejoin")?;
        let make = self.rejoin.make.clone().ok_or("no transport")?;
        let link: Arc<Mutex<ClientLink>> = Arc::default();
        link.lock().expect("not poisoned").send(self.client.hello());
        let transport = make(&options);
        if let ServerLink::Remote(r) = &mut self.server {
            // A lost link's connection is gone already (closing it would
            // only end the server's side, which a rejoin takes over).
            if !r.link.lock().expect("not poisoned").is_closed() {
                r.transport.close();
            }
            r.link = link;
            r.transport = transport;
            r.url = options.url;
        }
        Ok(())
    }

    /// Ends the try's connection (it must not join after a refusal).
    fn close_try(&mut self) {
        if let ServerLink::Remote(r) = &mut self.server {
            r.transport.close();
            r.link
                .lock()
                .expect("not poisoned")
                .on_closed("closed by the rejoin");
        }
    }

    /// `net.reconnect stop|now|status` (spec 6.2 *Rejoin*).
    pub fn reconnect_command(&mut self, what: &str) -> Result<String, String> {
        let now = self.rejoin.now_s;
        match what {
            "stop" => {
                if !self.rejoin.flow.active() {
                    return Err("not reconnecting".into());
                }
                if matches!(
                    self.rejoin.flow.phase(),
                    ocw_client::reconnect::Phase::Trying { .. }
                ) {
                    self.close_try();
                }
                self.rejoin.pending = None;
                self.rejoin
                    .flow
                    .stop("you stopped reconnecting (reload the page to ride with others again)");
                Ok("stopped reconnecting: riding on alone (offline)".into())
            }
            "now" => {
                if !self.rejoin.flow.offline() {
                    return Err("connected: nothing to reconnect".into());
                }
                self.rejoin.flow.try_now(now);
                Ok("reconnecting now".into())
            }
            _ => Ok(self.rejoin.flow.status_line(now)),
        }
    }

    /// Sends what is waiting (the frame's steering and commands) without
    /// waiting for the next frame (remote only).
    pub fn flush(&mut self, now_s: f64) {
        if let ServerLink::Remote(r) = &mut self.server {
            r.transport.pump(&r.link, now_s);
        }
    }

    /// Sends a client message (steering, turns, events, dev commands).
    pub fn send(&mut self, bytes: &[u8]) {
        match &mut self.server {
            ServerLink::Local(s) => s.send(bytes),
            ServerLink::Remote(r) => r.link.lock().expect("not poisoned").send(bytes.to_vec()),
        }
    }

    /// Hands the server's messages to the client (also the immediate
    /// replies to [`send`](Self::send)).
    pub fn receive(&mut self, now_s: f64) -> Vec<Notice> {
        let messages = match &mut self.server {
            ServerLink::Local(s) => s.drain(),
            ServerLink::Remote(r) => {
                let (timed, rtt) = {
                    let mut l = r.link.lock().expect("not poisoned");
                    (l.receive_timed(), l.rtt_s())
                };
                if let Some(rtt) = rtt {
                    // The prediction extrapolates snapshots by half the round trip.
                    self.client.set_snapshot_age(rtt / 2.0);
                }
                let own = self.client.rider_id().map(|r| r.0);
                // Timed when the transport got them (the browser's link
                // clock is the wall clock: interval, jitter and age).
                for (at, m) in &timed {
                    r.observe(m, *at, own);
                }
                // The client takes each message at its arrival on the game
                // clock: as long before this frame as it came before the
                // link's now (the network worker's stamps, 10G *B3 worker*).
                let link_now = r.transport.clock_s(now_s);
                let mut notices = Vec::new();
                for (at, m) in timed {
                    let before = self.client.stats().snapshots;
                    let arrived = now_s - (link_now - at).clamp(0.0, 1.0);
                    let step_s = self.step_s.unwrap_or(now_s);
                    if let Some(n) = self.client.on_server_message_at(&m, now_s, arrived, step_s) {
                        notices.push(n);
                    }
                    if self.client.stats().snapshots > before {
                        r.motion.snapshot(now_s, self.client.prediction_error());
                    }
                }
                return notices;
            }
        };
        messages
            .iter()
            .filter_map(|bytes| self.client.on_server_message(bytes, now_s))
            .collect()
    }

    /// One drawn frame at game time `now_s` (`alpha`: the fixed step's
    /// overstep) into the motion measure (remote rides only).
    pub fn observe_motion(&mut self, now_s: f64, alpha: f64) {
        let ServerLink::Remote(r) = &mut self.server else {
            return;
        };
        let track = self.client.track();
        let own = self.client.rider_id();
        let at = |v: &ocw_render::RiderView| {
            let p = track
                .sample(v.state.distance)
                .offset_position(v.state.lateral_offset);
            [p[0], p[1], p[2]]
        };
        let views = self.client.view(now_s, alpha);
        let own_pos = views.iter().find(|v| Some(v.id) == own).map(at);
        let others: Vec<_> = views
            .iter()
            .filter(|v| Some(v.id) != own)
            .map(|v| (v.id, at(v)))
            .collect();
        // On the wall clock: a long frame's dropped time is no surge of
        // the riders (6.2.1 N12).
        r.motion
            .frame(now_s + self.client.dropped_total_s(), own_pos, &others);
    }

    /// The remote link's state (`None`: the local server).
    pub fn link_status(&self) -> Option<LinkStatus> {
        self.remote_link()
            .map(|r| r.link.lock().expect("not poisoned").status().clone())
    }

    /// A line for the HUD while the remote link is not up (as on the
    /// desktop): connecting, or why it ended.
    pub fn link_notice(&self) -> Option<String> {
        // Rejoining (spec 6.2 *Rejoin*): its line instead.
        if self.is_remote()
            && let Some(line) = self.rejoin.flow.notice(self.rejoin.now_s)
        {
            return Some(line);
        }
        match self.link_status()? {
            LinkStatus::Connecting => Some("Connecting to the server …".into()),
            LinkStatus::Connected { .. } => None,
            LinkStatus::Closed(reason) => Some(format!("Disconnected: {reason}")),
        }
    }

    /// Closes the remote connection (leaving: no rejoin follows).
    pub fn close(&mut self) {
        self.rejoin.options = None;
        self.rejoin.pending = None;
        if let ServerLink::Remote(r) = &mut self.server {
            r.transport.close();
            r.link
                .lock()
                .expect("not poisoned")
                .on_closed("connection closed");
        }
    }

    /// The power the rider rides on now (W): the last power sent to the
    /// server – 0 while the start cover holds the ride (`hold_trainer`),
    /// a trainer's or power meter's reading when one gives it, else the
    /// virtual trainer's set power. The 2 s ride lines log this one: before
    /// v10.16 they logged the set power, so a held ride read "speed 0.0 at
    /// 200 W" (spec 14 Phase 10, 10G *Draws by kind*).
    pub fn ridden_power_w(&self) -> f64 {
        self.client.power_w()
    }

    /// The virtual trainer's set power (W).
    pub fn power_w(&self) -> f64 {
        self.trainer.set_power_w()
    }

    /// Sets the virtual trainer's power (W, clamped to 0 … [`MAX_POWER_W`]);
    /// the next sample (≤ 0.25 s) carries it.
    pub fn set_power(&mut self, watts: f64) -> f64 {
        let w = watts.clamp(0.0, MAX_POWER_W);
        self.trainer.command(DeviceCommand::SetVirtualPower(w));
        w
    }

    /// Applies the power keys of a frame ([`KeyThrottle`], the desktop's
    /// rules, spec 3.2 *Power source and the power keys*): ↑ / ↓ step the
    /// keyboard power up and down (0 – 1000 W, added to a trainer's or
    /// the virtual trainer's; ↓ never brakes, with no keyboard power left
    /// it lowers the virtual trainer's power to 0 W).
    pub fn throttle(&mut self, key: &mut KeyThrottle, keys: ThrottleKeys, dt_s: f64, now_s: f64) {
        let out = key.update(&mut self.client, keys, dt_s, now_s);
        self.throttled(out);
    }

    /// [`Self::throttle`] while flying as a unicorn (spec 3.2 *The rider's
    /// watts in flight*).
    pub fn throttle_in_flight(
        &mut self,
        key: &mut KeyThrottle,
        keys: ThrottleKeys,
        dt_s: f64,
        now_s: f64,
    ) {
        let out = key.update_in_flight(&mut self.client, keys, dt_s, now_s);
        self.throttled(out);
    }

    fn throttled(&mut self, (msgs, virtual_w): (Vec<Vec<u8>>, Option<f64>)) {
        if let Some(w) = virtual_w {
            self.set_power(w);
        }
        for m in msgs {
            self.send(&m);
        }
    }

    /// The HUD's status line (devices, trainer and steering).
    pub fn status_line(&self) -> String {
        format!(
            "{} | {}{}",
            self.devices.status(self.power_w()),
            self.client.steering_status(),
            self.client.power_status(false)
        )
    }

    /// The status in the compact HUD (a phone, spec 3.2 *Phone layout*):
    /// the steering and the brake – the devices and the trainer are in the
    /// Devices panel.
    pub fn status_compact(&self) -> String {
        format!(
            "{}{}",
            self.client.steering_status(),
            self.client.power_status(true)
        )
    }

    /// `net.stats`: the connection and what it measured.
    pub fn stats_text(&self) -> String {
        let st = self.client.stats();
        let Some(r) = self.remote_link() else {
            return format!(
                "local (in the browser's frame loop): {} ticks, {} messages in, {} snapshots, {} samples out",
                self.ticks, st.messages_in, st.snapshots, st.samples_out
            );
        };
        let l = r.link.lock().expect("not poisoned");
        let c = l.counters();
        let status = match l.status() {
            LinkStatus::Connecting => "connecting".to_owned(),
            LinkStatus::Connected { datagrams: true } => "connected (datagrams)".to_owned(),
            LinkStatus::Connected { datagrams: false } => "connected (stream only)".to_owned(),
            LinkStatus::Closed(why) => format!("closed: {why}"),
        };
        let rtt = l
            .rtt_s()
            .map(|r| format!(", rtt {:.1} ms", r * 1000.0))
            .unwrap_or_default();
        format!(
            "server: remote, WebTransport {}: {status}{rtt}\nrider: {}\nin: {} frames, {} datagrams ({} malformed)\nout: {} frames, {} datagrams; {} samples, server applied up to #{}\nsnapshots: {}\nothers seen: {} ({})\nprediction error at last snapshot: {:.3} m",
            r.url,
            self.client
                .rider_id()
                .map(|r| r.to_string())
                .unwrap_or("-".into()),
            c.frames_in,
            c.datagrams_in,
            st.malformed,
            c.frames_out,
            c.datagrams_out,
            st.samples_out,
            r.acked_seq,
            r.timing.summary().line(),
            r.others_seen.len(),
            r.others_seen.iter().cloned().collect::<Vec<_>>().join(", "),
            self.client.prediction_error()
        ) + "\n"
            + &self.client.net_overlay_text(self.client.clock_s())
    }

    /// The connection's numbers as JSON (`window.ocw.netStats()`, read by
    /// the browser test).
    pub fn stats_json(&self) -> String {
        let st = self.client.stats();
        let mut v = serde_json::json!({
            "remote": self.is_remote(),
            "rider_id": self.client.rider_id().map(|r| r.0),
            "snapshots": st.snapshots,
            "samples_out": st.samples_out,
            "distance_m": self.client.state().distance,
            "prediction_error_m": self.client.prediction_error(),
        });
        // The local server's contacts (the browser tests: a bump into a
        // street lamp's pole, spec 14 Phase 12 K3).
        if let ServerLink::Local(s) = &self.server {
            let c = s.server().session().collision_stats();
            v["collisions"] = serde_json::json!({
                "contacts": c.contacts, "bumps": c.bumps, "crashes": c.crashes,
            });
        }
        if let Some(r) = self.remote_link() {
            let l = r.link.lock().expect("not poisoned");
            let c = l.counters();
            v["url"] = r.url.clone().into();
            v["status"] = format!("{:?}", l.status()).into();
            v["rtt_ms"] = l.rtt_s().map(|r| r * 1000.0).into();
            v["frames_in"] = c.frames_in.into();
            v["datagrams_in"] = c.datagrams_in.into();
            v["frames_out"] = c.frames_out.into();
            v["datagrams_out"] = c.datagrams_out.into();
            v["acked_seq"] = r.acked_seq.into();
            v["others_seen"] = r.others_seen.iter().cloned().collect::<Vec<_>>().into();
            v["max_riders"] = r.max_riders.into();
            v["timing"] = serde_json::to_value(r.timing.summary()).unwrap_or_default();
            v["motion"] = serde_json::to_value(r.motion.summary()).unwrap_or_default();
            v["late_ticks"] = st.late_ticks.to_vec().into();
            // Spec 6.2.1: the protocol half's counters and the others'
            // playback.
            v["sync"] = self.client.sync_json();
            // The network as the rider sees it (6.2.1 N12: the overlay's
            // numbers, the relay runs' verdict).
            v["net"] = self.client.net_json(self.client.clock_s());
            v["extrapolated_ticks"] = st.extrapolated_ticks.to_vec().into();
            v["reader"] = r.transport.reader().into();
            #[cfg(target_arch = "wasm32")]
            {
                v["worker"] = serde_json::to_value(crate::netconn::stats()).unwrap_or_default();
                v["reader_note"] = crate::netconn::fallback_reason().into();
            }
        }
        v.to_string()
    }
}

impl RemoteLink {
    /// One received message: the snapshot's timing, the riders in it, and
    /// how far the server applied the own samples.
    /// `at_s`: the arrival on the link's clock (the wall clock in the
    /// browser, so the age means something there).
    fn observe(&mut self, bytes: &[u8], at_s: f64, own: Option<u32>) {
        if !server_unreliable(bytes) {
            // A compact server names the riders in RiderInfo (spec 6.2.1
            // T1), not in every snapshot.
            if let Ok(S::RiderInfo(i)) = decode_server(bytes) {
                self.info_names.insert(i.rider_id, i.display_name);
            }
            return;
        }
        let Ok(S::Snapshot(s)) = decode_server(bytes) else {
            return;
        };
        let age = s
            .clock
            .as_ref()
            .map(|c| at_s * 1000.0 - (c.world_unix_ms - c.offset_ms) as f64);
        self.timing.record(at_s, s.server_tick, age);
        self.max_riders = self.max_riders.max(s.riders.len());
        for r in &s.riders {
            if Some(r.rider_id) == own {
                self.acked_seq = self.acked_seq.max(r.last_input_seq);
            } else if !r.display_name.is_empty() {
                self.others_seen.insert(r.display_name.clone());
            } else if let Some(n) = self.info_names.get(&r.rider_id).filter(|n| !n.is_empty()) {
                self.others_seen.insert(n.clone());
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ocw_server::wire::{FrameDecoder, Outgoing, client_unreliable, encode_frame};
    use ocw_server::{ConnectionId, GameServer, ServerConfig};

    /// Runs `seconds` of 60 Hz frames, with the client's prediction at
    /// 50 Hz as Bevy's FixedUpdate does it.
    fn ride(s: &mut WebSession, seconds: f64, now: &mut f64) -> Vec<Notice> {
        let dt = 1.0 / 60.0;
        let mut notices = Vec::new();
        let mut fixed = 0.0;
        let frames = (seconds / dt).round() as u32;
        for _ in 0..frames {
            *now += dt;
            fixed += dt;
            while fixed >= ocw_core::SIM_DT {
                fixed -= ocw_core::SIM_DT;
                s.client.predict_step();
            }
            notices.extend(s.frame(dt, *now));
        }
        notices
    }

    /// The 2 s log line's power is the one ridden: 0 W while the start
    /// cover holds the ride (the user's log read "speed_kmh=0.0
    /// power_w=200" for many seconds under the cover, 2026-12-16), the
    /// set power once it rides.
    #[test]
    fn the_logged_power_is_0_while_the_cover_holds_the_ride() {
        let mut s = WebSession::new(SessionConfig::default(), None);
        let mut now = 0.0;
        s.hold_trainer = true;
        ride(&mut s, 3.0, &mut now);
        assert_eq!(s.power_w(), DEFAULT_POWER_W);
        assert_eq!(s.ridden_power_w(), 0.0);
        // At 0 W the rider only rolls (the test route may fall a little).
        let held = s.client.state().speed;
        s.hold_trainer = false;
        ride(&mut s, 5.0, &mut now);
        assert_eq!(s.ridden_power_w(), DEFAULT_POWER_W);
        let ridden = s.client.state().speed;
        assert!(
            ridden > 1.5 && ridden > held + 1.0,
            "held {held}, ridden {ridden}"
        );
    }

    #[test]
    fn the_rider_joins_and_rides_at_the_virtual_power() {
        let mut s = WebSession::new(SessionConfig::default(), None);
        let mut now = 0.0;
        let notices = ride(&mut s, 0.1, &mut now);
        assert!(
            notices.iter().any(|n| matches!(n, Notice::Joined { .. })),
            "{notices:?}"
        );
        assert!(s.client.rider_id().is_some());
        assert!(!s.is_remote() && s.link_notice().is_none());
        ride(&mut s, 10.0, &mut now);
        // 10.1 s at 50 Hz on the server.
        assert!((503..=506).contains(&s.ticks), "{}", s.ticks);
        assert_eq!(s.client.power_w(), DEFAULT_POWER_W);
        let state = s.client.state();
        assert!(state.speed > 1.5, "{state:?}");
        assert!(state.distance > 15.0, "{state:?}");
        // The local rider and the bots are in the view.
        let riders = s.client.view(now, 0.0);
        assert_eq!(riders.len(), 1 + DEFAULT_BOTS as usize);
        assert_eq!(riders.iter().filter(|r| r.is_local).count(), 1);
        // The browser's rider is the anonymous one (Q5).
        let me = riders.iter().find(|r| r.is_local).unwrap();
        assert_eq!(me.look, Some(RiderLook::anonymous()));
        assert!(s.stats_text().starts_with("local"));
    }

    /// The browser's signed-out rider is a new rider: the folding bike
    /// (the user, 2026-12-01), with the plain anonymous look.
    /// 4S F5, server and browser parity: the browser's local ride (the
    /// frame-stepped server) shows the very bots the game server makes –
    /// the same seeded characters, exactly half of them female.
    #[test]
    fn the_browsers_bots_are_the_servers_half_female_field() {
        use ocw_core::looks;
        for bots in [5u32, 8] {
            let mut s = WebSession::new(
                SessionConfig {
                    bots,
                    ..SessionConfig::default()
                },
                None,
            );
            let mut now = 0.0;
            ride(&mut s, 3.0, &mut now);
            let view = s.client.view(now, 1.0);
            let me = s.client.rider_id();
            let others: Vec<_> = view.iter().filter(|r| Some(r.id) != me).collect();
            assert_eq!(others.len(), bots as usize);
            let mut women = 0;
            for (i, r) in others.iter().enumerate() {
                let (bike, look) = ocw_server::bot_bike(i as u32);
                assert_eq!((r.bike, r.look), (bike, Some(look)), "bot {i}");
                women += u32::from(looks::reads_female(&look.character));
            }
            assert!(
                women == bots / 2 || women == bots.div_ceil(2),
                "{bots}: {women}"
            );
        }
    }

    #[test]
    fn the_signed_out_rider_rides_the_folding_bike() {
        let s = WebSession::new(SessionConfig::default(), None);
        assert_eq!(s.client.profile().bike, ocw_core::ProfileId::Folding);
        assert_eq!(s.client.profile(), RiderProfile::new_rider());
    }

    #[test]
    fn the_power_stays_within_bounds() {
        let mut s = WebSession::new(SessionConfig::default(), None);
        assert_eq!(s.set_power(-50.0), 0.0);
        assert_eq!(s.set_power(5000.0), MAX_POWER_W);
        // The next sample brings the new power to the client and server.
        s.set_power(320.0);
        let mut now = 0.0;
        ride(&mut s, 0.5, &mut now);
        assert_eq!(s.client.power_w(), 320.0);
        assert!(s.status_line().starts_with("Virtual trainer 320 W"));
    }

    /// The keys as on the desktop (2026-12-12): ↑ adds 25 W to the virtual
    /// trainer's 200 W, ↓ steps back in the same steps – the keys' part,
    /// then the virtual trainer's – to 0 W (the soft lock); the keys'
    /// part stops at 1000 W.
    #[test]
    fn up_and_down_step_the_power_and_never_brake() {
        let mut s = WebSession::new(SessionConfig::default(), None);
        let mut key = KeyThrottle::default();
        let mut now = 0.0;
        ride(&mut s, 0.5, &mut now);
        let up = ThrottleKeys {
            up_pressed: true,
            up_held: true,
            ..ThrottleKeys::default()
        };
        s.throttle(&mut key, up, 0.0, now);
        assert_eq!(s.client.power_w(), 225.0);
        ride(&mut s, 0.5, &mut now);
        assert_eq!((s.power_w(), s.client.power_w()), (200.0, 225.0));
        let down = ThrottleKeys {
            down_pressed: true,
            ..ThrottleKeys::default()
        };
        s.throttle(&mut key, down, 0.0, now + 1.0);
        ride(&mut s, 0.5, &mut now);
        assert_eq!(s.client.power_w(), 200.0);
        for i in 0..8 {
            s.throttle(&mut key, down, 0.0, now + 2.0 + f64::from(i));
        }
        ride(&mut s, 0.5, &mut now);
        assert_eq!((s.power_w(), s.client.power_w()), (0.0, 0.0));
        assert!(!s.client.braking());
        assert!(!s.status_line().contains("BRAKE"));
        // One more while rolling (spec 3.2 *Soft lock at 0 W*): a new
        // press at 0 W is the brake for as long as it lasts – never the
        // reverse.
        s.throttle(&mut key, down, 0.0, now + 10.0);
        assert!(s.client.braking());
        s.throttle(&mut key, ThrottleKeys::default(), 0.0, now + 10.1);
        assert!(!s.client.braking());
        assert_eq!((s.power_w(), s.client.power_w()), (0.0, 0.0));
        assert!(!s.client.reversing());
        for i in 0..50 {
            s.throttle(&mut key, up, 0.0, now + 20.0 + f64::from(i));
        }
        assert_eq!(s.client.key_power_w(), 1000.0, "the cap");
    }

    #[test]
    fn no_power_no_progress() {
        let mut s = WebSession::new(
            SessionConfig {
                power_w: 0.0,
                bots: 0,
                ..SessionConfig::default()
            },
            None,
        );
        let mut now = 0.0;
        ride(&mut s, 5.0, &mut now);
        assert!(s.client.state().distance < 1.0);
        assert_eq!(s.client.view(now, 0.0).len(), 1);
    }

    /// What the fake network does with the link's bytes.
    #[derive(Clone, Copy, PartialEq)]
    pub(crate) enum FakeNet {
        /// Up after `connect_after_s`, datagrams both ways.
        Normal,
        /// Up, but the peer takes no datagrams (everything on the stream).
        NoDatagrams,
        /// Never comes up: the handshake fails.
        Refused,
    }

    /// A fake transport (spec §11.4: no sockets in unit tests): a remote
    /// `GameServer` in memory, ticked by the frame time, with the stream's
    /// framing and datagrams as the real endpoint has them. Datagrams can
    /// be reordered (every `swap_every`th pair).
    pub(crate) struct FakeTransport {
        pub game: Arc<Mutex<GameServer>>,
        pub conn: Option<ConnectionId>,
        pub mode: FakeNet,
        pub connect_after_s: f64,
        pub decoder: FrameDecoder,
        pub swap_every: usize,
        pub held: Option<Vec<u8>>,
        pub datagrams_seen: usize,
        pub last_tick_s: f64,
        /// Samples the server got as datagrams / on the stream.
        pub samples_as_datagrams: Arc<Mutex<(u64, u64)>>,
        pub closed: bool,
    }

    impl FakeTransport {
        pub(crate) fn new(game: Arc<Mutex<GameServer>>, mode: FakeNet) -> Self {
            Self {
                game,
                conn: None,
                mode,
                connect_after_s: 0.05,
                decoder: FrameDecoder::default(),
                swap_every: 0,
                held: None,
                datagrams_seen: 0,
                last_tick_s: 0.0,
                samples_as_datagrams: Arc::default(),
                closed: false,
            }
        }

        fn deliver(&mut self, l: &mut ClientLink, bytes: Vec<u8>, now_s: f64) {
            let datagram = server_unreliable(&bytes) && self.mode == FakeNet::Normal;
            if !datagram {
                l.on_stream_data(now_s, &encode_frame(&bytes).unwrap());
                return;
            }
            self.datagrams_seen += 1;
            if self.swap_every > 0 && self.datagrams_seen.is_multiple_of(self.swap_every) {
                // Held back: arrives after the next one.
                self.held = Some(bytes);
                return;
            }
            l.on_datagram(now_s, bytes);
            if let Some(h) = self.held.take() {
                l.on_datagram(now_s, h);
            }
        }
    }

    impl Transport for FakeTransport {
        fn pump(&mut self, link: &Arc<Mutex<ClientLink>>, now_s: f64) {
            let mut l = link.lock().unwrap();
            if self.closed || l.is_closed() {
                return;
            }
            if self.conn.is_none() {
                if now_s < self.connect_after_s {
                    return;
                }
                if self.mode == FakeNet::Refused {
                    l.on_closed("cannot connect: the certificate hash does not match");
                    return;
                }
                self.conn = Some(self.game.lock().unwrap().connect());
                let max = (self.mode == FakeNet::Normal).then_some(1200);
                l.on_connected(now_s, max);
                self.last_tick_s = now_s;
            }
            let conn = self.conn.expect("connected");
            let mut replies = Vec::new();
            for out in l.take_outgoing() {
                let msgs = match out {
                    Outgoing::Datagram(b) => {
                        assert!(client_unreliable(&b));
                        self.samples_as_datagrams.lock().unwrap().0 += 1;
                        vec![b]
                    }
                    Outgoing::Stream(b) => self.decoder.push(&b).unwrap(),
                };
                for m in msgs {
                    if client_unreliable(&m) && !matches!(self.mode, FakeNet::Normal) {
                        self.samples_as_datagrams.lock().unwrap().1 += 1;
                    }
                    replies.extend(self.game.lock().unwrap().handle(conn, &m));
                }
            }
            // The server's ticks for the time that passed.
            let mut game = self.game.lock().unwrap();
            while now_s - self.last_tick_s >= ocw_core::SIM_DT {
                self.last_tick_s += ocw_core::SIM_DT;
                replies.extend(game.tick());
            }
            drop(game);
            for r in replies {
                self.deliver(&mut l, r, now_s);
            }
        }

        fn close(&mut self) {
            self.closed = true;
            if let Some(c) = self.conn.take() {
                self.game.lock().unwrap().disconnect(c);
            }
        }
    }

    fn remote_game(bots: u32) -> Arc<Mutex<GameServer>> {
        Arc::new(Mutex::new(GameServer::new(
            Route::test_hills(),
            ServerConfig {
                bots,
                ..Default::default()
            },
        )))
    }

    fn remote_config() -> SessionConfig {
        SessionConfig {
            name: "Browser".into(),
            remote: Some(RemoteOptions {
                url: "https://127.0.0.1:47801/ocw/1".into(),
                cert_hashes: vec![[7; 32]],
            }),
            ..SessionConfig::default()
        }
    }

    /// The browser joins a remote session through the link state machine:
    /// "Connecting" until the transport is up, then the Welcome, the
    /// samples as datagrams (after the Welcome), snapshots with the other
    /// riders, and the server applies the browser's inputs.
    #[test]
    fn the_browser_joins_a_remote_session_and_rides() {
        let game = remote_game(2);
        let fake = FakeTransport::new(game.clone(), FakeNet::Normal);
        let counts = fake.samples_as_datagrams.clone();
        let mut s = WebSession::new(remote_config(), Some(Box::new(fake)));
        assert!(s.is_remote());
        assert_eq!(s.link_status(), Some(LinkStatus::Connecting));
        assert_eq!(
            s.link_notice().as_deref(),
            Some("Connecting to the server …")
        );
        let mut now = 0.0;
        let notices = ride(&mut s, 0.5, &mut now);
        assert!(
            notices.iter().any(|n| matches!(n, Notice::Joined { .. })),
            "{notices:?}"
        );
        assert_eq!(
            s.link_status(),
            Some(LinkStatus::Connected { datagrams: true })
        );
        assert!(s.link_notice().is_none());
        ride(&mut s, 10.0, &mut now);
        // No local server ran.
        assert_eq!(s.ticks, 0);
        let state = s.client.state();
        assert!(state.distance > 15.0, "{state:?}");
        // The server's truth: the browser's rider at the virtual power.
        {
            let g = game.lock().unwrap();
            let me = g
                .session()
                .snapshot()
                .into_iter()
                .find(|r| r.name == "Browser")
                .expect("the browser's rider on the server");
            assert_eq!(me.power_w, DEFAULT_POWER_W);
            assert!(me.state.distance > 15.0);
        }
        let r = s.remote_link().unwrap();
        assert_eq!(r.others_seen.len(), 2, "{:?}", r.others_seen);
        assert_eq!(r.max_riders, 3);
        assert!(r.acked_seq > 30, "{}", r.acked_seq);
        // Samples went as datagrams once the server had answered.
        let (dgrams, _) = *counts.lock().unwrap();
        assert!(dgrams > 30, "{dgrams}");
        // About 10 snapshots a second, evenly in this fake.
        let t = r.timing.summary();
        assert!((95..=110).contains(&t.snapshots), "{t:?}");
        assert!((t.interval_mean_ms - 100.0).abs() < 5.0, "{t:?}");
        assert!(t.age_mean_ms.is_some());
        // The others ride in the view next to the own rider.
        let riders = s.client.view(now, 0.0);
        assert_eq!(riders.len(), 3);
        assert!(s.stats_text().contains("WebTransport"));
        let json: serde_json::Value = serde_json::from_str(&s.stats_json()).unwrap();
        assert_eq!(json["remote"], true);
        assert_eq!(json["others_seen"].as_array().unwrap().len(), 2);
        assert!(json["timing"]["snapshots"].as_u64().unwrap() > 90);
        // Closing: the server drops the rider, the HUD says so.
        s.close();
        assert_eq!(game.lock().unwrap().session().rider_count(), 2);
        assert_eq!(
            s.link_notice().as_deref(),
            Some("Disconnected: connection closed")
        );
    }

    /// Without datagrams everything goes on the stream and still rides;
    /// reordered datagrams are dropped by their tick.
    #[test]
    fn the_remote_session_survives_no_datagrams_and_reordering() {
        let game = remote_game(1);
        let fake = FakeTransport::new(game.clone(), FakeNet::NoDatagrams);
        let counts = fake.samples_as_datagrams.clone();
        let mut s = WebSession::new(remote_config(), Some(Box::new(fake)));
        let mut now = 0.0;
        ride(&mut s, 5.0, &mut now);
        assert_eq!(
            s.link_status(),
            Some(LinkStatus::Connected { datagrams: false })
        );
        assert!(s.client.state().distance > 5.0);
        let (dgrams, on_stream) = *counts.lock().unwrap();
        assert_eq!(dgrams, 0);
        assert!(on_stream > 10);
        // Reordered snapshots.
        let mut fake = FakeTransport::new(remote_game(1), FakeNet::Normal);
        fake.swap_every = 3;
        let mut s = WebSession::new(remote_config(), Some(Box::new(fake)));
        let mut now = 0.0;
        ride(&mut s, 5.0, &mut now);
        let r = s.remote_link().unwrap();
        let t = r.timing.summary();
        assert!(t.stale > 5, "{t:?}");
        assert!(s.client.stats().stale_snapshots > 5);
        assert!(s.client.state().distance > 5.0);
    }

    /// A refused connection (a wrong certificate hash) shows in the HUD
    /// and nothing rides.
    #[test]
    fn a_refused_connection_is_shown() {
        let game = remote_game(0);
        let mut s = WebSession::new(
            remote_config(),
            Some(Box::new(FakeTransport::new(game.clone(), FakeNet::Refused))),
        );
        let mut now = 0.0;
        ride(&mut s, 1.0, &mut now);
        assert!(matches!(s.link_status(), Some(LinkStatus::Closed(_))));
        let line = s.link_notice().unwrap();
        assert!(line.starts_with("Disconnected: cannot connect"), "{line}");
        assert!(s.client.rider_id().is_none());
        assert_eq!(game.lock().unwrap().session().rider_count(), 0);
    }

    /// Frames as Bevy runs them on a remote ride: `real` s of wall clock
    /// each, the virtual clock advancing at most 0.25 s (`max_delta`); the
    /// catch-up of the dropped time first (`ocw_ui::net`, PreUpdate, when
    /// `catch_up`), the frame's messages, the fixed prediction steps of
    /// the virtual time, then the heartbeat and the drawn own rider.
    /// Returns the largest step of the drawn own rider beyond its speed
    /// times the frame's wall-clock time, from frame `from` on (m).
    fn ride_frames(
        s: &mut WebSession,
        real: &[f64],
        catch_up: bool,
        now: &mut f64,
        fixed: &mut f64,
        from: usize,
    ) -> f64 {
        let mut worst: f64 = 0.0;
        let mut prev: Option<f64> = None;
        // The wall clock (the remote server's) runs ahead of the game
        // time by what the long frames dropped.
        let mut wall = *now;
        for (i, &dt) in real.iter().enumerate() {
            let virt = dt.min(0.25);
            if catch_up {
                s.client
                    .catch_up(ocw_ui::net::dropped_s(dt, virt, 1.0, false));
            }
            // The fake server ticks on the wall clock, as a remote server
            // rides on – during the long frame, before the frame's own
            // sample reaches it; the frame runs on the game time.
            wall += dt;
            *now += virt;
            if let ServerLink::Remote(r) = &mut s.server {
                r.transport.pump(&r.link, wall);
            }
            s.frame(virt, *now);
            *fixed += virt;
            while *fixed >= ocw_core::SIM_DT {
                *fixed -= ocw_core::SIM_DT;
                s.client.predict_step();
            }
            if let Some(m) = s.client.heartbeat() {
                s.send(&m);
            }
            let own = s.client.rider_id();
            let views = s.client.view(*now, *fixed / ocw_core::SIM_DT);
            if let Some(me) = views.iter().find(|v| Some(v.id) == own) {
                let d = me.state.distance;
                if let Some(p) = prev
                    && i >= from
                {
                    worst = worst.max((d - p - me.state.speed * dt).abs());
                }
                prev = Some(d);
            }
        }
        worst
    }

    /// The browser's own-rider snap at the page's start (v8.12, seen in
    /// `test-web-multiplayer`: up to 41 m/s of drawn speed change in a
    /// frame, `own_snapped` 1, `retaken` 24 when the prediction started
    /// after loading; spec 6.2.1 N12). The world's tiles and pipelines
    /// come in under the start cover in frames of half a second; Bevy's
    /// virtual clock advances only 0.25 s each, so the prediction's steps
    /// – the samples' client tick – fell behind the server's clock frame
    /// by frame, the server's ack (the fastest relation of its last 2 s)
    /// said a step far ahead of the own steps, and every own state was
    /// taken as it is, then a snap when the relation settled. With the
    /// dropped time caught up the ride after the slow frames continues
    /// without a retaken state, a snap or a step.
    #[test]
    fn slow_frames_at_the_start_neither_retake_nor_snap_the_own_rider() {
        // 2 s of ordinary frames (joined), 3 s of half-second frames, 6 s
        // of ordinary frames again.
        let mut real = vec![1.0 / 60.0; 120];
        real.extend(std::iter::repeat_n(0.5, 6));
        let after = real.len();
        real.extend(std::iter::repeat_n(1.0 / 60.0, 360));
        let run = |catch_up: bool| {
            let game = remote_game(2);
            let fake = FakeTransport::new(game, FakeNet::Normal);
            let mut s = WebSession::new(remote_config(), Some(Box::new(fake)));
            let (mut now, mut fixed) = (0.0, 0.0);
            let worst = ride_frames(&mut s, &real, catch_up, &mut now, &mut fixed, after + 1);
            let sync = s.client.sync_json();
            let net = s.client.net_json(now);
            (worst, sync, net, s.client.state().distance)
        };
        // Before: the states retaken, and a snap or steps of the drawn rider.
        let (worst, sync, _, _) = run(false);
        assert!(sync["retaken"].as_u64().unwrap() > 0, "{sync}");
        // After: none, and the ride continues smoothly.
        let (worst_fixed, sync, net, ridden) = run(true);
        assert_eq!(sync["retaken"], 0, "{sync}");
        assert_eq!(sync["own_snapped"], 0, "{sync}");
        // The others' delay near its 300 ms bound (the slow frames' own
        // lateness raised the target there; the dropped time is the
        // client's clock, not a faster server – without that it grew by
        // every long frame).
        assert!(sync["delay_ms"].as_f64().unwrap() <= 350.0, "{sync}");
        assert!(net["caught_up"].as_u64().unwrap() >= 6 * 12, "{net}");
        assert!(
            worst_fixed < 0.02,
            "the drawn own rider steps {worst_fixed} m beyond its speed (before: {worst} m)"
        );
        assert!(ridden > 20.0, "{ridden}");
    }

    /// The configuration picks the server: a remote one needs a transport.
    #[test]
    fn remote_needs_a_transport() {
        let s = WebSession::new(remote_config(), None);
        assert!(!s.is_remote(), "no transport: the local server");
    }

    /// A remote session whose rejoin makes fake transports to the game in
    /// `slot` (a restart puts a new game there).
    fn rejoining_session(slot: Arc<Mutex<Arc<Mutex<GameServer>>>>) -> WebSession {
        let first = FakeTransport::new(slot.lock().unwrap().clone(), FakeNet::Normal);
        let mut s = WebSession::new(remote_config(), Some(Box::new(first)));
        let make_slot = slot.clone();
        s.rejoin.make = Some(Arc::new(move |_| {
            let game = make_slot.lock().unwrap().clone();
            let mut t = FakeTransport::new(game, FakeNet::Normal);
            t.connect_after_s = 0.0;
            Box::new(t)
        }));
        s
    }

    fn lose_link(s: &mut WebSession, why: &str) {
        let r = s.remote_link().unwrap();
        r.link.lock().unwrap().on_closed(why);
    }

    fn said(notices: &[Notice], text: &str) -> bool {
        notices
            .iter()
            .any(|n| matches!(n, Notice::CommandResult(t) if t.contains(text)))
    }

    /// Spec 6.2 *Rejoin* in the browser: the link times out while the
    /// server still has the rider; the ride goes on offline ("Reconnecting
    /// …"), the first try (after 1 s) takes the rider over – same id, no
    /// jump back – and the FIT recording gets a marker at each end of the
    /// gap.
    #[test]
    fn the_browser_rejoins_and_takes_its_rider_over() {
        let game = remote_game(1);
        let slot = Arc::new(Mutex::new(game.clone()));
        let mut s = rejoining_session(slot);
        let mut now = 0.0;
        ride(&mut s, 3.0, &mut now);
        let id = s.client.rider_id().unwrap();
        lose_link(&mut s, "connection timed out");
        let notices = ride(&mut s, 0.1, &mut now);
        assert!(
            said(
                &notices,
                "game server: connection lost: connection timed out"
            ),
            "{notices:?}"
        );
        assert!(
            s.link_notice()
                .unwrap()
                .starts_with("Game server: reconnecting"),
            "{:?}",
            s.link_notice()
        );
        let offline_from = s.client.state().distance;
        ride(&mut s, 0.5, &mut now);
        assert!(s.client.state().distance > offline_from, "rides on offline");
        // The server never noticed (the fake keeps the old connection).
        let notices = ride(&mut s, 1.5, &mut now);
        assert!(said(&notices, "riding on where you were"), "{notices:?}");
        assert!(s.client.resumed());
        assert_eq!(s.client.rider_id(), Some(id));
        assert_eq!(
            game.lock().unwrap().session().rider_count(),
            2,
            "us and the bot"
        );
        assert_eq!(game.lock().unwrap().take_replaced().len(), 1);
        let before = s.client.state().distance;
        ride(&mut s, 2.0, &mut now);
        assert!(s.client.state().distance > before, "no jump back");
        assert_eq!(
            s.rejoin.marks.iter().map(|m| m.0).collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(
            s.link_notice().as_deref(),
            Some("Game server: rejoined where you were")
        );
        ride(&mut s, ocw_client::reconnect::REJOINED_SHOWN_S, &mut now);
        assert_eq!(s.link_notice(), None);
    }

    /// A restarted server: the tries go on while it is down, then the
    /// rider is new there (at its start) and the HUD says so.
    #[test]
    fn the_browser_rejoins_a_restarted_server() {
        let slot = Arc::new(Mutex::new(remote_game(0)));
        let mut s = rejoining_session(slot.clone());
        let mut now = 0.0;
        ride(&mut s, 2.0, &mut now);
        lose_link(
            &mut s,
            "the server closed the connection: server shutting down",
        );
        // Down: no try gets an answer (each waits 20 s).
        let down = Arc::new(Mutex::new(true));
        let d = down.clone();
        let make_slot = slot.clone();
        s.rejoin.make = Some(Arc::new(move |_| {
            let mut t = FakeTransport::new(make_slot.lock().unwrap().clone(), FakeNet::Normal);
            t.connect_after_s = if *d.lock().unwrap() {
                f64::INFINITY
            } else {
                0.0
            };
            Box::new(t)
        }));
        ride(&mut s, 25.0, &mut now);
        assert!(s.rejoin.flow.active());
        assert!(s.rejoin.flow.last_error().is_some());
        // Back, as a new server.
        *slot.lock().unwrap() = remote_game(0);
        *down.lock().unwrap() = false;
        let notices = ride(&mut s, 30.0, &mut now);
        assert!(
            said(&notices, "a new rider at the server's start"),
            "{notices:?}"
        );
        assert!(!s.client.resumed());
        assert_eq!(
            slot.lock().unwrap().lock().unwrap().session().rider_count(),
            1
        );
    }

    /// The page rode together by a join info: each try fetches it; a
    /// failed fetch (no name lookup) is tried again, another world on the
    /// server stops the tries and says so; `net.reconnect stop` stops them
    /// too, and a deliberate close never starts one.
    #[test]
    fn the_browsers_rejoin_checks_the_join_info_and_stops() {
        let slot = Arc::new(Mutex::new(remote_game(0)));
        let mut s = rejoining_session(slot.clone());
        s.rejoin.info = Some((
            "https://ride.example.org/join.json".into(),
            ocw_client::reconnect::InfoWorld {
                world: None,
                version: None,
                sha256: None,
                route: Some("hills".into()),
            },
        ));
        let fp = "ab".repeat(32);
        let answers = Arc::new(Mutex::new(vec![
            Err("join info: Temporary failure in name resolution".to_string()),
            Ok(format!(
                r#"{{"webtransport": "https://127.0.0.1:47801", "cert_hashes": ["{fp}"], "route": "hills"}}"#
            )),
            Ok(format!(
                r#"{{"webtransport": "https://127.0.0.1:47801", "cert_hashes": ["{fp}"], "world": "liechtenstein"}}"#
            )),
        ]));
        let a = answers.clone();
        s.rejoin.fetch = Some(Arc::new(move |_url, slot: InfoSlot| {
            let mut a = a.lock().unwrap();
            let next = if a.len() > 1 {
                a.remove(0)
            } else {
                a[0].clone()
            };
            *slot.lock().unwrap() = Some(next);
        }));
        let mut now = 0.0;
        ride(&mut s, 2.0, &mut now);
        lose_link(&mut s, "connection timed out");
        let notices = ride(&mut s, 6.0, &mut now);
        assert!(said(&notices, "rejoined"), "{notices:?}");
        assert_eq!(
            s.rejoin.options.as_ref().unwrap().cert_hashes,
            vec![[0xab; 32]],
            "the join info's certificate"
        );
        lose_link(&mut s, "connection timed out");
        let notices = ride(&mut s, 3.0, &mut now);
        assert!(
            said(&notices, "Disconnected: the server now rides liechtenstein"),
            "{notices:?}"
        );
        assert!(
            s.link_notice()
                .unwrap()
                .starts_with("Game server: offline, riding alone")
        );
        assert_eq!(s.reconnect_command("stop"), Err("not reconnecting".into()));
        assert!(s.reconnect_command("now").is_ok(), "tries again on request");
        assert!(s.reconnect_command("stop").is_ok());
        assert!(!s.rejoin.flow.active());
        // A deliberate close: no rejoin.
        let mut t = rejoining_session(Arc::new(Mutex::new(remote_game(0))));
        let mut now = 0.0;
        ride(&mut t, 1.0, &mut now);
        t.close();
        let notices = ride(&mut t, 3.0, &mut now);
        assert!(!said(&notices, "connection lost"), "{notices:?}");
        assert_eq!(
            t.link_notice().as_deref(),
            Some("Disconnected: connection closed")
        );
    }
}
