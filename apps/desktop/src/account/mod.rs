//! Sign-in on the desktop (spec §9.1): Settings → Account and the
//! `account` console command. *Sign in* opens the accounts backend's own
//! sign-in page in the system browser (`/authorize` without `provider`:
//! the rider picks Google or an e-mail address there, 9.1.1) and comes
//! back to a loopback redirect; kiosks use a code confirmed on a phone;
//! *Manage account* opens the server's account page. The session is kept
//! in the OS keyring (else a private file) and refreshed in the
//! background; the access token goes into the hello of a shared ride.
//!
//! The backend comes from `--account-server URL`, `OCW_ACCOUNT_SERVER` or
//! the setting `account.server` – by default the public accounts server on
//! the deploy server, `https://ocw.newk.it/id` (spec 9.2 H3,
//! [`ocw_client::public::PUBLIC_ACCOUNT_SERVER`]); `off` turns sign-in off
//! and everyone rides anonymously (Phase 10 Q5), as without one.
//!
//! Network calls run on the `ocw-account` thread ([`worker`]); [`flow`]
//! is the Bevy-free client, [`store`] the token storage.

pub mod flow;
pub mod store;
pub mod worker;
pub mod workshop;

use std::path::PathBuf;

use bevy::prelude::*;
use clap::{Arg, ArgAction, Command};
use ocw_auth::Provider;
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_ui::menu::AccountMenu;

use worker::{Command as Cmd, Worker, WorkerConfig};

/// The environment variable naming the accounts backend.
pub const ENV_SERVER: &str = "OCW_ACCOUNT_SERVER";

#[derive(Default)]
pub struct AccountPlugin {
    /// The backend (overrides `--account-server` and the environment).
    pub issuer: Option<String>,
    /// Keep the session in this file instead of the keyring (tests).
    pub file: Option<PathBuf>,
    /// Opens the sign-in URL (default: the system browser; tests).
    pub open_url: Option<worker::OpenUrl>,
    /// `<data dir>/ocw` for the account's workshop cache and ride queue
    /// (default: the data directory; tests: a temporary one).
    pub data_dir: Option<PathBuf>,
}

/// The sign-in; `worker` is `None` when no backend is configured.
#[derive(Resource)]
pub struct Account {
    worker: Option<Worker>,
    /// The accounts backend (for *Manage account*).
    issuer: Option<String>,
    /// Opens a URL in the system browser (tests: their own).
    open_url: worker::OpenUrl,
}

/// What changed in the account's workshop (shared with the browser).
pub use ocw_ui::workshop::WorkshopUpdate;

impl Account {
    /// The account's workshop: what changed since `seen` (a generation),
    /// and the actions' answers (taken).
    pub fn workshop_update(&self, seen: u64) -> WorkshopUpdate {
        let Some(w) = &self.worker else {
            return WorkshopUpdate::default();
        };
        let mut sh = w.shared.lock().unwrap_or_else(|e| e.into_inner());
        let signed_in = matches!(
            sh.info.state,
            ocw_client::account::AccountState::SignedIn { .. }
        );
        let ws = &mut sh.workshop;
        WorkshopUpdate {
            signed_in: signed_in && ws.synced.is_some(),
            synced: (ws.generation != seen).then(|| ws.synced.clone()).flatten(),
            online: ws.online,
            queued: ws.queued,
            generation: ws.generation,
            answers: std::mem::take(&mut ws.answers),
        }
    }

    /// Sends a workshop action (answered later, [`Self::workshop_update`]).
    pub fn send_action(&self, id: u64, action: ocw_account_api::workshop::Action) -> bool {
        match &self.worker {
            Some(w) => {
                let account = {
                    let sh = w.shared.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(s) = &sh.workshop.synced else {
                        return false;
                    };
                    s.state.account.clone()
                };
                w.send(Cmd::WorkshopAct {
                    id,
                    action,
                    account,
                });
                true
            }
            None => false,
        }
    }

    /// Fetches the account's workshop again (signed in; answered later).
    pub fn sync_workshop(&self) {
        if let Some(w) = &self.worker
            && self.signed_in()
        {
            w.send(Cmd::WorkshopSync);
        }
    }

    /// Queues a ride's summary for the account (Q19 / Q20).
    pub fn send_ride(&self, summary: ocw_account_api::rides::RideSummary) -> bool {
        match &self.worker {
            Some(w) => {
                w.send(Cmd::Ride(Box::new(summary)));
                true
            }
            None => false,
        }
    }

