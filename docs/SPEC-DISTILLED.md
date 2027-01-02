# Open Cycling World – the specification in short

This is a short, current-state summary of `SPECIFICATION.md` as of spec 11.39. It says what OCW is, what is built, what is decided and what is still open – without history, versions or detail. `SPECIFICATION.md` stays the single source, with the full detail, the reasons and the decision log; where the two differ, the specification wins. This summary is regenerated from it.

State words: **built**, **partly built**, **planned** (decided, not built yet), **postponed** (decided, put off), **open** (question not answered yet).

---

## 1 What OCW is

- An open, modular indoor cycling simulation in Rust: real trainers and sensors drive a rider through a 3D world made from OpenStreetMap and open elevation data. Riders ride alone or together, train, race and customise their bike and character.
- Platforms: Linux first, then Windows, then macOS; the same client also runs in the browser. Platform code stays behind traits.
- Road layout and elevation follow the real data closely; the look is believable, not an exact copy.
- There is **one world: the Earth**, streamed and built region by region. World packages are deprecated.
- Core rules that shape all code:
  - The **server is authoritative**; single player runs the same server inside the app (one code path).
  - Riders move **in 1D along their path** (distance plus lateral offset); 3D positions are only for drawing. Physics runs at a fixed **50 Hz**.
  - **Engine independence:** only the render, UI and client-view layers and the apps use the game engine; core, simulation, protocol, world, sky, weather, audio, voice, devices, client and server library also build for WebAssembly.
  - **Hardware talks only to the client.**
  - **Voice is separate** from the game connection.
  - **Looks never change physics**; physics comes from curated profiles, changed only a little by parts within fixed caps.

## 2 Riding

### Start and modes
- The desktop app opens in the start room, the workshop with a list: ride again, where to ride, open rooms, planned rides, workshop, trainer, more. No ride and no world run there. A world, route, server or link on the command line rides at once. Built; the objects on its wall come next. The browser keeps its start page for now.
- Local riding needs no account; the local rider (name, weight, height, FTP, bike, looks) is kept on the device. Built.
- Campaign mode (start with one rusty city bike): postponed.

### Free ride and junctions
- The path grows at every junction. An **exit picker** shows each exit as an arrow on a fan; the choice can change until its lock point (set by braking distance), then turns green. If the server takes another exit, the rider is told. Built.
- **Default exit:** same road, else the straightest, else the higher class, else right; never a dead end, never from a road onto a path, never a road closed to bikes. Built.
- **Every road is rideable**, also motorways and roads closed to bikes; those get "no bicycles" or "dismount" signs and are entered only on purpose. Built.
- With a steering plate the rider takes an exit by steering into it. Built.
- **Dead ends:** warned ahead; an automatic U-turn loop on the road at the end; a manual U-turn key, which on one-way roads moves to the first legal stretch. Built.
- **Edge of the built world:** automatic U-turn with "not built yet"; exits that lead only out of the world are dimmed and never the default. Built.
- **Wild mode** suspends route guidance and route sync. Ride in any direction, leave the road and ride on the terrain at its real gradient. Events require explicit host permission, including in the start pen. Built.
- Sharp turns and U-turns slow the rider down automatically (a trainer has no brakes). Built.

### Steering
- **Autodrive** (default, always for bots) holds a line in the middle of the right-hand lane; the arrow keys move the line. Manual and wild mode lean freely. Built.
- Touch steering (left / right half of the screen). Built.
- **Steering plate:** connecting it switches to manual steering; bar angle sets curvature and lean; calibration, auto centre, dead zone, smoothing, drift correction, "steering lost" and battery warning. First stage built; the rest planned.

### Routes and GPX
- A route is a list of road-graph edges with direction, optionally with off-road parts. Routes come from GPX files, matched strictly at build time and kept in a signed online route library, cached for offline use. Built.
- **GPX import:** map-matched onto the road graph; heights from our terrain, not the GPS; stretches away from roads become off-road parts. Built.
- **Route rides** use the free-ride machinery: the route's exit is the default, the rider may leave and rejoin; loops are ridden in laps; after a non-loop route the ride goes on as free ride. Built.
- **GPX for hosted rides:** the host brings a GPX; it is stripped of personal data, limited to 300 km, cut at the world's edge; riders can save it afterwards. A GPX that leaves the built world and comes back: the host chooses to ride on over built roads, end at the gap, or ride one part. Built.
- Route planner (click junctions) and route sharing in the web companion; routes listed by area; a compact route format so route rooms load only their corridor: planned.

