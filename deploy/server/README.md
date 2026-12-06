# The deploy server (self-hosted, Debian 13)

A machine of its own for what the public sees (spec 11.6): the **game server**
(`ocw-server` as a systemd service with its voice server, spec 11.5), the **art site** (the OCW Build Diary's own site; its full videos, day
zips and pictures are downloads under `/art/`) and the **downloads** (app
releases, world packages, the art project's files).
It is a new kind of machine in `config/machines.toml`: the role **`deploy`**.

**Nothing is built or tested there.** `scripts/remote.sh` refuses `run` and
`sync` on it (exit 3, also as a deploy), the build dashboard shows only its
health in its own panel, the janitor and `scripts/remote-gc.sh` never clean
it, and `build_machines.py` cannot enable it. The server binary is built on a
build machine (marge) and copied; everything goes there through
`scripts/deploy-server.sh`.

## What the user provides

1. **The machine:** a plain Debian 13 (trixie) server, x86_64 (or aarch64),
   reachable from the internet with a public IPv4 (and IPv6 if you like).
   Size: 2 CPUs and 2 GB of memory are plenty for the game server (it holds
   about 490 MB plus 80 MB for voice); **disk: at least 250 GB, better 500 GB**
   (see *Disk* below).
2. **SSH access once with sudo** (or as root) for the bootstrap: host name or
   IP address, the user name, and the port it answers on now (usually 22).
   Authorize our public key for that user – print it with
   ```bash
   scripts/deploy-server.sh pubkey deploy     # one line "ssh-ed25519 AAAA… ocw-deploy"
   ```
   (`pubkey` reads `config/ssh/<identity_file>.pub` and prints only the key
   type and the key, never a user or host). Append that line to
   `~/.ssh/authorized_keys` of the sudo user (or root) on the server. Make the
   key pair first if it does not exist:
   `ssh-keygen -t ed25519 -N "" -C ocw-deploy -f config/ssh/ocw_deploy_ed25519`.
3. **Domain names and DNS:** an A record (and AAAA, optional) for each name
   pointing at the server – the game server's name (required, e.g.
   `play.example.org`), the art site's (e.g. `art.example.org`) and the
   downloads' (e.g. `files.example.org`); and an e-mail address for Let's
   Encrypt's notices. Caddy gets the certificates by itself once DNS points
   at the machine (port 80 must reach it).
4. **Open ports** in any firewall in front of the machine (a provider's
   panel): TCP **22** (until the switch) and the new **SSH port** (e.g. 2222),
   TCP **80** and **443**, UDP **443** (HTTP/3), UDP **47800** (game, QUIC) and
   **47801** (browser app, WebTransport), TCP **7880** (voice signalling for
   the desktop app), TCP **7881** and UDP **7882** (voice media). The
   bootstrap opens the same in the machine's own firewall (nftables) and
   drops everything else.
5. Later, optionally: the adsb.lol key for live aircraft (spec 18J Q12),
   entered with `set-secret` (it stays on the server).

## Adding it: one entry, one command

1. Fill in the `deploy` entry of `config/machines.toml` (the documented
   template is the last entry of `config/machines.example.toml`): `host`,
   `port` (the SSH port after the bootstrap, e.g. 2222), `user` (the deploy
   account the bootstrap creates, e.g. `ocw`), `identity_file`,
   `bootstrap_user` / `bootstrap_port` (the sudo account and port you were
   given), the domains, `acme_email`, and set `enabled = true` (until then the
   entry is a placeholder and nothing tries to reach it).
2. Check it and record the host key:
   ```bash
   scripts/deploy-server.sh check deploy        # every field: set / default / BAD (names only)
   scripts/deploy-server.sh trust-host deploy   # shows the fingerprints, asks, writes config/ssh/known_hosts
   ```
3. Bootstrap:
   ```bash
   scripts/deploy-server.sh bootstrap deploy --dry-run   # only the plan
   scripts/deploy-server.sh bootstrap deploy             # plan, asks, then applies with sudo
   ```
4. The game server, its world and the files:
   ```bash
   scripts/deploy-server.sh build deploy                 # on marge: ocw-server + livekit-server + SHA256SUMS
   scripts/deploy-server.sh deploy deploy ~/tmp/ocw-deploy/<bundle>
   scripts/deploy-server.sh deploy-world deploy data/pilot/liechtenstein.ocwpkg --use liechtenstein.ocwpkg
   scripts/deploy-server.sh art-sync deploy
   scripts/deploy-server.sh art-prune deploy --dry-run   # what was withheld after it went out
   scripts/deploy-server.sh publish-release deploy ~/ocw-release-0.2.7
   scripts/deploy-server.sh publish-worlds deploy ~/ocw-release-0.2.7
   scripts/deploy-server.sh status deploy
   ```

## Behind a router: forwarded ports and the DNS challenge

A machine at home (or behind any NAT firewall) often cannot get the
standard ports. The kit covers this case with three settings of the entry
(commented examples in `config/machines.example.toml`). It was set up this
way first, on 2026-11-29: the router forwards an outside SSH port to sshd's
22, outside TCP 44433 to Caddy's 443, the game and voice ports one to one,
and neither 80 nor 443 from outside.

| Setting | Meaning |
|---|---|
| `port` + `ssh_listen_port = 22` | We connect to `port` (the router's outside port); sshd really listens on 22. With `ssh_listen_port` given, the bootstrap **never moves sshd** and has no old port to close; the firewall and fail2ban use 22. No `bootstrap_user` is needed when `user` has sudo. |
| `public_https_port = 44433` | The public reaches HTTPS on 44433 (forwarded to 443). Every public URL carries it: the voice URL in `/join.json` (`wss://GAME_DOMAIN:44433`, through Caddy to the join endpoint and LiveKit), `latest.json` links; Caddy still listens on 443 inside. HTTP/3 is off (its `Alt-Svc` would name 443) and UDP 443 stays closed. |
| `acme_challenge = "dns-netcup"` | Let's Encrypt checks the names by **DNS** (TXT records through netcup's DNS API), so **no inbound port is needed** – neither 80 (HTTP-01) nor 443 (TLS-ALPN, which cannot work through 44433). Port 80 stays closed. |