    /// The account's rider as last fetched (W5b; `None`: signed out).
    pub fn rider(&self) -> ocw_ui::profiles::FetchedRider {
        let w = self.worker.as_ref()?;
        let sh = w.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(
            sh.info.state,
            ocw_client::account::AccountState::SignedIn { .. }
        ) {
            return None;
        }
        sh.rider.clone()
    }

    /// Sends the riding rider to the account (W5b).
    pub fn put_rider(&self, doc: ocw_account_api::rider::RiderDoc) {
        if let Some(w) = &self.worker {
            w.send(Cmd::PutRider(Box::new(doc)));
        }
    }

    /// Signed in (whatever the workshop).
    pub fn signed_in(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| {
            matches!(
                w.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .info
                    .state,
                ocw_client::account::AccountState::SignedIn { .. }
            )
        })
    }

    /// The accounts backend, if any.
    pub fn issuer(&self) -> Option<&str> {
        self.issuer.as_deref()
    }

    /// The access token for a hello, if signed in and still valid.
    pub fn access_token(&self) -> Option<String> {
        let w = self.worker.as_ref()?;
        let sh = w.shared.lock().unwrap_or_else(|e| e.into_inner());
        let (token, exp) = sh.access.clone()?;
        (flow::now_s() + 5 < exp).then_some(token)
    }
}

/// The access token for the hello of a shared ride (spec §9.1).
pub fn access_token(world: &World) -> Option<String> {
    world.get_resource::<Account>()?.access_token()
}

/// The accounts server (spec 9.2 H3): the first of `explicit` (the
/// plugin's, `--account-server`, `OCW_ACCOUNT_SERVER`) and the setting
/// `account.server` (default: the public one) – each `default`, `off` or a
/// URL. `use_default`: the setting's `default` may name the public server
/// (never in unit tests: they do not reach the network).
pub fn choose_issuer(
    explicit: &[Option<String>],
    setting: Option<&str>,
    use_default: bool,
) -> Result<Option<String>, String> {
    if let Some(v) = explicit.iter().flatten().find(|v| !v.trim().is_empty()) {
        return ocw_client::public::resolve_account(v);
    }
    match ocw_client::public::resolve_account(setting.unwrap_or("default"))? {
        Some(s) if s == ocw_client::public::default_account_server() && !use_default => Ok(None),
        other => Ok(other),
    }
}

impl Plugin for AccountPlugin {
    fn build(&self, app: &mut App) {
        let explicit = [
            self.issuer.clone(),
            app.world()
                .get_resource::<crate::Args>()
                .and_then(|a| a.account_server.clone()),
            std::env::var(ENV_SERVER).ok(),
        ];
        let setting = app
            .world()
            .get_resource::<ocw_ui::settings::UserSettings>()
            .map(|s| s.value(ocw_client::public::ACCOUNT_SETTING).to_string());
        let issuer =
            choose_issuer(&explicit, setting.as_deref(), !cfg!(test)).unwrap_or_else(|e| {
                warn!("sign-in is off: {e}");
                None
            });
        let open_url = self.open_url.unwrap_or(flow::open_browser);
        // Started from the account page (spec 9.2): `--signin-code CODE` or
        // the system's `ocw://signin?code=CODE`.
        let signin_code = app
            .world()
            .get_resource::<crate::Args>()
            .map(crate::Args::signin_code)
            .transpose()
            .unwrap_or_else(|e| {
                warn!("sign-in: {e}");
                None
            })
            .flatten();
        if signin_code.is_some() && issuer.is_none() {
            warn!("sign-in: a sign-in code was given, but sign-in is off (no accounts server)");
        }
        let worker = issuer.clone().and_then(|issuer| {
            // `OCW_ACCOUNT_FILE`: a private file instead of the keyring
            // (scripts, headless runs).
            let file = self
                .file
                .clone()
                .or_else(|| std::env::var_os("OCW_ACCOUNT_FILE").map(PathBuf::from));
            // The keyring, else `secrets.toml [account]` (spec 3.2.4).
            let secrets = app
                .world()
                .get_resource::<crate::config::ConfigFiles>()
                .map(|f| f.secrets.clone())
                .or_else(|| {
                    crate::strava::default_config_dir().map(|d| d.join(crate::config::SECRETS_FILE))
                });
            let store = match (file, secrets) {
                (Some(f), _) => store::TokenStore::File(f),
                (None, Some(s)) => store::TokenStore::keyring(&issuer, s),
                (None, None) => store::TokenStore::None,
            };
            info!(%issuer, "sign-in: accounts server");
            let data_dir = self.data_dir.clone().or_else(|| {
                (!cfg!(test))
                    .then(crate::workshop::wallet::default_dir)
                    .flatten()
            });
            Worker::spawn(WorkerConfig {
                data_dir,
                issuer,
                client_id: ocw_auth::CLIENT_DESKTOP.into(),
                store,
                open_url,
                signin_code: signin_code.clone(),
            })
            .map_err(|e| warn!("sign-in: cannot start its thread: {e}"))
            .ok()
        });
        app.insert_resource(Account {
            worker,
            issuer,
            open_url,
        })
        .add_systems(Update, (print_messages, refresh_menu));
        // The account's rider is the riding rider when signed in (W5b).
        app.insert_resource(ocw_ui::profiles::RiderAccount {
            fetched: |w| w.get_resource::<Account>().and_then(Account::rider),
            put: |w, d| {
                if let Some(a) = w.get_resource::<Account>() {
                    a.put_rider(d);
                }
            },
            // The desktop's local rider has its own name (4N).
            account_name: |_| None,
        })
        .add_plugins(ocw_ui::profiles::RiderAccountPlugin);
        register_commands(app);
    }
}