### Events and training
- **Local events:** group ride with regrouping bots, race, time trial against a ghost of one's own best; countdown, then ranking. Built.
- **Race physics modes:** *Open*, *Profile* (default for races and group rides) and *Equal* (parts and kit cosmetic). Built.
- Group rides "follow the leader" (followers take the leader's turns): planned.
- **Workouts:** own format plus common imports; targets in % of FTP; the trainer runs in ERG mode and returns to its previous mode after; the clock counts pedalling time; client-side only. Built.
- **Recording:** every ride streams to a FIT file from its start, survives crashes, short rides are dropped; a GPX file is written beside it. Built.
- **Training history:** totals, personal bests, power curve, laps, map, export and delete. Built. Sync to the account: planned.
- **Strava:** a key starts and stops a Strava recording, each part its own activity; upload through Strava's own web page (default) or the user's own API app. Built. Upload through our backend: planned.
- **Ride photographer:** at most a few photos per ride, far apart, only at nice views (scored from the world, no AI); a person where one can stand, else a drone; flash and shutter seen and heard by all; photos go to the user's folder and are uploaded to Strava by hand. Built.

## 3 The world

### Data and principles
- Built from **OSM vector data** plus open elevation models, land cover and imagery; no map images, no closed imagery providers, every source credited. Built.
- Worlds are **built centrally**, signed and published, so everyone rides the same geometry and road ids. Builds are deterministic. Built.
- **The road is the elevation reference**; the terrain adapts to it. Built.
- **A ride never depends on the network:** tiles are prefetched far enough ahead; offline, a ride uses what is cached or downloaded. Built.
- Elevation: the best official open terrain model per region, a global model as fallback, blended at coverage edges. Built.

### One world and streaming
- **Grid:** 1 km tiles on UTM zone lines, stored tile-local in f32 with a floating origin; road networks in uniform **8 km blocks**; **64 km squares** carry the manifests. Built.
- **Zone seams** are crossed unnoticed (the drawing frame moves, physics does not). Built on the desktop; the browser rides one zone.
- **Stable road ids** (64-bit, globally checked); routes are re-matched after a rebuild and broken ones flagged. Built.
- **Block borders:** the block built first pins height and slope at the border; neighbours follow, so a fresh build equals a whole-region build. Built.
- **Earth root:** one signed root over all squares with a rising earth version; files are content-addressed and shared between versions; older apps get "please update". Both apps and the game server read and pin it. Built; switching the test server fully to it: planned.
- **Pinning:** a ride, and every rider of a shared ride, uses one earth version. Built.
- **Coverage:** every tile is built, far-only (terrain and land cover, no roads), sea or unknown. Built.
- **Streaming:** clients and server hold only the blocks around riders (and a route's corridor); near 3×3 tiles at full detail, loaded in the background along the prefetch corridor; memory stays bounded. Built.
- **Far view:** a level-of-detail pyramid up to 400 km with Earth curvature; mountains shade valleys at every distance. Built.
- **Where to ride:** a globe with place search, featured places, recent places, near me and *About this place*; place and road names from the streamed map; works offline from the shipped index. Built.
- **Offline download:** a rectangle on the globe, snapped to 8 km blocks. Streamed-tile cache with a size limit; downloaded areas are never evicted; updated by hand. No world is bundled with any installer. Built.
- **Region-by-region builder** (queue of squares, contracts with published neighbours, daily OSM diffs): planned. Incremental rebuilds of only changed tiles: built.
- **Large regions** are built in two passes (roads for the whole region, then the ground in pieces), joined seamlessly. Built.
- **Built regions:** Liechtenstein, Black Forest north (extended to Karlsruhe and its district), Tenerife, Andorra. Other places are built when asked.
- Signing: an offline root certifies rotating signing keys; every file checked by hash; integrity failures always refused. A production root before the first release with downloads: planned.

### Roads
- Each road becomes a 3D segment with width, surface, gradient, curvature, markings and class; the graph drives routes, junctions and navigation. Built.
- **Heights:** one joint solve over all roads – close to the terrain, smooth, curvature limited, also through junctions; roads up to 30 %, paths and tracks follow their terrain. Built.
- Terrain settles just below the road and blends back; retaining walls where it cannot follow; tunnels leave the hill untouched. Built.
- Surfaces asphalt, gravel and grass, each with its own rolling resistance. Built.
- **Road condition:** cracks, potholes, patches, joints, ruts from OSM smoothness or an estimate; felt in the ride as harder rolling and bumps (trainer kick, shake, sound); puddles fill potholes when wet. Built.
- **Junction surfaces:** one surface per junction meeting every road with the same height and slope; through roads keep their surface; roundabouts covered. Built.
- **One road surface rule:** everything that touches forms one place with one outline and surface; markings carried over; barriers outside the road; rules at zero are build gates. Built.
- Give-way and stop lines only where tagged. Built.
- **Bridges** from tags, outlines and detected water crossings, with structure and material by tags or span; railings stop at junctions; crossing bridges get clearance. Built.
- **Kerbs and sidewalks:** off – neither drawn nor prepared. They return only on a clean road outline. Postponed.
- Painted cycle paths; regional junction variants; embankments and cuts as their own geometry; one terrain fit with every object placed once through one occupancy map: planned.
- Turning places at dead ends (circles, hammerheads, forest log piles): postponed.

### Fixed world rules (the build fails otherwise)
- **No generated plant on a road.** OSM-mapped trees stand exactly where mapped, also on a road, and are only listed. Street-tree settings for them (pits, build-outs, raised crowns): postponed.
- **No wall, railing or pillar on a rideable road surface.**
- Cleaning never changes road topology, road ids, classes, names, widths or land classes.
- A lint measures what looks wrong (steps, kinks, floating roads, water running uphill, exposed tunnels …) in every build. Built.

### Buildings, water, land
- Buildings from OSM footprints with heights, building parts and roof shapes; on slopes the ground floor faces the road with a base below; procedural regional styles. Built. Real 3D city models: postponed.
- Buildings standing in the road: narrow the road beside the house, else cut the house back. Planned.
- Rivers flow downhill, lakes are level, coastlines from OSM, water ripples with the weather. Built.

### Look
- Land classes drawn as a splat map; a curated open material library; colours calibrated per region from open imagery; an orthophoto colour corridor along roads; forest type and density from open forest data; alpine turf, scree and rock. Built.
- Blue distance haze following time and weather; no extra fog setting. Built.
- **Vegetation:** species, crops and plantations from research tables per region, with tree lines and per-species seasons. Built. Some source statistics still missing.
- **Ground detail** beside the road (gravel, rocks, moss, leaves), regional and seasonal, off / low / full; wet leaves cost speed and can cause a slide. Built.
- Licence rule for looks: only permissive licences, no AI-generated textures, no real brands or logos.

### Sky, time, seasons
- "Now" is the local time of the place, not the rider's home; every ride starts at the place's real date and time; local time in the HUD follows the rider. Built.
- Sun and moon with accurate positions and phases, twilight, night with a minimum brightness; bike lights are a fitted part. Built. Stars: postponed (no suitably licensed catalogue).
- Seasons by date and altitude with phenology and crop calendars; season jumps only where the place has real seasons. Built.
- **Time machine:** any date and time, speed, presets. Built.

### Weather
- Simulated and drawn: clouds, rain, snow, hail, fog, wet roads, lightning; extreme weather allowed. Built.
- Real weather from regional open providers with a global fallback; historic weather allowed. Built.
- **Regional weather:** 25 km cells, each rider gets the weather of their place, blended across cells; a preset or event weather holds for the whole room. Built.
- Weather physics (wind, wet roads, air density) in solo and free ride; in races the organiser decides; wind goes to trainers that support it, else into the gradient. Built.
- **Weather machine:** built. In shared rides only the host controls the time and weather machines.

### Traffic
- World → Traffic: road traffic (off to "lunatic"), driver manners, aircraft (off / simulated / live), UFOs, sound. Defaults: simulated aircraft on, road traffic and UFOs off. Built.
- **Road traffic** is simulated on the server and set by the host (none in races by default): cars, vans, lorries, buses, motorbikes, tractors, parked cars; lanes, junctions, signals, demand by hour; overtakes at a legal distance; can hit riders when collisions are on. Desktop only. Built.
- **Aircraft** (airways, circuits, helicopters, gliders, balloons, live aircraft from a community feed) and **UFOs** (never in events, never touch riders) are each rider's own view, identical by a shared seed. Built, also in the browser.
- Live road events for Tenerife: built; for other regions: planned. Traffic on small devices: planned.

## 4 Simulation and multiplayer

### Physics
- Own engine-free physics, shared by prediction, server and offline play: gravity, rolling resistance, air drag, inertia, wind, drafting. Built.
- Positive power always moves the rider forward (a crawl on a too-steep ramp, never a stall). Built.
- Drafting computed on the server, predicted on the client. Built.
- **Power keys** add 0–1000 W on top of the trainer; pressed down at 0 W they brake, then reverse slowly. Built.

### Trainer control
- SIM mode (grade, wind, rolling resistance) scaled by a trainer-difficulty slider, ERG mode, resistance fallback, spin-down; rate-limited. Built.

### Network
- Clients send only timestamped sensor inputs and steering / junction intents; the server computes state, drafting, races and rankings. Built.
- QUIC with Protobuf (fields only added, never reused); browsers join over WebTransport. Join links and a public join info document. Built.
- **Smooth motion:** others drawn with an adaptive delay and extrapolated along their path; own rider with redundant inputs, input ack and smooth reconciliation; compact snapshots sent nearest first. 10 Hz state by default, 20 Hz on the public server while few riders ride. Built.
- **Rejoin:** after a dropped link the rider rides on by prediction and the app reconnects to the same rider. Built.
- **Junctions:** one reliable choice per junction, decided by the server at the lock point. Built.
- **Rooms:** one server runs several rides (own place, route or GPX, time of day); scheduled group rides, races and time trials with a start pen; the organiser is the only host. A free-ride room reaches 150 km around its start, a route room its corridor. Rooms and join info name a start place. Built.
- **Waiting for a planned ride:** countdown and auto-join. Built in the browser; desktop: open.
- A host moving everyone to a new start point; kiosks and settings naming a start place: planned.
- **Anti-cheat:** flag implausible data, device trust levels, logged weight changes, no automatic bans; hearts credited only by the server. Principle set; plausibility checks partly planned.
- Load test towards 100 riders per session: planned.

### Collisions and damage
- Two server-decided switches: **collisions** (default on) and **damage** (default off); group rides use soft bumps, races the full model. Built.
- Deterministic, server-authoritative model with client prediction; ghosts and reconnecting riders exempt. Built.
- Crashes (fall, lie, remount), fallen bikes as obstacles; world objects (buildings, trees, walls, lamps, railings, road edge) are solid; wet grip lowers crash thresholds. Built.
- Damage to the rider and seven bike parts, carried over between rides and repaired in the workshop for hearts; HUD widget. Built.
- Autodrive and bots avoid others; optional chaotic bots; riding aids (warning, proximity arrow, bell) allowed unless the organiser forbids. Built.
- Event rules for organisers: built for local events; for scheduled events on a server, with the backend.

### Unicorn mode
- Leave the road and fly as a winged unicorn to inspect the world (plane-like flight, terrain clearance, look-ahead streaming, inspection panel, pins). Others see it. Built in both apps.
- Landing on a road, or anywhere on land in wild mode, then riding the terrain; off-road riding counts like any riding. Built.
- Guided camera paths for flyover videos. Built. Unicorn mode in VR: planned.

## 5 Riders, bikes and the workshop

- **Bike types:** road (standard, aero, climbing), TT, gravel, MTB, folding – each one curated physics profile. Speed differences capped (a few percent). The client sends only the profile id and weight. Built.
- **Parts:** catalogue with researched prices in hearts, real weights, a small bounded physics effect; groupsets must fit; buy, equip, sell. Built.
- **Hearts** earned by riding work and climbing; none for virtual power, bots or unicorn mode. Built.
- **Who someone is costs nothing:** body, skin, face, hair and simple glasses are free; kit, cycling sunglasses and parts cost hearts. Body choice is a shape, not a sex field; every item is offered to every body; female body shapes and styles built; half of bots and show riders are female. Built.
- **Workshop scene:** repair stand, owned bikes on the wall, bench, a changing corner with a real mirror; decorated with made-up posters, medals and a photo wall from the rider's photos. Works with keys, mouse, pad and touch. Built.
- **Character editor:** unique rider names, face, hair, ageing, randomise with locks, mouth moves when speaking. Built. Character extras (tattoos, earrings, prosthetics …): later.
- **Account:** one account = one rider = one wallet; rider, kit and garage follow the account on every device; servers count only owned parts. Built.
- **Models** are glTF files in an art folder (bikes, rider, helmets, props, workshop pieces, unicorn, plants, vehicles), editable in Blender; generators stay as exporters for parametric models; world geometry (roads, terrain, houses, bridges, sky) stays procedural. Mostly built.
- **Rider:** rigid-part rig with procedural pose and animation from speed, cadence and state (seated, standing, sprint, coasting, cornering, foot down …). Built.
- **Status signs everyone sees:** X over the mouth when muted, headphones when the rider cannot hear you, a phone while in the menu, a headset in VR. Built (VR flag still to come).
- The "newk it" bike: an own aero road bike and livery, used with permission, also a free paint for other frames. Built.
- The workshop as one scene file, walking and VR teleport in the workshop, long-list paging: planned.

## 6 Voice

- LiveKit (WebRTC) on every platform, behind a trait and a build feature; never over the game connection; never recorded. Built.
- **The voice server comes with every host** (the app's *Host a ride*, the headless server, kiosks); an external one can be configured. Built.
- **Always on, joined muted.** *My voice* (off / everybody / selected) and *I hear* (everybody / selected / nobody); selected riders always audible, others only nearby (full to 5 m, silent at 10 m); at most 24 voices. Built.
- Block and per-rider volume, mute keys kept across sessions, a HUD voice panel and an echo test. Built.
- Browser signalling bridge for home-hosted rides, voice in every release package, hot-plug of audio devices, head-relative voice in VR: planned. Push-to-talk: dropped.

## 7 Devices

- Devices are engine-free behind a backend trait; the server never talks to hardware.
- **Bluetooth:** FTMS, Cycling Power, Speed / Cadence, Heart Rate and older KICKR control; one control write at a time; devices remembered and reconnected. Built on the desktop and in Chromium browsers (Web Bluetooth).
- **ANT+:** heart rate, power, speed / cadence and FE-C trainers through a USB stick, also over WebUSB in Chromium browsers. Built without real hardware; the real-stick test is postponed. The network key is never shipped – the user enters it once.
- **One heart-rate sensor** (ANT+ or Bluetooth) counts; with both, the rider chooses by hand. Built.
- **Settings → Devices:** trainer, heart rate, steering and ANT+ in one place with one search. Built.
- **Local sensor bridge:** the desktop shares its trainer with one browser (or headset) on the same network, paired by a short code, no account. Built. A relay through the backend: planned.

## 8 Apps and interface

### Shared interface
- One input model for keyboard, mouse, gamepad and touch across the whole UI and every scene; hints follow the last device; rebinding of up to two keys and a pad button per action. Built.
- **In-game menu:** ten-foot UI, the ride never pauses, Esc never quits; top items Resume, Ride, World, Workshop, Navi, Settings, Quit; every action is a console command; settings from one registry. Built.
- **HUD:** one centred status line with drawn icons (speed, watts, gradient, cadence, heart, time, climb, road name, damage, weather); compact on phones; key help; elevation profile; heading-up navigation map with next-turn banner. Built.
- **Navi bike-computer screens** (map, ride, climb, totals, status), switching by key or automatically, also in VR: planned, next in line.
- **Camera:** orbit, zoom and reset on the right stick; avoids solid objects and looks through trees; tilts with the slope. Built.
- **Console:** commands at user, dev and admin level; dev commands refused on remote servers. Built.
- **Audio:** all game sounds synthesised in code, spatial sound of other riders, a bus mixer and output choice, one mixer shared by both apps. Built. Music: planned.
- Config: one local settings file plus a private secrets file, every key with a commented example; all personal data in one user folder. Built.
- Branding: headings in the brand font with an open fallback; the brand font is never published.

### Desktop app
- The core product: riding, rendering, sensors, hosting. Built.

### Browser app
- The **same app** as the desktop in the browser, at full parity – one renderer and client. Built.
- WebGPU with a WebGL 2 fallback; local server inside the page; streamed worlds with signature checks; multiplayer over WebTransport; Web Bluetooth trainers; game audio and voice; one loading screen; phone memory budget enforced by tests. Built.
- Chromium browsers ride with a trainer; Safari, iOS and Firefox ride with virtual power or the sensor bridge.
- Render distance adapts to the frame rate by default. Served compressed from our own server. Built.
- Anonymous riding allowed with a plain bike and rider.

### Workshop app
- A small browser app for the workshop and dressing room, opened from the account page and the ride app; fits a phone. Built.

### VR
- **PC VR (desktop app):** OpenXR only, no vendor SDKs; Windows through Quest Link, Linux through a streaming runtime and a simulated headset for tests; no VR on macOS. Built:
  - first-person view on the bike, horizon locked, yaw-only recentre;
  - **no floating HUD** – a large bike computer on the handlebar;
  - the monitor mirrors the left eye (chase camera for kiosks);
  - controllers act as a gamepad, a laser pointer for menu and globe, the menu as a panel in the headset;
  - a VR quality preset and a choice of OpenXR runtime.
- No head-lean steering. Comfort options beyond the horizon lock, head-relative audio, performance tuning and showing head turns to others: planned. The VR kiosk: postponed.
- **Standalone VR:** WebXR in the browser app first. Built: stereo view, bike computer, controllers, headset quality levels, trainer via the sensor bridge. Next: measure the frame rate on the headset, then choose WebXR polish, a mobile content tier or a native Android OpenXR app. Distribution by sideloading only.

### OCW Studio (editor)
- A separate desktop editor on the game's own crates and renderer: document core with undo / redo and autosave, 2D map, 3D flight view, test ride. Built.
- **Models:** viewer, validator, try-on, anchor / slot / proxy edits, Blender round trip. Built. Simple mesh tools: planned.
- **Routes:** GPX import with map matching, a planner on the road graph, elevation profile, export; an optional external planner server that the user enters. Built.
- **Worlds:** streamed worlds take no patches – map fixes go to OpenStreetMap and reach everyone with the next build. Building / terrain stamps and a browser version: planned.

### Kiosks
- Kiosk screens run the app in show mode and join the public server; they start only when the user starts them.

## 9 Server, accounts and hosting

- **Backend:** a modular monolith; only what must be central runs on servers. Game server and accounts built; races, friends, groups, history sync and the web companion planned.
- **Sign-in:** our accounts service is the only token issuer; Google or e-mail (Strava later); desktop via the system browser, kiosks and headsets by device code. Anonymous riding stays allowed. Built.
- **Home page and account site:** overview, download, profile, security, data export and deletion, the rider's look and workshop. Built.
- A device switching accounts keeps the old account's things; sign-out asks whether to delete them. Decided.
- **Game server** loads only the blocks its riders need and opens new rooms on the newest world version. Built. Live switch of running rooms: planned.
- **Web companion** (account, history, social, events, routes, maps from our own tiles): planned.
- **Hosting is private:** the hosted server's extras, the accounts service and the deploy kit live in the private hosting kit; the public code keeps the game library, a plain server and the interfaces and never depends on the kit.
- **Deploy servers** host what the public sees and are never build or test machines.
- **Public server:** the default for every app; HTTPS and voice on the standard port.
- **Test and production:** the test server follows the latest checked main build; production runs only releases.
- Tiles and releases are served from our own files site; a CDN later.

## 10 Building, testing, releasing

- **Remote builds only:** all building and testing runs on the build machines, never on the coordinator; heavy local work is memory-capped. Jobs go to the least busy capable machine; platform-independent checks also run on the Mac; Windows tests run once a day as a catch-up.
- The build dashboard sets which machines build, their slots and priority, and shows jobs, queue, disks, agents and open questions.
- **Checks run only what changed** (per-crate fingerprints); a nightly full run and a weekly traced run catch missing inputs.
- **Merge queue:** branches that passed their own check are queued and merged in batches on one merge lane, checked once and pushed; failing branches go back. Spec version numbers are given at landing. Built; bisection of a failed batch: planned.
- A shared cleanup rule set and a janitor keep disks small.
- **Testing:** no step without unit tests; tests run without hardware, network, GPU, speakers or microphones; made-up names only; every bug fix gets a regression test at the layer where the rider saw it; smoothness tests block merges, frame-rate numbers only warn; a networked multiplayer test with bots; every test picture and video archived.
- **Releases:** every release bumps the version, is published on GitHub, mirrored on our files site and moves `latest`. Packages: AppImage / tar.xz, Windows zip, macOS app bundle and DMG; no package bundles a world.
- **A production release updates everything together** – server, maps, web page, ride page and workshop app – from the release's published files, checked by hash, never rebuilt.
- Windows installer (per user, optional Studio and server, update check, link handler): planned. Signed updates, error monitoring, security audits: planned.
- **Art project:** a build diary with a video per build day lives in its own repository.

## 11 Licensing, security and privacy

- Code: MIT / Apache-2.0.
- OSM data is ODbL: the derived road graph is offered under ODbL; maps and renders carry "© OpenStreetMap contributors"; no public OSM tile servers at runtime.
- Only openly licensed imagery and assets, each with a licence entry; openly licensed third-party models only when attribution is all they require.
- Encrypted connections, OIDC sign-in, server-side authorization, rate limiting; signed worlds and updates; user-made worlds load only after trusting the user's key.
- Personal, voice and training data kept separate; downloads carry no tracking; voice is never recorded.
- Test data and pictures show only made-up people; test media never capture a whole desktop.

## 12 State of the phases

| Phase | Goal | State |
|---|---|---|
| 1 Foundation | Workspace, app, simulation, protocol, headless server, console, cross-platform checks | Built (minimum-spec hardware run open) |
| 2 Bicycle and sensors | Ride with a real smart trainer: BLE, physics, drafting, SIM / ERG, workouts, FIT | Built |
| 3 OpenStreetMap world | Ride a real place: road graph, terrain, meshes, tiles, GPX routes, junctions | Built |
| 4 Riders, bikes, workshop | Models, animation, workshop, parts, hearts, character editor | Built except a few items |
| 5 Multiplayer | Accounts, networked server, group rides, races, leaderboards, web companion | Partly built (backend open) |
| 6 Voice | Always-on spatial voice with settings | Built; browser bridge and packaging planned |
| 7 Production readiness | Performance, large regions, history, rebinding, installers, updates, audits | Partly built |
| 8 Regional look | The world looks like the real place under open licences | Built (real 3D buildings postponed) |
| 9 Sky, time, seasons, weather | Real sky, seasons and weather of the place, time and weather machines | Built (stars postponed) |
| 10 Browser app | The full app in the browser | Mostly built (backend sensor relay open) |
| 11 PC VR | Ride in a PC headset via OpenXR | Partly built |
| 12 Collisions and damage | Solid riders and objects, crashes, damage | Built |
| 13 Unicorn mode | Fly through the world to inspect it | Built (VR part planned) |
| 14 Standalone VR | Ride in a headset without a PC | WebXR partly built; native waits for measurements |
| 15 Model files | 3D objects as glTF files, editable in Blender | Mostly built |
| 16 OCW Studio | Editor for models, worlds and routes | Largely built |
| 17 ANT+ | ANT+ sensors through a USB stick | Built without hardware |
| 18 Traffic | Road traffic, aircraft and UFOs | Mostly built |

## 13 Open questions

- Default at a road that continues as a stretch closed to bikes with no junction.
- Whether sidewalks and crossings opened for bikes join the road graph.
- How road walls standing on another road (roads mapped above each other) are resolved.
- How the remaining road rules above zero become build gates.
- Which reasons count as "cannot hear you" for the headphone sign.
- Whether the brand font may be redistributed.
- Standalone VR: which path follows the headset frame-rate measurement.
- Standalone VR: a Bluetooth fallback on the headset (postponed until native work).
- A key for all-day live aircraft data (on hold).
- Missing source statistics for vegetation (species shares, crop data, altitude limits).