**`public_host` behind a router:** the machine may resolve its own domain
to its LAN address (the router's local DNS). The join link and the
WebTransport URL would then name a private address – useless from the
internet, and refused by browsers from a public page
(`ERR_BLOCKED_BY_LOCAL_NETWORK_ACCESS_CHECKS`). Set `public_host` to the
public IPv4 (the domain's A record at its authoritative name servers) and
run `scripts/deploy-server.sh session MACHINE`; `ocw-start` refuses a
private address it found by itself and says so in the journal.

The URLs: the home page `https://GAME_DOMAIN:44433/`,
`https://GAME_DOMAIN:44433/join.json`, the status page
`https://GAME_DOMAIN:44433/status`, `https://ART_DOMAIN:44433/`,
`https://FILES_DOMAIN:44433/`. The join link (`ocw://IPV4:47800?…`) and
WebTransport (`https://IPV4:47801`) go straight to UDP and do not change.

**The DNS challenge: acme.sh, not a custom Caddy.** Two ways were weighed: a
Caddy built with the `caddy-dns/netcup` module (xcaddy on marge) or Debian's
Caddy with acme.sh's `dns_netcup` hook. acme.sh is used: its hook (3.1.6,
pinned, SHA-256 checked) supports **both** netcup APIs – the new REST API
(`api.netcup.com`, 64-character keys without a password) and the legacy CCP
API (key, password, customer number) – while `libdns/netcup` (and so
`caddy-dns/netcup` v1.0.0) only knows the legacy one; Debian's Caddy keeps
its security updates through unattended-upgrades; nothing is built or
replaced on the server. It is a little more to run (a renewal timer, a
certificate handed to Caddy), and that part is small:

- `/usr/local/lib/ocw/ocw-acme` (root): `issue [--staging]`, `renew`, `ready`,
  `status`. **One certificate for all three names** (ECDSA P-256) in
  `/etc/ocw/certs/{fullchain,key}.pem` (`root:caddy`, the key 0640);
  acme.sh's account and state in `/etc/ocw/acme/` (root 0700), the staging
  test's in `/etc/ocw/acme-staging/`; no cron job of acme.sh's own.
- `ocw-acme.timer` (daily): `acme.sh --cron` renews when due (30 days before
  the end) and reloads Caddy.
- Caddy: `auto_https off`, each site `https://NAME:443` with `tls` on those
  files; a drop-in (`caddy.service.d/ocw.conf`) starts it only once the
  certificate exists (`ExecStartPre=ocw-acme ready`) – **until then nothing
  is served on 443** (no self-signed fallback) – and runs it without
  `--environ` (that would print its environment to the journal).
- **The credentials** live only in `/etc/ocw/acme.env` (root:root 0600,
  created with commented placeholders, never overwritten; only `ocw-acme`
  reads it): `NC_Apikey`, `NC_Apipw`, `NC_CID`, `NC_Apikey_Legacy`. On deb
  they are in `config/secrets.toml [netcup]` (example:
  `config/secrets.example.toml`); `scripts/deploy-server.sh set-secret MACHINE
  --from-config` sends them (stdin to the root helper, never printed).

```bash
scripts/deploy-server.sh set-secret ocw --from-config   # [netcup] → /etc/ocw/acme.env
scripts/deploy-server.sh certs ocw --staging            # Let's Encrypt staging: a test, nothing installed
scripts/deploy-server.sh certs ocw                      # the real certificate; Caddy starts
scripts/deploy-server.sh certs ocw --status
```

**Which netcup key works:** a REST API key (64 characters) only manages
domains whose DNS netcup's REST API manages (`isDnsManaged`, i.e. on
netcup's CloudDNS). For a domain on netcup's classic DNS
(`root-dns` / `second-dns` / `third-dns.netcup.net`) the challenge needs the
legacy CCP API: a legacy API key with the account's API password and the
customer number (`api_key` = the legacy key, or `api_key_legacy` next to a
REST key, plus `api_password` and `customer_number`). Moving the domain to
CloudDNS in the CCP makes the REST key enough.

## The commands

| Command | What it does |
|---|---|
| `check MACHINE` | Lists the entry's fields as set / default / BAD with the reason – never a value. Exit 1 when something is missing or the entry is not set up. |
| `pubkey MACHINE` | The public key to authorize (type and key, our own comment). |
| `trust-host MACHINE` | `ssh-keyscan` on the bootstrap port and the SSH port; shows the SHA-256 fingerprints (compare them with the server's console), asks, appends to `config/ssh/known_hosts`. |
| `render MACHINE OUT` / `render --example OUT` | Writes the rendered kit (below) to a folder to read it. |
| `bootstrap MACHINE [--dry-run] [--yes]` | Copies the kit to the server, runs `bootstrap.sh plan` (no change, no root: what it would do, step by step), asks, runs `bootstrap.sh apply` with sudo (it may ask for the sudo password), then logs in on the new SSH port as the deploy user and the bootstrap user and only then runs `close-old-ports`. Idempotent: run it again after any change of the entry or the kit. |
| `build MACHINE [--on BUILDER] [--out DIR]` | Builds `ocw-server` (release, `--locked`) for the server's `arch` on the build machine (`build_machine`, default marge; aarch64 needs the `aarch64-unknown-linux-gnu` target and its linker there), adds the pinned `livekit-server` (`scripts/fetch-livekit-server.sh`, checksum-checked), writes `SHA256SUMS` and the bundle id (`VERSION-COMMIT-TIME`), fetches it to `$TMPDIR/ocw-deploy/<id>/` and checks it. |
| `deploy MACHINE DIR` | Sends the bundle to `server/bin/<id>/` (checked here, then there), makes it `current` – the one before becomes `prev` – restarts `ocw-server`, waits for `/join.json`; if it does not come up it goes back to the previous bundle by itself. Keeps the 5 newest bundles (never current or prev). |
| `rollback MACHINE` | Swaps `current` and `prev`, restarts. |
| `deploy-world MACHINE PKG... [--use NAME]` | Sends packages with their manifest and the route files the manifest names to `incoming/`, checks them there, moves them into `worlds/live/` (a replaced file stays as `NAME.prev`); `--use` makes it the session's world (`config/server.env` `OCW_WORLD`) and restarts. |
| `rollback-world MACHINE NAME` | The `.prev` files of a package back in place, restarts. |
| `set-secret MACHINE NAME\|--from-config` | Reads a value without echo and writes it into `/etc/ocw/secrets.env` through the root helper `ocw-secret` (only `OCW_ADSB_LOL_KEY`, `OCW_LIVEKIT_API_KEY`, `OCW_LIVEKIT_API_SECRET`); restarts what uses it. `OCW_GOOGLE_CLIENT_SECRET` goes to `/etc/ocw/accounts-secrets.env` (root 0600) and restart only `ocw-accounts`, never the game server. `NC_Apikey`, `NC_Apipw`, `NC_CID`, `NC_Apikey_Legacy` (netcup's DNS API) go to `/etc/ocw/acme.env` (root 0600) instead; `--from-config` sends those set in deb's `config/secrets.toml [netcup]`. A value already set is left alone (nothing restarted). The value is never on a command line or printed. |
| `livekit-keys MACHINE` | With `voice = "livekit"`: fixed LiveKit keys made on the server into `/etc/ocw/secrets.env` (never shown); restart `livekit` and `ocw-server` afterwards. |
| `session MACHINE` | The entry's `world`, `server_args`, `route` and `public_host` into the server's `config/server.env` (the bootstrap writes it only once), then a restart that waits for `/join.json`. |
| `certs MACHINE [--staging\|--status]` | With `acme_challenge = "dns-netcup"`: the certificate for all the machine's names by the DNS challenge (`ocw-acme`): `--staging` against Let's Encrypt's staging CA (a test, nothing installed), else the real one, installed for Caddy, which starts then; `--status` its state. |
| `art-sync MACHINE [--art DIR] [--plan FILE] [--files\|--site] [--dry-run]` | From OCW-ART (`../OCW-ART`, `OCW_ART_DIR`) its publish plan (`build-history/.work/server/publish.json`, written by `diary.py publish` / `stage`: per folder each file's local path, size and SHA-256 – only privacy-checked days, never a withheld file): `days/`, `videos/`, `gallery/` and `media/DAY/` to `www/files/art/AREA/` (each file checked here, sent, checked there; then the folder's `SHA256SUMS`, an `index.html` per folder and per day by `ocw_site.py art-index`, and `MANIFEST.tsv`), and the built site (`--delete`) to `www/art/site/`. `--files` / `--site`: only that part. OCW-ART's `make publish` runs it (ART-PROJECT 6.4). |
| `art-prune MACHINE [--art DIR] [--withheld FILE] [--not-in-plan [--plan FILE]] [--dry-run]` | Deletes from `www/files/art/` what OCW-ART no longer publishes – `art-sync` never deletes, so a file published before it was withheld stays served until this runs: every file named in OCW-ART's `build-history/withheld.txt` (`DAY/name`, a comment after the name allowed), matched by its day folder and name in every area (`media/DAY/`, and `gallery/`, `days/`, `videos/` where a day folder holds it); with `--not-in-plan` also the files of `media/`, `gallery/` and `days/` the publish plan does not name (an area the plan leaves empty is never emptied; `videos/` never). Then each touched folder's `SHA256SUMS` without them (a media day left empty goes with its index), `MANIFEST.tsv` and the indexes again (`ocw_site.py art-index`), as `art-sync` writes them. `--dry-run`: each path with its size and reason, the counts and MB per area and how many of the withheld files are on the server – nothing changed. Output masked as everywhere in the kit. |
| `publish-release MACHINE DIR [--version X.Y.Z] [--no-latest]` | A release folder (`~/ocw-release-X.Y.Z`, with the `SHA256SUMS` of `make release-publish`) to `www/files/releases/vX.Y.Z/`; then `releases/latest.json` and `index.json`, and the home page sent again with the new version in its download links (`home-sync`). |
| `home-sync MACHINE [--version X.Y.Z] [--dry-run]` | The home page of the game domain (spec 9.2 H1): built here by `deploy/server/home/build.py` (the pictures of `media.toml` fetched once from the art site into `~/.cache/ocw/home-media/`, checked by SHA-256; the page refused when its check finds a problem), sent to `www/home/` (rsync `--delete`, the filled-in legal pages kept), checked there against its `SHA256SUMS`, then the legal pages filled in from `config/home.toml` (`ocw_site.py home-legal`). The version: the README's latest release unless given. It ends with `fonts-sync`. See *The home page*. |
| `web-deploy MACHINE DIR [--id ID] [--dry-run]` | The browser app (spec 11.6 *Browser app*, 14 Phase 10 B8): an assembled preview site (`make web-preview web-preview-xr web-preview-site` → `target/web-preview-site/`: both modules, `xr/`, `config.json`, `credits.html` and the preview-signed worlds under `worlds/`) to `www/ride-sites/ID/` – ID is the commit its `config.json` names and a hash of its file set, so the same files resume the same deploy. The new folder is first filled there with hard links to the current site (`ocw_site.py web-seed`: rsync then sends only what changed and writes a changed file anew, so the live site is never touched), the files are checked here and sent (`--partial-dir`, resumable), checked there against the set's `SHA256SUMS`, then `web-activate` hashes every file again, removes what the set does not name and points `www/ride` – what Caddy serves at `https://GAME_DOMAIN/ride/` – at it in one step (a symlink replaced by `rename`); the one before stays as `www/ride.prev`; 3 older sites are kept. `--dry-run`: the plan and rsync's list of what differs from the live site (`rsync -n`), nothing changed there. The Caddy route reaches an existing server with `accounts-setup` (`ocw-caddy-route`). |
| `web-rollback MACHINE` | Swaps `www/ride` and `www/ride.prev` (no restart: the next page load gets the other site). |
| `fonts-sync MACHINE [--dry-run]` | The headings' fonts (spec 3.2.7 *Brand font*) to `www/fonts/`, served at `https://GAME_DOMAIN/fonts/` (Caddy's `handle /fonts/*`: font types, a week's cache, CORS only for the browser preview's origin `https://newkit.github.io`): the open fallback `Oswald-Bold.ttf` from the repo and, where deb has them, the licensed brand font's files from the main checkout's git-ignored `config/fonts/brand/` (`scripts/brand-font.sh build`; never committed, never on GitHub; names printed, never contents); rsync `--delete`, checked there against their `SHA256SUMS`. The route reaches an existing server's Caddyfile with `accounts-setup` (`ocw-caddy-route`) or the bootstrap. |
| `home-imprint MACHINE [--set KEY=VALUE]... [--from FILE]` | The operator's details for the imprint and the privacy pages into the server's `config/home.toml` (`[imprint]`: `name`, `street`, `postcode_city`, `country`, `managing_directors`, `register_court`, `register_number`, `vat_id`, `email`, `phone`; each value on ssh's stdin, never printed; an empty value removes a key), then the legal pages filled in again; prints the keys still missing. `email` is shown **only as an image**: rendered here with ffmpeg's `drawtext` (DejaVu Sans) into `imprint-contact.png` / `imprint-contact-dark.png` and sent to `www/home/` (refused, nothing set, when ffmpeg or `drawtext` is missing – never a text fallback). `phone=none` leaves the telephone line out. |
| `publish-worlds MACHINE DIR [--set NAME] [--no-latest]` | The world files of a folder's `SHA256SUMS` (`ocw-world-*.zip`, `*-osm-source.zip`, packages, manifests, routes, `*.latest`, `preview-worlds.json` – a release folder or `target/web-preview-worlds/release/` fetched from marge) to `www/files/worlds/NAME/` (NAME: the version in the zip names, else the folder's name); then `worlds/latest.json`. |
| `publish-grid MACHINE DIR [--dry-run] [--no-latest]` | A signed version of the global grid (spec 4.7.4 S-3e) to `www/files/worlds/grid/`: checked here, the files not there yet sent by their SHA-256, checked there, the version made as one folder of hard links renamed into place, `latest` moved last. See *The global grid*. |
| `rollback-grid MACHINE [--to VERSION]` | `worlds/grid/latest` back to the version before (or VERSION). |
| `status MACHINE` | The kit's services, certificates (days left, per role), whether `/join.json` answers, the current / previous bundle and the world, the last syncs, the newest backup, "reboot required", disks and units. |
| `backup MACHINE [--fetch DIR]` | Makes a backup now and copies it to deb (`~/ocw-deploy-backups/MACHINE/`, 0700, on disk – never `/tmp`); with `accounts = "on"` also the accounts' age-encrypted backup (refused there while no age public key is set). |
| `mail-setup MACHINE [--dry-run] [--yes]` | A send-only Postfix on the loopback interface – `mail = "relay"`: through the authenticated SMTP relay (its password from deb's `config/secrets.toml [mail_relay]`, refused while a placeholder); `mail = "send"`: delivering itself with DKIM signing (OpenDKIM; the key made there). The plan first (no secret in it), then – asked – `mail-setup.sh apply` with sudo. Idempotent. See *Outgoing mail*. |
| `mail-dns MACHINE [--dry-run] [--verify-only] [--wait S]` | With `mail = "relay"`: nothing to do (says so). With `"send"`: the sender domain's SPF, DKIM and DMARC TXT records through netcup's API (deb's `config/secrets.toml [netcup]`): reads the zone and saves it to `/home/claude/tmp/netcup-dns-backups/` (0600, never printed), adds or updates only these three records, never deletes; then `dig` against netcup's authoritative servers and public resolvers (`--wait`: up to S seconds for them). `--dry-run` prints the planned records (no addresses). |
| `mail-inbox MACHINE [--last N] [--show ID]` | Receiving (`mail_imap = "on"`, set up by `mail-setup`; the IMAP password from deb's `config/secrets.toml [mail_imap]`): the last N (default 20) fetched messages – ID, date, masked sender (`a***@domain`), subject, `[bounce]` – never a body; `--show ID` one message's plain-text body. See *Receiving*. |
| `mail-test MACHINE --local \| --to ADDR` | `--local`: `postfix check`; relay: the relay settings, the login file (root 0600, never shown) and the sender rewriting; send: `opendkim-testkey` (the key in DNS matches the server's), and a mail to `root@localhost` whose DKIM signature is read back – nothing leaves the machine. `--to ADDR`: one real test mail, then Postfix's log lines for it (addresses masked). |
| `accounts-setup MACHINE [--dry-run] [--yes]` | With `accounts = "on"`: PostgreSQL 17 (socket only, peer authentication), the `ocw-accounts` unit, `/etc/ocw/accounts.toml`, the secrets file, the encrypted backup and the Caddy route `/id/*` (see *Accounts*); Google's client id and secret from deb's `config/secrets.toml [google_oauth]` (the secret only on ssh's stdin, after apply). The plan first (no root, no secret; the Caddyfile's change shown as a diff), then – asked – `accounts-setup.sh apply` with sudo. Idempotent. |
| `accounts-deploy MACHINE DIR [--dry-run]` | The `ocw-server` of a `build` bundle as the accounts service: to `accounts/bin/<id>/` (checked on both sides), made `current` (the one before becomes `prev`), `ocw-accounts` restarted, its discovery awaited – back to the previous binary when it does not come up. Never touches the game server. `--dry-run`: the bundle checked here, nothing sent. |
| `accounts-rollback MACHINE` | The previous accounts binary back, restarted. |
| `accounts-restore-test MACHINE` | The accounts database dumped and restored into a scratch database there, every table's rows compared; nothing kept (works without the age key). |

**Every transfer** is rsync over ssh with the entry's port and key,
resumable (`--partial-dir`; an interrupted sync goes on where it stopped)
and atomic per file (`--delay-updates`). A set is **checked by SHA-256 on
both sides**: here before it is sent (a file that does not match its
`SHA256SUMS` is never sent; a cache in `~/.cache/ocw/deploy-verified/`
skips files already checked), and on the server afterwards
(`kit/ocw_site.py verify`, with its own cache) – a file that arrived damaged
is deleted there, so the next run sends it again; the set's `SHA256SUMS` is
written last, only when everything matched. Output from the server is
masked (host, users, domains, addresses).

**A non-standard SSH port** is used everywhere: the entry's `port` goes to
every `ssh` (`-p`), rsync's `-e`, `remote.sh` (`ssh`, `fetch`, `put`) and the
dashboard's health poll; `bootstrap_port` only for the first contact.

## The bootstrap (`bootstrap.sh`)

Each step checks first and does only what differs (`plan` prints `[ok]` or
`[do]` per step; `apply` prints `[done]`):

1. **Packages:** dbus (systemctl for the health report without root), caddy, nftables, fail2ban, unattended-upgrades,
   apt-listchanges, rsync, curl, openssl, python3, logrotate, sudo, iproute2.
2. **Users:** the service user (`service_user`, system, no login; the game
   server runs as it) and the deploy user (`user`: our key authorized; sudo
   only for `systemctl restart|start|stop ocw-server`, `restart livekit`,
   `reload caddy`, `start ocw-backup.service|ocw-health.service` and the
   `ocw-secret` helper).
3. **Directories** under `data_root` (default `/srv/ocw`):

   | Path | Owner | What |
   |---|---|---|
   | `server/bin/<id>/`, `server/current`, `server/prev` | deploy | server bundles (`ocw-server`, `livekit-server`, `SHA256SUMS`) |
   | `worlds/live/` | deploy | the session's packages, manifests, routes (`*.prev`) |
   | `config/server.env` | deploy | the session: `OCW_WORLD`, `OCW_SERVER_ARGS`, … |
   | `www/art/site/` | deploy | the art site |
   | `www/files/{releases,worlds}/` | deploy | the downloads |
   | `www/files/art/{days,videos,gallery,media}/` | deploy | the art project's files (art-sync) |
   | `tls/` | service, 0700 | the game server's identity (QUIC certificate, WebTransport certificate) |
   | `home/`, `state/` | service | the server's data dir; `web-info.json`, `public-stats.json`, `health.json` |
   | `state/syncs/` | deploy | the last syncs (status, dashboard) |
   | `backups/` | root:deploy 0750 | the daily backups |
   | `incoming/`, `kit/` | deploy | uploads in progress, `ocw_site.py` |

4. **Files** rendered on the coordinator from the entry (`files.list`):
   `/etc/ocw/site.env` (the machine's settings, no secret),
   `/etc/ocw/secrets.env` (root:service 0640, created once with commented
   placeholders, never overwritten), the units `ocw-server.service`,
   `ocw-health.{service,timer}` (every 5 min), `ocw-backup.{service,timer}`
   (daily 03:30), `livekit.service` (only with `voice = "livekit"`), the
   Caddyfile, fail2ban's `jail.d/ocw.conf` (sshd from the journal, nftables
   bans), unattended-upgrades (daily; reboot by `auto_reboot`), journald (at
   most 1 GB, a month), logrotate for the voice server's logs, the sudoers
   drop-in (checked with `visudo`), and `/usr/local/lib/ocw/` (`ocw-start`,
   `ocw-health`, `ocw-backup`, `ocw-secret`; root-owned, so the deploy user
   cannot change what root or the service runs).
5. **SSH on its port:** sshd listens on the new `port` *and* the old one
   (`/etc/ssh/sshd_config.d/ocw-port.conf`, checked with `sshd -t`, the old
   file back on an error; when `ssh.socket` is in use instead of
   `ssh.service`, the ports are `ListenStream`s in
   `/etc/systemd/system/ssh.socket.d/ocw-port.conf`). It checks that sshd
   listens on each port afterwards.
6. **Firewall (nftables):** input dropped except SSH (the ports sshd
   listens on), 80/443 TCP, 443 UDP, 47800/47801 UDP, 7880/7881 TCP, 7882
   UDP; ICMP; established connections. It refuses to load the rules unless
   sshd listens on every SSH port they open (so the session keeps a way in),
   checks them with `nft -c` first and keeps the original
   `/etc/nftables.conf` as `.ocw-orig`. ufw or firewalld active: it stops.
7. **Services** enabled and started; Caddy's config checked with `caddy
   validate` before a reload.

**The SSH port switch is safe against lock-out:** `apply` keeps the old port
open; `deploy-server.sh` then logs in on the new port (as the deploy user
and as the bootstrap user); only when both work it runs `close-old-ports`
(sshd and the firewall on the new port only). If the login fails (e.g. a
provider firewall in front), the old port stays open and it says so.

## How the game server runs

`/usr/local/lib/ocw/ocw-start` starts `server/current/ocw-server` with the
these arguments (`OCW_SERVER_ARGS` can add `--no-gso` /
`--no-mtu-discovery` for a host whose UDP path needs them): `--listen
0.0.0.0:47800 --webtransport 0.0.0.0:47801 --tls-dir DATA/tls
--web-info-file … --join-http 127.0.0.1:8080 --public-stats-file …
--world DATA/worlds/live/$OCW_WORLD --voice-public-host <public IPv4>
--voice-ports 7880,7881,7882 --voice-public-url wss://GAME_DOMAIN` and
`OCW_SERVER_ARGS` (default `--bots 10 --echo-bot`). Every other
variable of its environment is dropped by name; only `OCW_ADSB_LOL_KEY`,
`OCW_LIVE_AIR_OFFLINE` (and the LiveKit keys with `voice = "livekit"`) pass,
by the environment, never as an argument. The unit is hardened
(`ProtectSystem=strict`, writes only to `tls/`, `home/`, `state/`).

**TLS:** Caddy ends HTTPS for the game domain with a Let's Encrypt
certificate and passes the game server's paths to the join endpoint on
127.0.0.1:8080: `/join.json` (the WebTransport URL with the certificate
hashes, the voice URL, the world), `/stats.json`, the status page's
`/_ocw/` files, LiveKit's `/rtc…` and `/twirp/…` and every request with an
`Upgrade` header (the voice WebSocket, which the join endpoint hands on to
LiveKit – one TLS port for both); `/status` is rewritten to the join
endpoint's `/` (the status page); everything else is the home page (*The
home page*).
**WebTransport and QUIC keep the server's own
certificates** (`tls/`): QUIC's fingerprint is in the `ocw://` join links
(kept across restarts and in the backup); WebTransport's is valid for 13
days, renewed by the server, and pages learn its hash from `/join.json`.

**Voice:** `voice = "bundled"` (default): the game server starts
the bundled `livekit-server` (in the bundle, next to `ocw-server`) with fresh
keys at every start – no secret anywhere. `voice = "livekit"` (spec 11.6
Q2 (b), what `ocw` runs): a `livekit.service` of its own with **fixed keys**:

- `scripts/deploy-server.sh livekit-keys MACHINE` makes them **on the server**
  (`openssl rand`: a key `OCW` + 12 hex digits, a 64-hex-digit secret), kept
  in shell variables and handed to `ocw-secret` on stdin – never printed,
  never on a command line, never on deb – into `/etc/ocw/secrets.env`
  (`OCW_LIVEKIT_API_KEY`, `OCW_LIVEKIT_API_SECRET`). Run it once, then
  restart `livekit` and `ocw-server` (`ocw-secret --no-restart` leaves that
  to you, so the game server restarts only once).
- `/usr/local/lib/ocw/ocw-livekit` starts the bundle's pinned
  `livekit-server` (1.13.10) with the keys in its environment
  (`LIVEKIT_KEYS`, every other variable dropped) and `/etc/ocw/livekit.yaml`:
  signalling TCP 7880, ICE TCP 7881, media UDP 7882, the public address for
  media (`node_ip` = `public_host`, else STUN), the LAN address too, no TURN,
  rooms kept 5 min when empty – the bundled one's settings.
- The game server joins it with `--livekit-url` = the **public** voice URL
  (`wss://GAME_DOMAIN[:public_https_port]`): an external LiveKit has one URL
  for every grant, so it must be the one riders from the internet reach;
  Caddy and the join endpoint pass `/rtc` on to 127.0.0.1:7880 as before.
- `/etc/sysctl.d/60-ocw-voice.conf` raises the UDP buffers to 5 MB (LiveKit
  warns below that).


## The art site and the downloads

`art_domain`: the OCW Build Diary's site (OCW-ART ART-PROJECT 6.4: a home
page with the diary video, a page per day with its video, pictures, clips
and journal; pages 5 min, thumbnails and web copies a day), with a
`Content-Security-Policy` that allows images and media only from the site
itself and `files_domain` – no tracking, no third-party fonts or scripts.
Its files are on `files_domain` under `/art/` (since 2026-11-30, when
everything moved off GitHub): `days/` (the day zips, `index.md`),
`videos/` (the day videos and `ocw-build-diary.mp4`), `gallery/` (the
gallery zips), `media/DAY/` (every published picture, video and sound),
each with its `SHA256SUMS` and a plain `index.html` (`media/DAY/` too), and
`MANIFEST.tsv` (every file's size, SHA-256, source and URL); a day's cache,
the indexes, `MANIFEST.tsv` and the growing diary video 5 minutes,
revalidated.
`files_domain`: `/releases/vX.Y.Z/…` and `/worlds/SET/…` (a day – a
worlds-only update may replace a version's files), `latest.json`,
`index.json` and every `SHA256SUMS` with `Cache-Control: no-cache`; JSON with
`Access-Control-Allow-Origin: *`. Byte ranges (video seeking, resumed
downloads) are served by Caddy's `file_server` for every file.

`latest.json` (per area) names the newest version with each file's name,
size, SHA-256 and URL; `index.json` lists all. The apps do not read it yet –
how they could switch is spec 11.6 Q5.

### The global grid (`/worlds/grid/`, spec 4.7.4 S-3e)

`publish-grid MACHINE DIR` sends a signed grid version (`world-builder grid`
+ `grid-root --key`; DIR is the version's folder with `root.json`, or the
grid folder whose `latest` names one) to `www/files/worlds/grid/`:

| Path | What | Cache |
|---|---|---|
| `objects/AA/SHA256` | every tile, graph block and L1 / L2 file, once by its SHA-256 (not served) | – |
| `manifests/SHA256.json` | the block manifests of every version (named by their hash) | a year, immutable |
| `VERSION/root.json` | the signed root | `no-cache` |
| `VERSION/manifests` | a link to `../manifests` | |
| `VERSION/tiles/…`, `blocks/…`, `lod/…` | hard links into `objects/` – the paths the manifests name | a year, immutable |
| `latest` | the newest version's name (`text/plain`) | `no-cache` |
| `versions.json` | every version there, newest first, which one is latest | `no-cache` |

Order: every file checked here against its manifest (the root must be
signed; a file that differs stops the run before anything is sent), the
new objects and manifests sent (`rsync --ignore-existing`: a file unchanged
since an earlier version is never sent again), every object of the version
checked there (a damaged one deleted, sent again by the next run), the
version made there as a folder of hard links that is renamed into place
(it appears whole or not at all; a version that is there with another root
is refused – a version never changes), then `latest` written beside and
renamed over the old one (its moves in `.latest-history`). `--dry-run`
prints the plan and how many files and MB would be sent, and changes
nothing. `rollback-grid MACHINE [--to VERSION]` moves `latest` back to the
version before (or to VERSION); versions are never deleted by it.

The browser app at `/ride/` is cross-origin isolated: the grid's paths send
`Access-Control-Allow-Origin: *`, `Cross-Origin-Resource-Policy:
cross-origin`, expose `Content-Range` and answer the `Range` preflight
(`OPTIONS`, 204). The JSON (root, manifests, `versions.json`) is compressed
(the site's `encode zstd gzip`; a full 64 km square's manifest is about
1.9 MB raw); the tiles and blocks are served as they are, so their byte
ranges stay ranges of the file. The dot files (`.incoming/`,
`.latest-history`, the verify caches, rsync's partial folders) and
`objects/` answer 404.

The catalogue lists the versions: `world-builder catalogue TREE --key KEY`
adds every signed `TREE/grid/VERSION/root.json` (the same layout) as
`grid.versions` with `grid.latest`; `publish-worlds MACHINE TREE --packages`
refuses a catalogue that names a grid version not published yet. So the
order is `publish-grid` first, then the catalogue.

## The home page

The root of `game_domain` is the project's home page (spec 9.2 H1): a static
site from `deploy/server/home/` – `build.py` (the page, `home.css`,
`home.js` for the public server's riders from `/stats.json`, the logo),
`media.toml` (the pictures: only media the OCW Build Diary has published,
its 1280 px web copies, each with its SHA-256 and alt text) and the legal
texts `imprint.html.in` (the German Impressum with an English translation),
`privacy.html.in` and `datenschutz.html.in` (drafts). `home-sync` builds it
here and sends it to `DATA_ROOT/www/home/`; the legal pages go as
`NAME.tmpl.html` with `{{key}}` placeholders and are filled in on the server
from `DATA_ROOT/config/home.toml` (`home-imprint`), so the operator's
details are kept in the server's config, not in git; a missing detail shows
as `[to be filled in by OPERATOR: …]`. **The contact e-mail is never text**
(the user's choice, 2026-11-30): `home-imprint` renders it on the
coordinator with ffmpeg's `drawtext` as two small PNGs (16 px text at 2x in
the page's colours: `imprint-contact.png` light, `imprint-contact-dark.png`
dark, picked by `prefers-color-scheme` in a `<picture>`; plain PNGs without
text chunks), and the pages show them wherever they name the e-mail, with
`?v=HASH` and an alt text that does not contain the address ("E-Mail-Adresse
(als Bild)" / "e-mail address (as an image)") – no `mailto:`, nothing in the
HTML source. The address stays only in the server's `home.toml`; `home-sync`
keeps the images; a page whose image is missing shows a placeholder.
`phone = "none"` leaves the telephone line out (`{{#phone}}…{{/phone}}` in
the templates). A local preview with made-up details:
`python3 deploy/server/home/build.py OUT --legal FILE` (a `home.toml`).

Caddy serves `/imprint`, `/privacy`, `/datenschutz` from `NAME.html`
(`try_files {path} {path}.html`), answers 404 for the templates and
`SHA256SUMS`, and sends `Content-Security-Policy: default-src 'self'; …`
(no inline script or style, nothing from another site), `Referrer-Policy`,
`X-Content-Type-Options: nosniff`, a `Permissions-Policy` turning off camera,
microphone and location; pages 5 minutes, pictures a day in the cache. No
cookies. The game domain's access log (`/var/log/caddy/game.log`) keeps the
client address masked (IPv4 /24, IPv6 /48) and leaves LiveKit's
`access_token` out of the logged URI. `/id/…` is reserved for the accounts
service (9.2 H2), `/ride/` for the browser app (below).

## The browser app (`/ride/`)

Since 2026-12-06 the browser app's home is `https://GAME_DOMAIN[:PORT]/ride/`
(spec 11.6 *Browser app*, 9.2 Q8 (a), 14 Phase 10 B8; the user: "use the
deploy server now as default"); GitHub Pages (`https://newkit.github.io/OCW/`)
stays as a mirror built from the same commit by the *Web preview* workflow.
The site is the preview site `make web-preview-site` assembles – the WebGPU
and WebGL 2 modules, the WebXR build at `xr/`, `config.json` (the public
server's join info, voice and sign-in), `credits.html` and the worlds,
signed with the web preview's root, at `worlds/` – byte for byte the files
GitHub Pages gets: every path is relative, so the worlds' signatures and
the page work under `/ride/` as under `/OCW/`. `web-deploy` sends it (above).

Caddy's `handle /ride/*` (in the game site, before the home page; `redir
/ride /ride/ 308`) serves `DATA_ROOT/www/ride` with the headers `make
web-serve` sends: `Cross-Origin-Opener-Policy: same-origin`,
`Cross-Origin-Embedder-Policy: require-corp` and
`Cross-Origin-Resource-Policy: same-origin` (the page is cross-origin
isolated), `application/wasm` for the modules, byte ranges for the world
packages (`file_server`), zstd / gzip for text and wasm (not the packages),
`no-cache` for everything but the worlds (the module names carry no hash:
the page and its module must come from the same deploy; unchanged files
answer 304) and a day for `worlds/` (versioned paths); `SHA256SUMS`, the
verify cache and `site.txt` answer 404. No `Content-Security-Policy` or
`Permissions-Policy` there (the app needs wasm, `wss://`, the microphone for
voice and Web Bluetooth). Everything the page fetches from the server –
`/join.json`, `/id/…`, `/fonts/…` – is now on its own origin; the accounts'
CORS, the fonts' CORS and the join info's `*` stay for the mirror.

To put it on a server: `accounts-setup MACHINE --dry-run` shows the route
(and the accounts' new redirect URIs and links), `accounts-setup MACHINE`
applies it (Caddy validated and reloaded, `ocw-accounts` restarted for its
changed config), then `web-deploy MACHINE DIR`.

## Mail: sending and receiving

For the accounts' confirmation and password-reset mails (spec 9.2 Q2, H4),
and – receiving – the replies and bounces they bring (*Receiving* below).
Two ways, chosen by `mail` in the entry (default `"off"`; every key has a
commented example in `config/machines.example.toml`):

- **`mail = "relay"` – now** (v7.60): through an authenticated SMTP relay,
  the SMTP server of a `newk.it` mailbox. Needed because receivers check the
  sending address's reverse DNS: a test to Gmail bounced with `550-5.7.25 …
  does not have a PTR record setup` (the residential address's reverse name
  belongs to an unrelated domain).
- **`mail = "send"` – later**, with the dedicated IPv4 whose PTR is
  `ocw.newk.it`: the server delivers itself, DKIM-signed (below).

### Through the relay (`mail = "relay"`)

In `config/machines.toml`, the deploy entry: `mail = "relay"`, `relay_host`
(the provider's SMTP host), `relay_port` (default 587 with STARTTLS; 465 =
implicit TLS), `relay_tls` (`starttls` / `tls`, default by the port),
`relay_tls_verify` (default true), `relay_user` (the mailbox login) and
`mail_from` (the sender, usually that mailbox, e.g. `noreply@newk.it`). In
deb's `config/secrets.toml` (0600): `[mail_relay] password = "…"` (example
in `config/secrets.example.toml`). While any of these is still a
placeholder (`CHANGE-ME…`, `*.example`), `mail-setup` and `mail-test`
refuse and name the key and file to fill in; the other commands keep
working. Then:

```bash
scripts/deploy-server.sh mail-setup ocw --dry-run   # the plan (no secret in it or sent for it)
scripts/deploy-server.sh mail-setup ocw             # asks, then applies with sudo
scripts/deploy-server.sh mail-test ocw --local      # the relay settings; nothing is sent out
scripts/deploy-server.sh mail-test ocw --to ADDR    # one real mail through the relay
```

What it sets (`mail-setup.sh`, the same idempotent steps):

- Packages `postfix libsasl2-modules ca-certificates` (the SASL client
  mechanisms).
- **The login:** only for `apply`, `deploy-server.sh` sends the line
  `[host]:port user:password` on ssh's **stdin** (never an argument, never
  printed) into the kit folder (0600 in a 0700 folder); `mail-setup.sh`
  installs it as `/etc/postfix/sasl_passwd` (root 0600), `postmap`s it
  (`.db` root 0600) and deletes the kit copy. `plan` runs without root and
  without the secret: it only says whether the file is there.
- **Postfix:** `relayhost = [host]:port`, `smtp_sasl_auth_enable = yes`,
  `smtp_sasl_password_maps = hash:/etc/postfix/sasl_passwd`,
  `smtp_sasl_security_options = noanonymous`; TLS required:
  `smtp_tls_security_level = secure` (the relay's certificate checked against
  `relay_host`, so the password never goes to an impostor; `relay_tls_verify
  = false` gives `encrypt`: encrypted, unverified), `smtp_tls_wrappermode =
  yes` on 465. Still `inet_interfaces = loopback-only`, `mynetworks =
  127.0.0.0/8`, IPv4, HELO the mail domain.
- **The sender:** `sender_canonical_maps = regexp:/etc/postfix/ocw-sender-canonical`
  (`sender_canonical_classes = envelope_sender, header_sender`): every sender –
  the envelope and the From header – becomes `mail_from`, because relays
  accept only their mailbox's own address. Bounces then reach that mailbox.
- **No DKIM milter of our own** (`smtpd_milters` / `non_smtpd_milters`
  empty; a running OpenDKIM from `"send"` is stopped and disabled, its key
  kept): the relay signs for its domain (`newk.it`: `default._domainkey`),
  and our `d=ocw.newk.it` signature would not align with a `newk.it` From.
- **DNS:** nothing to change – SPF, DKIM and DMARC are the From domain's own
  (`newk.it` has its MX, `v=spf1 mx ip4:…`, the `default._domainkey` key and
  DMARC `p=reject`, which mail signed by the relay passes). `mail-dns` says so
  and changes nothing; the `ocw.newk.it` records below stay for direct sending.

Back to direct sending: `mail = "send"`, `mail-setup` again (it resets
`relayhost`, SASL, wrapper mode and the sender rewriting and starts OpenDKIM;
`/etc/postfix/sasl_passwd` stays until removed by hand).

### Receiving: the IMAP mailbox (`mail_imap = "on"`)

Replies to OCW mails and bounces reach a mailbox at the mail provider –
`ocw@newk.it`, at the same provider as the relay (user, 2026-11-30: "You can
also setup IMAP on ocw to receive the mails to ocw@newk.it"). The server
**fetches** it over IMAP; nothing listens for mail from outside (no MX, no
inbound port 25). In the entry: `mail_imap = "on"` (default `"off"`),
`imap_user` (the mailbox's login, e.g. `ocw@newk.it`), `imap_host` (default:
`relay_host`), `imap_port` (993, implicit TLS; 143 = STARTTLS, required),
`imap_tls_verify` (default true), `imap_keep_days` (default 30). In deb's
`config/secrets.toml`: `[mail_imap] password = "…"` (example in
`config/secrets.example.toml`; `mail-setup` refuses while it is the
placeholder: "fill in [mail_imap] password in …/secrets.toml"). Then:

```bash
scripts/deploy-server.sh mail-setup ocw --dry-run   # the plan (no secret in it or sent for it)
scripts/deploy-server.sh mail-setup ocw             # asks, then applies with sudo; one fetch at the end
scripts/deploy-server.sh mail-inbox ocw             # the last 20: ID, date, masked sender, subject (no bodies)
scripts/deploy-server.sh mail-inbox ocw --last 50
scripts/deploy-server.sh mail-inbox ocw --show ID   # one message's plain-text body
```

What runs on the server (`mail-setup.sh` step 6; the fetcher
`deploy/server/kit/ocw_mail_fetch.py`, installed as
`/usr/local/lib/ocw/ocw-mail-fetch`):

- **The password:** only for `apply`, on ssh's **stdin** into the kit folder
  (0600), installed as `/etc/ocw/mail/imap-password` (root 0600) and deleted
  from the kit; never an argument, never printed, never in an environment.
  The fetcher gets it as a **systemd credential**
  (`LoadCredential=imap-password:…`), so even its own user cannot read the
  file.
- **`ocw-mail-fetch.service`** (oneshot) every 5 minutes by
  **`ocw-mail-fetch.timer`** (`OnCalendar=*:0/5`), as its own system user
  `ocw-mail`, hardened (`ProtectSystem=strict` with only `DATA_ROOT/mail`
  writable, `ProtectHome`, no capabilities, `NoNewPrivileges`, the system
  call filter `@system-service`). Configuration in `/etc/ocw/mail-imap.env`
  (no secrets).
- **The provider keeps the master copy:** the fetcher opens `INBOX`
  read-only (`EXAMINE`) and reads with `BODY.PEEK[]` – nothing is deleted,
  moved or flagged (not even `\Seen`). It fetches the UIDs above the last
  one it has (`DATA_ROOT/mail/state.json`: UIDVALIDITY, last UID, last fetch,
  last error), at most 200 per run, nothing older than `imap_keep_days`; a
  renumbered mailbox (new UIDVALIDITY) is fetched again without duplicates
  (by Message-ID). Messages over 25 MB are skipped and named in the state.
- **The local copy:** a Maildir `DATA_ROOT/mail/inbox/` (`new/`, `cur/`,
  `tmp/`; 0700, each message 0600; `DATA_ROOT/mail` itself 0750 `ocw-mail`),
  file names `ARRIVAL.V<uidvalidity>I<uid>.ocw`. Messages and bounce lines
  older than `imap_keep_days` are removed here at every fetch.
- **`mail-inbox`** runs `ocw-mail-fetch list` / `show` as `ocw-mail` (sudo
  rule `/etc/sudoers.d/ocw-mail-inbox`: only these two, checked with
  `visudo` before it is installed). The listing shows the header line
  (mailbox, last fetch, last error), then ID, date (UTC), the sender masked
  (`a***@domain`), `[bounce]` for a delivery report, and the subject with
  every address in it masked – never a body. `--show ID` prints the date,
  the masked From and subject and the first `text/plain` part (at most 64 KB).
  **The coordinator may read this mailbox – and only this one** – to see
  replies and bounces, with `--show` only when asked.
- `mail_imap = "off"` again: `mail-setup` disables the timer; the fetched
  mail stays until removed by hand.

**Bounces for the accounts service** (9.2 H4 / H5 wire it): every
delivery-status report (`multipart/report; report-type=delivery-status`,
RFC 3464) fetched adds one JSON line per recipient to
`DATA_ROOT/mail/bounces.jsonl` (0640, group `ocw-mail`: the accounts' user
joins that group to read it):

```json
{"time": "2026-11-30T12:00:00Z", "id": "12", "recipient": "a***@example.org",
 "recipient_sha256": "<SHA-256 of the lower-case address>", "action": "failed",
 "status": "5.1.1", "diagnostic": "smtp; 550 5.1.1 <a***@example.org>: … User unknown",
 "original_message_id": "<confirm-42@example.org>"}
```

`time` is the report's arrival (UTC), `id` its message for `mail-inbox
--show`, `recipient` the masked Final-Recipient (the plain address is never
written; the accounts service matches `recipient_sha256` against its own
addresses), `action` one of `failed` / `delayed` / `delivered` / `relayed` /
`expanded`, `status` the enhanced status code, `diagnostic` the
Diagnostic-Code with addresses masked (≤ 200 characters),
`original_message_id` the bounced mail's Message-ID (from the report's
headers part; `""` if not given). Lines are appended in arrival order and
pruned with the messages. Bounces arrive in this mailbox when it is the
envelope sender, i.e. `mail_from` = `imap_user` (or the sender's mailbox
forwards to it).

### Direct sending (`mail = "send"`)

`mail_domain`, `dkim_selector`, `dns_zone`, then:

```bash
scripts/deploy-server.sh mail-setup ocw --dry-run   # the plan
scripts/deploy-server.sh mail-setup ocw             # asks, then applies with sudo
scripts/deploy-server.sh mail-dns ocw --dry-run     # the three records it would write
scripts/deploy-server.sh mail-dns ocw --wait 600    # writes them, waits for netcup's servers
scripts/deploy-server.sh mail-test ocw --local      # checks; nothing is sent out
scripts/deploy-server.sh mail-test ocw --to ADDR    # one real mail (only to an address the user gave)
```

**What runs on the server** (`deploy/server/mail-setup.sh`, the helper
`/usr/local/lib/ocw/ocw-mail`):

- **Postfix, send only:** `inet_interfaces = loopback-only` (nothing listens
  outside; port 25 stays closed in the firewall too), `mynetworks =
  127.0.0.0/8`, no relay host, `myhostname` and HELO = the sender domain
  (default the game domain, `ocw.newk.it`), `inet_protocols = ipv4` (the SPF
  record names the domain's A record – a mail over IPv6 would fail it),
  outbound TLS opportunistic (`smtp_tls_security_level = may`). Mail goes
  out as `noreply@DOMAIN` (alias to root).
- **DKIM:** OpenDKIM signs every mail (`Mode s`, relaxed/simple, the From
  header over-signed) on `127.0.0.1:8891`; Postfix sends nothing unsigned
  (`milter_default_action = tempfail`). The key – RSA-2048, selector
  `ocw2026` – is made on the server (`opendkim-genkey`) in
  `/etc/opendkim/keys/DOMAIN/` (opendkim 0600 in a 0700 folder) and **never
  leaves it**; only the public record is written to
  `/etc/ocw/mail/dkim-SELECTOR.txt`, which `mail-dns` reads. A new selector
  makes a new key (the old record can stay in DNS until no mail signed with
  it is in flight).
- `mail-setup.sh apply` ends with a check that 25 and 8891 listen on
  loopback only (else it stops Postfix).

**The DNS records** (`mail-dns`, at netcup in the zone `newk.it`):

| Name | TXT |
|---|---|
| `ocw.newk.it` | `v=spf1 a:ocw.newk.it -all` – follows the A record, so it stays right when the address changes |
| `ocw2026._domainkey.ocw.newk.it` | `v=DKIM1; h=sha256; k=rsa; s=email; p=…` (the public key) |
| `_dmarc.ocw.newk.it` | `v=DMARC1; p=quarantine; adkim=s; aspf=s; pct=100` – no `rua=`: no mailbox is chosen for aggregate reports |

Only these three are added or updated (an existing record of the same kind
at the same name is updated in place; two of them are refused); nothing is
ever deleted, and the apex's own SPF, DKIM and DMARC (`newk.it`,
`_dmarc.newk.it` – `p=reject`, which a sub-domain's own `_dmarc` record
overrides), the A records and the `_acme-challenge` records stay as they
are. The zone as read is saved first (`/home/claude/tmp/netcup-dns-backups/`).

**Bounces:** the envelope sender is `noreply@ocw.newk.it`. A receiver that
refuses a mail during delivery makes Postfix write a bounce into root's
mailbox on the server. A bounce a receiver sends *later* goes to the
envelope sender's mailbox: with the relay that is `mail_from`'s mailbox at
the provider, which the server fetches (*Receiving* above); `ocw.newk.it`
itself has no MX and nothing receives mail from outside. Receiving directly
(an MX and inbound port 25) would be a later step, with the dedicated address.

**What waits for the user – the dedicated address:** today the server sends
from a residential, dynamic address range, and many receivers refuse that
outright (IONOS answers `554 … ESMTP Service not available`; others put
such mail into spam) whatever SPF, DKIM and DMARC say. **Real sending waits
for a dedicated IPv4 for ocw.newk.it** whose **reverse DNS (PTR) is
`ocw.newk.it`** (set by the provider) – then the A record of `ocw` moves to
it and the SPF record follows by itself. Inbound port 25 forwarded to the
server (with an MX) only if bounces are wanted later.

## Accounts

The accounts service (spec 9.2 H2; the sign-in broker of 9.1.1 with its
PostgreSQL storage) at **`https://GAME_DOMAIN[:public_https_port]/id`** –
on `ocw`: `https://ocw.newk.it:44433/id` (Q1 (a): no new DNS name or
certificate). In the entry: `accounts = "on"`; later
`backup_age_recipient` (commented examples in
`config/machines.example.toml`). Google's OAuth client goes into deb's
private `config/secrets.toml` section `[google_oauth]` (`client_id`,
`client_secret`; commented example in `config/secrets.example.toml`) –
`accounts-setup` takes both from there. Then:

```bash
scripts/deploy-server.sh accounts-setup ocw --dry-run    # the plan, no root
scripts/deploy-server.sh accounts-setup ocw              # asks, then sudo
scripts/deploy-server.sh build ocw                       # on marge: the bundle
scripts/deploy-server.sh accounts-deploy ocw DIR         # the binary, started
scripts/deploy-server.sh status ocw                      # accounts: answers
```

What `accounts-setup` sets up (`accounts-setup.sh`, idempotent):

- **PostgreSQL 17** from Debian. The package makes no cluster
  (`/etc/postgresql-common/createcluster.d/ocw.conf`); the kit creates
  `17/main` with its data in `DATA_ROOT/postgresql/17/main` and, before its
  first start, `conf.d/ocw.conf` with **`listen_addresses = ''`** – no TCP
  port at all, ever; only the socket `/run/postgresql/.s.PGSQL.5432`
  (checked after every apply: a PostgreSQL on a TCP port is stopped).
  `pg_hba.conf` has two lines, both `local … peer`: `postgres` for the kit,
  and the database `ocw` for the role `ocw_accounts`, which `pg_ident.conf`
  maps to the service user `ocw-accounts`. **No password exists** (the
  role has none; `DATABASE_URL` is
  `postgres:///ocw?host=/run/postgresql&user=ocw_accounts`). The database
  `ocw` is owned by the role; the service runs the `sqlx` migrations of
  `services/accounts/migrations/` at its start.
- **`ocw-accounts.service`**: its own system user `ocw-accounts`, the game
  server's binary in its backend-only role (`ocw-server --backend-only
  --auth-config /etc/ocw/accounts.toml`, from `DATA_ROOT/accounts/current`,
  deployed by `accounts-deploy` – a game server deploy or restart never
  signs anybody out, and the other way round), listening on
  `127.0.0.1:8480`; hardened like the game server's unit and more
  (`ProtectSystem=strict`, `MemoryDenyWriteExecute`, no capabilities, only
  `DATA_ROOT/accounts/keys` writable). Its signing keys (Ed25519, rotated
  every 30 days) and the provider-token key are made **by the service on
  the server** in `DATA_ROOT/accounts/keys/` (0700) and never leave it
  (only inside the encrypted backup).
- **`/etc/ocw/accounts.toml`** (root:ocw-accounts 0640, rendered, no
  secret): the issuer `https://GAME_DOMAIN[:PORT]/id` – every URL the
  service builds starts with it (discovery, the provider choice, the
  callback `…/id/callback/google`, the device pages and their
  forms; tested with the prefix in `services/accounts/tests/flows.rs`) –,
  `trusted_proxy = "127.0.0.1"` (Caddy's `X-Forwarded-For` for the rate
  limits), the three apps (spec 9.2 H3: `ocw-desktop` – a loopback
  redirect on any port –, `ocw-kiosk` – the device flow –, `ocw-web` with
  the exact redirect URIs of the game domain's `/ride/` (the default since
  2026-12-06, Q8 (a)), `…/ride/index.html`, `…/ride/xr/`,
  `…/ride/xr/index.html` and the same four of the mirror on GitHub Pages
  (`https://newkit.github.io/OCW/` …); CORS for discovery, token, user info
  and the account calls from those two origins only), `ride_app` and
  `[downloads] play` = the game domain's `/ride/` (the account page's *Ride
  in the browser*, *Workshop*, *Dressing room* with `#signin=CODE`, and its
  download section), the account page's
  own client `ocw-account-web` (spec 9.2 H6: its one redirect URI
  `…/id/account/callback`, no CORS; the service adds it by itself when a
  config lacks it), Google with `client_secret_env`.
- **The account page** (spec 9.2 H6): `…/id/account` – signed out the Log
  in page (e-mail and password, *No account? Create one* → `…/id/create`:
  *Use e-mail* / *Use Google*, *Sign in with Google*), signed in the rider
  name, the sign-ins, password and address, the sessions with *Sign out
  everywhere*, the export and the deletion. Its web sessions are rows of
  `web_sessions` (migration `0008`, applied at the service's start; only
  the cookie's SHA-256) behind the cookie `__Host-ocw_session` (`Secure`,
  `HttpOnly`, `SameSite=Lax`; a day idle, 14 days at most –
  `[tokens] web_idle_s` / `web_max_s`). The home page links it: *Log in* →
  `…/id/account`, *Create an account* → `…/id/create` (`home-sync`). A
  quick check: `curl -sI https://GAME_DOMAIN:PORT/id/account` answers 303
  to `…/id/authorize?client_id=ocw-account-web…`; signed-in sessions as
  `postgres` in `ocw`: `SELECT count(*) FROM web_sessions`.
- **The game server checks the tokens** (spec 9.2 H3): with `accounts =
  "on"` the kit adds `--auth-issuer https://GAME_DOMAIN[:PORT]/id
  --auth-jwks-url http://127.0.0.1:8480/jwks` to `OCW_SERVER_ARGS`
  (`session MACHINE` sends it and restarts `ocw-server`): the keys come
  from the accounts service on the loopback address – the public name
  points to the LAN address on the server, where the outside port does not
  exist – while the tokens must still name the public issuer. Anonymous
  riders stay allowed (no `--auth-required`); signed-in riders ride under
  their account's name. An entry whose `server_args` name `--auth-…`
  itself keeps its own.
- **Google's OAuth client** from deb's `config/secrets.toml [google_oauth]`:
  `client_id` into `/etc/ocw/accounts.toml` (it wins over the entry's
  `google_client_id`, which still works), `client_secret` – after `apply`,
  only on ssh's stdin to `ocw-secret`, never as an argument, never in the
  plan, the dry run or any output – into the secrets file below.
  `ocw-secret` leaves a value that is already set alone, so `ocw-accounts`
  restarts only when the secret changed (never the game server).
- **Secrets**: `/etc/ocw/accounts-secrets.env` (root 0600, read only by
  systemd for this unit – not the game server's `secrets.env`):
  `OCW_GOOGLE_CLIENT_SECRET`, written by `accounts-setup` (above) or by hand
  with `set-secret ocw OCW_GOOGLE_CLIENT_SECRET` (restarts only
  `ocw-accounts`). **Until the client id and its secret are filled in
  (missing or a `CHANGE-ME` placeholder), the provider shows as "not
  available yet"** on the sign-in page and is left out of discovery – the
  service runs without them, and `accounts-setup` does not fail.
- **Mail settings** (spec 9.2 H4): with the machine's outgoing mail set up
  (`mail = "relay"` or `"send"`, [Outgoing mail](#outgoing-mail)),
  `accounts.toml` gets a `[mail]` section – `smtp = "127.0.0.1:25"` (the
  local Postfix; plain SMTP on the loopback, no login, no password
  anywhere), `from = "Open Cycling World <mail_from>"` (the relay's
  mailbox with `mail = "relay"`, else `noreply@SENDER_DOMAIN`), at most 3
  mails an hour and 10 a day to one address, a mail retried with a growing
  back-off (1 minute doubling up to an hour) for 24 hours. The mails wait
  in the `mail_outbox` table (PostgreSQL) until Postfix took them and are
  deleted then; addresses appear in the journal only masked (`a***@e***.org`).
  **With `[mail]` the sign-in pages offer e-mail accounts** (H5: sign-up at
  `…/id/signup`, *Forgot your password?* at `…/id/reset`, the e-mail form on
  the sign-in and device pages; per client address 5 sign-ups and 5 resets
  an hour, 10 sign-ins a minute – `[rate_limit]`); with `mail = "off"`
  there is no `[mail]` and only Google. After `mail-setup`, run
  `accounts-setup` again to render it (only `ocw-accounts` restarts).
  A quick check after a deploy: `journalctl -u ocw-accounts | grep 'mail
  sent'` (masked), and `SELECT count(*), min(created_at) FROM mail_outbox`
  as `postgres` in `ocw` for mails waiting.
- **Caddy**: in the game site, before the join endpoint,
  `handle_path /id/* { reverse_proxy 127.0.0.1:8480 }` – nothing else of
  the Caddyfile changes (the plan shows the diff; the old file is kept as
  `Caddyfile.ocw-pre-accounts`, and put back if the new one does not
  validate); Caddy is reloaded, never the game server or LiveKit.
- **The backup** (`ocw-accounts-backup.timer`, daily 03:45, as root): a
  `pg_dump -Fc`, **restored into a scratch database and compared table by
  table** (rows), then – with `DATA_ROOT/accounts/keys` and
  `accounts.toml` – encrypted with **`age`** to the public key in
  `/etc/ocw/backup-age-recipients` into
  `backups/ocw-accounts-STAMP.tar.age` (root:DEPLOY 0640, 30 kept); the
  plain dump only ever exists in a root-only work folder that is deleted at
  the end. **While that file has no `age1…` key (the kit's placeholder
  until `backup_age_recipient` is set), the backup refuses to run**
  (exit 3, a failed unit in the journal). `backup ocw` copies the newest to
  deb (Q9 (a); `~/ocw-deploy-backups/ocw/`), `accounts-restore-test ocw`
  runs the dump-and-restore check alone.
- **Restore** (by the user, with the private key): `age -d -i KEY
  ocw-accounts-STAMP.tar.age | tar -xf -` gives `ocw.dump`, `rows.txt`,
  `keys/` and `accounts.toml`; on a set-up server stop `ocw-accounts`,
  `pg_restore --clean --if-exists --no-owner --role=ocw_accounts -d ocw
  ocw.dump` as `postgres`, put `keys/` back into `DATA_ROOT/accounts/keys/`
  (owner `ocw-accounts`, 0700 / 0600), start it.
- **sudo** for the deploy user (`/etc/sudoers.d/ocw-accounts`): restart
  `ocw-accounts`, start its backup, run the restore test – nothing else.

## Disk

From today's data (2026-11-29): a world set (six worlds with their OSM
sources) is about **2.3 GB** per version; a release's app files (AppImage,
tar.xz, two dmg, Windows zip, web zip) about **0.9 GB**, a whole release
folder with worlds about 2.8 GB; the art project's day zips and videos are
**9 GB** after 18 days, its Git LFS pictures about 9 GiB, the gallery 0.9 GB,
and the recent days add 1 – 2.5 GB each. A year of art at that rate is
300 – 600 GB; ten release versions with their worlds about 30 GB. **At least
250 GB; 500 GB – 1 TB to keep a year of art without pruning.**

## Backups

`ocw-backup.timer` (daily, as root): `tls/` (the join links' fingerprint),
`state/public-stats.json` (the status page's totals), `config/server.env`
and `/etc/ocw/site.env` into `backups/ocw-backup-*.tar.gz` (30 kept);
`deploy-server.sh backup` copies the newest to deb. Not in it: the secrets
(the server's own on the server; the operator's are in deb's
`config/secrets.toml` – push them again with `set-secret --from-config`,
`mail-setup`, `accounts-setup` – or enter them with `set-secret`), the
worlds, releases and art files (copies of deb's and GitHub's) and Caddy's
certificates (issued again).

## Tests

`scripts/test-deploy-server.sh` (in `make test-unit`): the home page
(`test_home.py`: each path of the game domain's Caddy routes to the right
place, the headers and the masked log, the site build and its check, the
legal pages filled from the server's config, `home-sync` / `home-imprint`
end to end); the browser app's route (its headers, the same isolation as
`web-serve.py`), `web-deploy` (dry run without any ssh, a real deploy
checked file by file, the seed's hard links, a second deploy keeping the
first as prev, `web-rollback`, a folder that is not a site refused) and
the server side's switch (a damaged or incomplete site never live, left
over files removed, a real folder at `www/ride` never replaced, pruning
never touching current or prev); the entry and its
checks, the rendered kit, the checksum logic on both sides, the server-side
helper (current / prev, automatic rollback, worlds, `latest.json`), and
every transfer end to end against a local folder with a fake ssh and rsync
that record their arguments (the SSH port in every call), the start
script's environment; outgoing mail through the relay (`RelayMailTests`: the
relay fields and their defaults, placeholders named without values and
refused only by the mail commands, the password from `secrets.toml` and its
placeholder refused before anything reaches the server, the relay's Postfix
settings for 587 / 465 and `secure` / `encrypt`, no milter, no secret in the
kit, the dry run sending no secret, `apply` sending it only on ssh's stdin,
`mail-dns` changing nothing, the relay plan without root); receiving (`ImapMailTests`: the IMAP fields,
their defaults and placeholders, the password from `secrets.toml` with its placeholder refused before
anything reaches the server and otherwise only on ssh's stdin, the rendered unit (own user, credential,
hardening), timer, sudoers (`visudo`) and env file, the fetcher against a fake IMAP server – read-only,
`BODY.PEEK`, no duplicates after a new UIDVALIDITY, file modes, pruning –, a sample bounce parsed into
its JSON line, address masking, `list` / `show`, `mail-inbox`'s commands and the plan without root); direct (`MailTests`: the mail fields, the
rendered Postfix and OpenDKIM settings – loopback only, IPv4, the milter –,
`mail-setup.sh plan` without root, the three DNS records, netcup's planning –
update in place, add, refuse two, never delete or touch another record –,
the API client against a fake netcup, the private zone backup, `dig`
parsing, and `mail-dns --dry-run` printing no address); the dashboard side (`tools/build-dashboard/test_deploy_servers.py`):
role exclusion in the janitor, `remote-gc.sh`, build settings and battery
probes, the health poll, entries not set up. `scripts/test-remote.sh`:
`remote.sh` refuses `run` / `sync` and reports no slots on a deploy server,
does not reach an entry not set up, and passes a non-standard port to ssh,
fetch and put. `make test-deploy-server-container` (podman, on leela): the
bootstrap in a Debian 13 container with systemd – plan as an unprivileged
user, apply, the SSH switch from 22 to 2222 with a key login, idempotence,
`caddy validate` (Debian's and upstream's) – once with `ssh.service`, once
with `ssh.socket`. The accounts (`AccountsTests`, `AccountsTransferTests`):
the fields and placeholders, the rendered kit (the issuer under `/id`, the
socket URL without a password, `client_secret_env`, peer-only `pg_hba`,
`listen_addresses = ''`, the hardened unit, the sudoers without the game
server), the Caddyfile differing only by the `/id` route, the plan without
root, the backup refusing without an age key, `ocw-secret` routing the
accounts' secrets away from the game server and restarting `ocw-accounts`
only on a changed value, Google's client from `secrets.toml [google_oauth]`
(placeholders → not available, its id over the entry's, the secret only on
stdin after apply and never in the kit or the dry run), `activate-accounts` /
`rollback-accounts` never restarting `ocw-server`, `accounts-deploy`
against the fake server. `deploy/server/test-container.sh accounts [BIN]`
(podman, on leela): the bootstrap and `accounts-setup` in a Debian 13
container – PostgreSQL on its socket only, peer in for the service user and
nobody else, no TCP, the migrations from empty (with `BIN`, an
`ocw-server` built there, the real service under its unit: the `/id`
issuer, every endpoint under it, the providers not available, the
migrations run at start, the keys made there, no password in its
environment), idempotence, the backup refused without a key, then with a
test key: backup → decrypt → restore → the same rows.