fn print_messages(account: Res<Account>, mut console: ResMut<ConsoleState>) {
    if let Some(w) = &account.worker {
        for m in w
            .messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_iter()
        {
            info!("{m}");
            console.print(m);
        }
    }
}

/// The Account page follows the worker's state.
fn refresh_menu(
    account: Res<Account>,
    menu: Option<ResMut<AccountMenu>>,
    entry: Option<ResMut<ocw_ui::code_entry::CodeEntry>>,
) {
    // Settings -> Account -> *Sign in with a code* (spec 9.2): Enter signs
    // in with the typed code, Esc drops it.
    let mut typing = None;
    if let Some(mut e) = entry {
        match e.take_end() {
            Some(ocw_ui::join::FieldEnd::Enter) => {
                let code = e.text().to_owned();
                e.cancel();
                if let Some(w) = &account.worker
                    && !code.trim().is_empty()
                {
                    w.send(Cmd::SigninCode(code));
                }
            }
            Some(ocw_ui::join::FieldEnd::Escape) => e.cancel(),
            None => {}
        }
        typing = e.shown();
    }
    let Some(mut menu) = menu else {
        return;
    };
    let mut info = match &account.worker {
        Some(w) => w
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .info
            .clone(),
        None => Default::default(),
    };
    info.code_typing = typing;
    if menu.0 != info {
        menu.0 = info;
    }
}

fn worker(world: &World) -> Result<&Worker, String> {
    world.resource::<Account>().worker.as_ref().ok_or_else(|| {
        format!(
            "sign-in is off: set account.server default (or start with --account-server URL, or set {ENV_SERVER})"
        )
    })
}

fn provider_arg() -> Arg {
    Arg::new("provider").value_parser(["google", "strava"])
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("account")
            .about("Sign in at the account server's page (spec 9.1): status, signin, code, manage, link, unlink, signout, cancel, export, delete")
            .subcommand_required(false)
            .subcommand(Command::new("status").about("Show who is signed in"))
            .subcommand(
                Command::new("signin")
                    .about("Sign in on the account server's page in the browser (it offers Google and e-mail; a provider goes straight there), or with a code on a kiosk")
                    .arg(Arg::new("provider").value_parser(["google", "strava", "password"]).help("google, strava or password (the e-mail sign-in); none: the server's page"))
                    .arg(
                        Arg::new("code")
                            .long("code")
                            .action(ArgAction::SetTrue)
                            .help("Sign in with a code confirmed on a phone (kiosk, headset)"),
                    ),
            )
            .subcommand(Command::new("manage").about("Open the account server's account page in the browser"))
            .subcommand(Command::new("link").about("Link the other provider").arg(provider_arg().required(true)))
            .subcommand(
                Command::new("unlink")
                    .about("Unlink a provider (never the last one)")
                    .arg(provider_arg().required(true)),
            )
            .subcommand(Command::new("signout").about("Sign out (ends the sign-in at the server)"))
            .subcommand(Command::new("cancel").about("Stop waiting for the browser or the code"))
            .subcommand(
                Command::new("code")
                    .about("Sign in with the account page's one-time code (spec 9.2); without CODE: type it in Settings -> Account")
                    .arg(Arg::new("CODE")),
            )
            .subcommand(
                Command::new("export")
                    .about("Save your account's data (spec 12) as JSON")
                    .arg(Arg::new("path").default_value("ocw-account.json")),
            )
            .subcommand(
                Command::new("delete")
                    .about("Delete your account and its data (needs a fresh sign-in)")
                    .arg(Arg::new("yes").long("yes").action(ArgAction::SetTrue).required(true)),
            ),
        |world, m| {
            let provider = |m: &clap::ArgMatches| {
                m.get_one::<String>("provider").and_then(|p| Provider::parse(p))
            };
            match m.subcommand() {
                None | Some(("status", _)) => {
                    Ok(world
                        .get_resource::<AccountMenu>()
                        .map(|a| a.status())
                        .unwrap_or_else(|| ocw_client::account::AccountInfo::default().status()))
                }
                Some(("signin", sub)) => {
                    let w = worker(world)?;
                    if sub.get_flag("code") {
                        w.send(Cmd::Code);
                        Ok("asking the account server for a code …".into())
                    } else {
                        let p = provider(sub);
                        w.send(Cmd::SignIn(p));
                        Ok(match p {
                            Some(p) => format!("opening the {p} sign-in in your browser …"),
                            None => "opening the account server's sign-in page in your browser …".into(),
                        })
                    }
                }
                Some(("manage", _)) => {
                    worker(world)?;
                    let a = world.resource::<Account>();
                    let url = a
                        .issuer
                        .as_deref()
                        .map(ocw_client::account::manage_url)
                        .ok_or("sign-in is off")?;
                    (a.open_url)(&url)?;
                    Ok(format!("opening {url} in your browser …"))
                }
                Some(("link", sub)) => {
                    let p = provider(sub).ok_or("which provider?")?;
                    worker(world)?.send(Cmd::Link(p));
                    Ok(format!("opening the {p} sign-in in your browser to link it …"))
                }
                Some(("unlink", sub)) => {
                    let p = provider(sub).ok_or("which provider?")?;
                    worker(world)?.send(Cmd::Unlink(p));
                    Ok(format!("unlinking {p} …"))
                }
                Some(("signout", _)) => {
                    worker(world)?.send(Cmd::SignOut);
                    Ok("signing out …".into())
                }
                Some(("code", sub)) => {
                    let w = worker(world)?;
                    match sub.get_one::<String>("CODE") {
                        Some(c) => {
                            w.send(Cmd::SigninCode(c.clone()));
                            Ok("signing in with the code …".into())
                        }
                        None => {
                            world
                                .get_resource_mut::<ocw_ui::code_entry::CodeEntry>()
                                .ok_or("no menu to type the code in")?
                                .start();
                            Ok("type the sign-in code: Enter signs in, Esc cancels".into())
                        }
                    }
                }
                Some(("cancel", _)) => {
                    let w = worker(world)?;
                    w.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    Ok("cancelling the sign-in".into())
                }
                Some(("export", sub)) => {
                    let path = PathBuf::from(sub.get_one::<String>("path").cloned().unwrap_or_default());
                    worker(world)?.send(Cmd::Export(path));
                    Ok("exporting …".into())
                }
                Some(("delete", _)) => {
                    worker(world)?.send(Cmd::Delete);
                    Ok("deleting the account …".into())
                }
                Some((other, _)) => Err(format!("unknown subcommand {other}")),
            }
        },
    ));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use clap::Parser as _;
    use ocw_client::account::AccountState;
    use ocw_render::console::ConsoleCorePlugin;
    use ocw_test_issuer::{TestBrowser, TestIssuer};

    use super::*;

    /// Every URL the tests' "system browser" was asked to open.
    static OPENED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    /// The "system browser" of the tests: follows the redirects (the
    /// fake providers approve at once); on the server's choice page (the
    /// generic sign-in) it follows its link to the fake Google.
    fn test_browser(url: &str) -> Result<(), String> {
        OPENED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(url.to_owned());
        let url = url.to_owned();
        std::thread::spawn(move || {
            let b = TestBrowser::new();
            if let Ok(page) = b.open(&url)
                && page.status == 200
                && let Some(google) = TestBrowser::link_containing(&page.body, "google")
            {
                let _ = b.open(&google);
            }
        });
        Ok(())
    }

    fn opened_with(part: &str) -> Option<String> {
        OPENED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|u| u.contains(part))
            .cloned()
    }

    fn app(issuer: Option<String>, file: PathBuf) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<AccountMenu>()
            .add_plugins(AccountPlugin {
                issuer,
                file: Some(file),
                open_url: Some(test_browser),
                data_dir: None,
            });
        app
    }

    fn run(app: &mut App, line: &str) -> String {
        app.world_mut().resource_mut::<ConsoleState>().queue(line);
        app.update();
        app.world()
            .resource::<ConsoleState>()
            .log()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    /// The public accounts server by default (spec 9.2 H3); the command
    /// line, the environment and the setting replace it, `off` turns
    /// sign-in off; the unit tests never reach the public one.
    #[test]
    fn the_accounts_server_is_the_public_one_unless_replaced() {
        use ocw_client::public::PUBLIC_ACCOUNT_SERVER as PUBLIC;
        let dev = Some("http://127.0.0.1:8480/".to_owned());
        assert_eq!(
            choose_issuer(&[None, None, None], None, true)
                .unwrap()
                .as_deref(),
            Some(PUBLIC)
        );
        assert_eq!(
            choose_issuer(&[None, None, None], Some("default"), true)
                .unwrap()
                .as_deref(),
            Some(PUBLIC)
        );
        assert_eq!(
            choose_issuer(&[None], Some("default"), false).unwrap(),
            None
        );
        assert_eq!(choose_issuer(&[None], Some("off"), true).unwrap(), None);
        assert_eq!(
            choose_issuer(&[None], Some("https://accounts.example.org"), false)
                .unwrap()
                .as_deref(),
            Some("https://accounts.example.org")
        );
        // --account-server (or the environment) wins over the setting.
        assert_eq!(
            choose_issuer(&[None, dev.clone(), None], Some("off"), true)
                .unwrap()
                .as_deref(),
            Some("http://127.0.0.1:8480")
        );
        assert_eq!(
            choose_issuer(&[None, Some("off".into()), None], None, true).unwrap(),
            None
        );
        assert_eq!(
            choose_issuer(&[None, Some("default".into())], None, false)
                .unwrap()
                .as_deref(),
            Some(PUBLIC),
            "asked for by name"
        );
        assert!(choose_issuer(&[Some("ftp://x".into())], None, true).is_err());
        // An old saved setting or `--account-server` names the old port.
        assert_eq!(
            choose_issuer(&[None], Some("https://ocw.newk.it:44433/id"), true).unwrap(),
            Some(ocw_client::public::PUBLIC_ACCOUNT_SERVER.to_owned())
        );
    }

    #[test]
    fn without_a_server_sign_in_is_off() {
        let dir = std::env::temp_dir().join(format!("ocw-account-off-{}", std::process::id()));
        let mut a = app(None, dir.join("a.json"));
        // (The environment may name a server on a developer's machine.)
        if std::env::var(ENV_SERVER).is_ok() {
            return;
        }
        assert!(run(&mut a, "account signin google").contains("sign-in is off"));
        assert!(access_token(a.world()).is_none());
        assert!(!dir.exists());
    }

    /// End to end: the desktop's Account page and console against the
    /// fake sign-in issuer, in-process (spec §9.1 tests).
    #[test]
    fn signs_in_from_the_console_and_shows_it_on_the_page() {
        let dev = TestIssuer::start().unwrap();
        let dir = std::env::temp_dir().join(format!("ocw-account-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut a = app(Some(dev.issuer.clone()), dir.join("account.json"));
        let wait = |a: &mut App, done: &dyn Fn(&AccountState) -> bool| {
            for _ in 0..400 {
                a.update();
                if done(&a.world().resource::<AccountMenu>().state) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("timed out: {:?}", a.world().resource::<AccountMenu>().0);
        };
        // The page offers what the server's discovery names (9.2 H3).
        for _ in 0..400 {
            a.update();
            if a.world().resource::<AccountMenu>().providers.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(a.world().resource::<AccountMenu>().providers.is_some());
        assert!(a.world().resource::<AccountMenu>().offers_sign_in());
        // Signed out: one generic row (9.1.1, 2026-12-01).
        let rows = ocw_client::account::rows(&a.world().resource::<AccountMenu>().0, true);
        assert_eq!(rows[0].label, "Sign in");
        assert_eq!(
            rows[0].confirm,
            Some(ocw_client::menu::pages::Activate::Command(
                "account signin".into()
            ))
        );
        // The generic sign-in: the server's choice page (no provider in
        // the URL), Google pressed there.
        assert!(run(&mut a, "account signin").contains("sign-in page"));
        wait(&mut a, &|s| matches!(s, AccountState::SignedIn { .. }));
        let url = opened_with(&dev.issuer).expect("the sign-in opened");
        assert!(
            url.starts_with(&format!("{}/authorize?", dev.issuer)),
            "{url}"
        );
        assert!(!url.contains("provider="), "{url}");
        assert!(
            url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"),
            "{url}"
        );
        assert_eq!(
            a.world().resource::<AccountMenu>().status(),
            "Signed in as Ada Rider (Google)"
        );
        let token = access_token(a.world()).expect("a token for the hello");
        assert_eq!(
            dev.verifier().verify(&token, flow::now_s()).unwrap().name,
            "Ada Rider"
        );
        // Kept in the file (the tests' store), private.
        assert!(dir.join("account.json").exists());
        // Signed in: *Manage account* opens the server's account page.
        let rows = ocw_client::account::rows(&a.world().resource::<AccountMenu>().0, true);
        assert_eq!(rows[1].label, "Manage account");
        assert!(run(&mut a, "account manage").contains("/account"));
        assert_eq!(
            opened_with("/account").as_deref(),
            Some(format!("{}/account", dev.issuer).as_str())
        );
        // A provider by name still works (tests, scripts).
        run(&mut a, "account link strava");
        wait(
            &mut a,
            &|s| matches!(s, AccountState::SignedIn { providers, .. } if providers.len() == 2),
        );
        run(&mut a, "account signout");
        wait(&mut a, &|s| *s == AccountState::SignedOut);
        assert!(access_token(a.world()).is_none());
        assert!(!dir.join("account.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spec 9.1.1: `account signin [google|strava|password|--code]` –
    /// `password` opens the server's e-mail sign-in straight away (found
    /// by the e-mail sign-in's run, 2026-12-06: only google and strava
    /// were accepted).
    #[test]
    fn signin_takes_every_way_of_the_spec() {
        let dev = TestIssuer::start().unwrap();
        let dir = std::env::temp_dir().join(format!("ocw-account-pw-{}", std::process::id()));
        let mut a = app(Some(dev.issuer.clone()), dir.join("account.json"));
        let said = run(&mut a, "account signin password");
        assert!(said.contains("opening the E-mail sign-in"), "{said}");
        let mut url = None;
        for _ in 0..200 {
            url = opened_with("provider=password");
            if url.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let url = url.expect("the e-mail sign-in opened");
        assert!(
            url.starts_with(&format!("{}/authorize?", dev.issuer)),
            "{url}"
        );
        run(&mut a, "account cancel");
        assert!(!run(&mut a, "account signin email").contains("opening"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn app_with_args(issuer: &str, file: PathBuf, argv: &[&str]) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, ConsoleCorePlugin))
            .init_resource::<AccountMenu>()
            .insert_resource(crate::Args::parse_from(
                std::iter::once("ocw-desktop").chain(argv.iter().copied()),
            ))
            .add_plugins(AccountPlugin {
                issuer: Some(issuer.into()),
                file: Some(file),
                open_url: Some(test_browser),
                data_dir: None,
            });
        app
    }

    /// Spec 9.2 *Sign-in from the account page*, the desktop: the app kept
    /// Ada's sign-in; started from Bea's account page (`--signin-code`,
    /// then the system's `ocw://signin?code=` link) it is Bea's – Ada is
    /// never shown, her sign-in is ended at the server – and a used code
    /// is refused in plain words, the kept sign-in ended too.
    #[test]
    fn a_sign_in_code_replaces_the_kept_account() {
        use ocw_test_issuer::AppKind;
        let dev = TestIssuer::start().unwrap();
        let dir = std::env::temp_dir().join(format!("ocw-account-code-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("account.json");
        let wait = |a: &mut App, done: &dyn Fn(&AccountState) -> bool, never: &str| {
            for _ in 0..400 {
                a.update();
                let s = &a.world().resource::<AccountMenu>().state;
                if let AccountState::SignedIn { name, .. } = s {
                    assert_ne!(name, never, "the kept account was shown");
                }
                if done(s) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("timed out: {:?}", a.world().resource::<AccountMenu>().0);
        };
        let signed_in = |who: &'static str| move |s: &AccountState| matches!(s, AccountState::SignedIn { name, .. } if name == who);
        // Ada signs in in the app; it keeps her sign-in.
        let mut a = app(Some(dev.issuer.clone()), file.clone());
        run(&mut a, "account signin google");
        wait(&mut a, &signed_in("Ada Rider"), "");
        drop(a);
        let ada = store::TokenStore::File(file.clone()).load().unwrap();
        // Bea has an account (her own sign-in elsewhere).
        dev.set_user(
            ocw_auth::Provider::Google,
            "g-bea",
            "Bea Climber",
            Some("bea.climber@example.org"),
        );
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let bea = flow::AuthClient::new(&dev.issuer, ocw_auth::CLIENT_DESKTOP)
            .sign_in(None, None, &test_browser, &cancel, Duration::from_secs(20))
            .unwrap();
        assert_eq!(bea.name, "Bea Climber");
        // Started with Bea's code: Bea, never Ada.
        let code = dev.new_signin_code(&bea.account_id, AppKind::Desktop);
        let mut b = app_with_args(&dev.issuer, file.clone(), &["--signin-code", &code]);
        // Waiting from the first frame – or Bea already, where the sign-in
        // was quicker than this thread; never signed out, never Ada.
        let first = b
            .world()
            .resource::<Account>()
            .worker
            .as_ref()
            .unwrap()
            .shared
            .lock()
            .unwrap()
            .info
            .state
            .clone();
        assert!(
            matches!(&first, AccountState::Waiting { .. })
                || matches!(&first, AccountState::SignedIn { name, .. } if name == "Bea Climber"),
            "{first:?}"
        );
        wait(&mut b, &signed_in("Bea Climber"), "Ada Rider");
        let kept = store::TokenStore::File(file.clone()).load().unwrap();
        assert_eq!(kept.account_id, bea.account_id);
        let token = access_token(b.world()).expect("Bea's token for the hello");
        let claims = dev.verifier().verify(&token, flow::now_s()).unwrap();
        assert_eq!(claims.name, "Bea Climber");
        // Ada's kept sign-in was ended at the server.
        assert!(matches!(
            flow::AuthClient::new(&dev.issuer, ocw_auth::CLIENT_DESKTOP).refresh(&ada),
            Err(flow::FlowError::SignInAgain(_))
        ));
        drop(b);
        // The system's link: Ada's code, Bea kept → Ada.
        let code = dev.new_signin_code(&ada.account_id, AppKind::Desktop);
        let link = format!("ocw://signin?code={code}");
        let mut c = app_with_args(&dev.issuer, file.clone(), &[&link]);
        wait(&mut c, &signed_in("Ada Rider"), "Bea Climber");
        drop(c);
        // The same code again: refused in plain words, signed out.
        let mut d = app_with_args(&dev.issuer, file.clone(), &[&link]);
        wait(&mut d, &|s| *s == AccountState::SignedOut, "Ada Rider");
        let m = d
            .world()
            .resource::<AccountMenu>()
            .message
            .clone()
            .unwrap_or_default();
        assert!(m.contains("used already or has expired"), "{m}");
        assert!(store::TokenStore::File(file.clone()).load().is_none());
        // Typed in (a kiosk's Settings -> Account, here the console): a
        // device code works in the desktop app too.
        let code = dev.new_signin_code(&bea.account_id, AppKind::Device);
        assert!(run(&mut d, &format!("account code {code}")).contains("signing in"));
        wait(&mut d, &signed_in("Bea Climber"), "Ada Rider");
        // A browser's code is not the desktop's.
        let code = dev.new_signin_code(&ada.account_id, AppKind::Web);
        run(&mut d, &format!("account code {code}"));
        wait(&mut d, &|s| *s == AccountState::SignedOut, "Ada Rider");
        assert!(
            crate::Args::try_parse_from(["ocw-desktop", "ocw://other"])
                .unwrap()
                .signin_code()
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
