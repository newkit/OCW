# artwork/3dmodels – the model files of Open Cycling World

Every 3D object with a fixed shape is a **glTF 2.0** file here (`.glb`), read
by the app at run time through `ocw_assets::library` (spec §14 Phase 15).
The files are **Git LFS** objects (`.gitattributes`; spec Q2): a clone needs
`git-lfs` (`make deps`) and, when its LFS filter skips downloads,
`git lfs pull`. A pointer file instead of a model is reported by the build
and the loader.

Own models are licensed **MIT OR Apache-2.0** like the rest of `artwork/`.
Third-party models are welcome when their licence asks no more than
attribution (CC0-1.0, CC-BY-4.0, MIT, Apache-2.0, BSD; spec Q3), with the
author, source URL and attribution text in `manifest.toml`; never
share-alike, non-commercial or no-derivatives licences, never brands.

## Folders

| Folder | Kind | Contents |
|---|---|---|
| `bikes/` | `bike` | one bike per physics profile, with `lod1`; named bikes on a profile's frame – `bike-road-aero-newkit`, the "newk it" bike (the user's own design and brand, used with permission; spec 14 Phase 15, 15Q) |
| `riders/` | `rider` | the rider (`rider-body`) and its far model (`rider-body-low`) |
| `wear/` | `wearable` | helmets, the status signs of spec §2.6 (headphones, VR headset, the X over a muted mouth), the riders' heads and the seven pairs of cycling glasses (`glasses-*`), later caps, worn at an anchor |
| `parts/<slot>/` | `part` | catalogue parts by workshop slot (later, M3) |
| `props/` | `prop` | the point obstacles (`bollard-round`, `post-hexagonal`, `pylon-pyramid`, `block-concrete-box`, `gate-swing`, `barrier-lift-arm`, `barrier-cycle-staggered`, `barrier-post-hexagonal` for any other barrier), the street lamps (`lamp-street-arm-main` 8 m, `-road` 6 m, `-path` 4.5 m) – drawn by the game from these files (spec 15H MX); the phone of the status signs (held in the hand: its origin is its centre) |
| `flora/` | `plant` | at least three shape variants per plant species, each with `lod1`; `flora/close/` the detailed trees near the camera and `flora/ground/` the small plants beside the road (grass, stalks, ferns, low shrubs), both made by `tools/plantgen` and without `lod1` |
| `creatures/` | `creature` | the cow of the UFOs' beam scene (`cow-grazing`: the root `cow`, its far model under `lod1`; spec 18E T9); the unicorn (`unicorn-winged`): a node per joint (`body`, `neck`, `head`, `hip_fl` … `knee_hr`, `wing_l`, `wrist_l`, `primaries_l_0` … `_2`, `mane_0` … `_7`, `tail_0` … `_7`) that the game's flight animation turns; the far model under `lod1` on the same joints named `<joint>_lod1` |
| `workshop/` | `workshop` | the workshop's pieces – stand, workbench, hooks and rail, pegboard, parts shelf, mirror, changing bench, locker, kit rail, window, lamps – and the room's slabs 1 m long (floor, walls, ceiling, skirting) that the game scales to the room; anchors `anchor_clamp`, `anchor_glass`, `anchor_hook`, `anchor_card` |
| `vehicles/` | `vehicle` | the traffic (spec 14 Phase 18, 18E T6): `car-hatchback`, `car-saloon`, `car-suv`, `van-panel`, `lorry-rigid-box`, `lorry-articulated-box` (the semi-trailer on its node `trailer`), `bus-city`, `motorbike-touring` (with its rider), `tractor-farm`, `airliner-twinjet`, `plane-high-wing`, `glider-sailplane`, `helicopter-light`, `balloon-hot-air`, `ufo-saucer` – generic shapes, no makes or logos, each with `lod1` |
| `sources/` | – | Blender sources (`.blend`), never loaded |

## The contract (spec §14 Phase 15, 15B)

- **Units and axes:** metres, +Y up, glTF's +Z is the model's front (the app
  turns it to its −Z). In Blender the model faces −Y (the *Front* view) and is
  exported with "+Y up".
- **Origin per kind:**

  | Kind | Origin |
  |---|---|
  | bike | ground contact under the bottom bracket |
  | rider | between the sit bones |
  | wearable | its anchor on the rider (`head`, `face`, `foot_l`, …) |
  | part | its hotspot `hs_<slot>` on the bike |
  | prop | the foot centre, on the ground |
  | plant | the stem base |
  | creature | under the body's centre |
  | workshop | the point where `workshop::room` places it: on the floor, its wall or the ceiling (wall and ceiling pieces hang above it; not checked) |
  | vehicle | on the ground under the centre of the wheelbase (aircraft, balloon, UFO: under the body's centre, standing on its gear, skids, basket or legs) |

- **Node names are the interface:** anchors `anchor_<name>`, workshop
  hotspots `hs_<slot>`, moving parts by role (`wheel_front`, `crank`,
  `pedal_l`, the rider's rig names), LOD nodes `lod1` (plants: also `lod2`,
  `billboard` later), collision proxies `col_<shape>` (never drawn).
- **Materials are paint slots** (`ocw_assets::slots`): `frame`, `jersey`,
  `helmet`, … for bikes and riders; `leaf`, `needle`, `bark`, `dry` for
  plants; `coat`, `horn`, `feather`, `mane_rider`, `rainbow_0` … `rainbow_7`
  for the unicorn; `floor_concrete`, `wall`, `workshop_wood`, `workshop_steel`, `mirror`, … for the
  workshop pieces. The app tints the slots (the rider's look; a plant's own shade and
  the season); colours in the file are the defaults. Vertex colours
  (`COLOR_0`) multiply the slot's colour, as in glTF (the plants' shading).
- **Metadata in `extras`, never physics:** the asset carries
  `extras.ocw = { "schema": 1, "kind": …, "id": … }` plus per kind: a bike's
  `profile`, its `frame` geometry numbers and `sizing` (the reference rider
  height and the saddle travel: the loader fits the frame to every rider
  height, so a new size needs no new file – spec Q7); a plant's `species`,
  `variant`, `height_m`; a wearable's `anchor`; a prop's `osm` tag and its
  `fit` (below); `held: true` on a model held in the hand (the phone): its
  origin is where the hand holds it, so the validator does not check it
  against the ground (`bounds.below-ground` / `above-ground`).
  Physics keys (`mass`, `cda`, `crr`, …) are rejected.
- **Vertex colours stay at most 1; `extras.ocw.shade_scale` brightens
  them** (spec 15G Q11 (a)): Blender keeps vertex colours as 8 bits,
  clamped to 1, so a file whose shading reaches above its paint colour (the
  plants' sunlit leaves, up to 1.1 ×) stores the colours divided by
  `shade_scale` (1 – 2, checked by the validator) and the game, the browser
  app and OCW Studio's viewer draw every vertex colour of the file times
  it. Blender drops the asset's extras; `model import` keeps the key from
  the file it replaces.
- **Rider and kit fit.** Regenerate the rider body and its wearables together
  with `ocw-assets model export-all`. Each bike file also includes a distant
  seated rider in `lod1`. Re-export it when the far body changes and check
  the changed meshes with `make models-diff BASE=origin/main`.
  All seven faces and both ends of each morph share the eye and glasses
  anchors. An open lid clears the eye. Check the whole blink with the
  `blink` command, including half closure. The moving lid passes under
  the upper fold and follows the width of the opening through the morph.
  Taper the white where the two lids meet. Follow the columns of the cheek
  and forehead mesh with the brow. At the edge of a beard, blend into
  the same skin normals and tint. The vertex colour of facial hair holds
  density in red and shade in green. The difference between blue and red
  carries the warmth multiplied by the uncovered fraction. Equal red and
  blue retain the older shading. Leave the separate scalp hair flow
  coordinates unchanged. Fit both nostrils to the triangles
  under the nose throughout the morph. Raise the sides of each jaw towards
  the ears, leaving the central line from the chin to the throat in place.
  Fit the helmet straps to this curve. The rim of the jaw and the bare
  edge of the hair close inside the skull. End the short and buzz cuts
  at the head joint so they stay clear of a turning neck.
  The jersey joins the yoke and collar on shared edges, and each glove
  has to clear the forearm at its cuff. Taper the seat into the thighs
  on both the bib and skinsuit. Check the rear contour in the standing
  mirror as the rider shifts weight. Keep the lowest point on the saddle.
  The shoes share a profile from heel to toe, with a flat sole across
  the cleat and a raised toe box.
  Keep the heel and toe on the same closed mesh when adapting that profile.
  Keep the rest coordinates used by `gear.wesl` for seams and grippers.
  Check the fit and triangle limits with `cargo test -p ocw-assets --lib`,
  then check the tracked models with `ocw-assets model export-all --check`.
- **Both faces of a leaf are their own triangles with their own normals**,
  each normal on its triangle's front (Blender turns a normal that points
  behind its face), and no triangle without area.
- **How a prop is fitted to its place** (`ocw_assets::props`): `extras.ocw.fit
  = { height_m, sink_m, span_m?, reach_m? }` – the file's height above the
  ground, how deep it is set into the ground (the mesh starts at the origin;
  the game lowers it by `sink_m`), the width a gate spans across (model X),
  the reach of a lamp's arm (model +X). A bollard of another height is
  scaled vertically by `(h + sink) / (height + sink)`. Node extras
  `ocw.span` = `stretch` (default: bars, arms) / `move` (posts keep their
  thickness), `ocw.reach` = `stretch` (the arm, from its node's origin) /
  `move` (the head and its `anchor_light`), `ocw.ground` = `model` (default:
  on the ground under the origin) / `node` (a post on the ground under its
  own origin) / `drape` (bars and rails following the slope); children
  inherit them. Collision proxies `col_box*` / `col_cylinder*` /
  `col_capsule*` are either a modelled mesh (its bounds) or an empty (the
  unit shape, half extents 1, scaled by the node) – both are read
  (`props::proxies`; spec 15H Q9 is open); the exported props use empties.
- **Budgets** (triangles; the validator checks them):

  | Object | Near | Far (`lod1`) |
  |---|---|---|
  | bike | 15 000 | 4 000 |
  | rider | 8 000 | 4 000 |
  | creature | 3 500 | 800 |
  | wearable | 1 500 | – |
  | part | 1 500 | – |
  | prop | 1 500 | 300 |
  | plant | 2 000 | 200 |
  | plant in `flora/close/` | 2 500 | – |
  | plant in `flora/ground/`: `grass-…` / `fern-…` / `shrub-…` | 60 / 120 / 200 | – |
  | workshop piece | 10 000 | – |
  | vehicle: car, van / lorry, bus / motorbike (with its rider) / tractor | 3 800 / 6 000 / 9 000 / 4 800 | 720 / 600 / 500 / 450 |
  | vehicle: airliner / small plane, glider / helicopter / balloon / UFO | 3 000 / 1 500 / 2 500 / 1 000 / 1 500 | 300 / 200 / 300 / 150 / 200 |

  Textures (later): at most 1024², power of two, embedded. The validator
  warns above 2 MB per file.
- **Ground plants** (`flora/ground/`, spec 4.6.2 *Real plants near the
  camera*): made for a bit of ground detail of the size `extras.ocw.size_m`
  and drawn scaled by the bit's own; slots `leaf` (the bit's colour; its mean
  shade over the leaves' area is 1), `leaf_core` (the same colour, the dark
  inside of a shrub), `bark` and `petal` (by their vertex colours). Leaves are
  single sheets, drawn from both sides, their normals leaning up.
  `TEXCOORD_0.x` is the height above the ground, `TEXCOORD_1` is kept for
  pictures: across the part (0 – 1) and along it from its foot to its tip.
- **Vehicles** (`kind = "vehicle"`, spec 18B *Models*): `extras.ocw.class` is
  one of `car`, `van`, `lorry`, `bus`, `motorbike`, `tractor`, `airliner`,
  `small_plane`, `glider`, `helicopter`, `balloon`, `ufo` – it picks the
  budget and the required nodes. Road vehicles have the wheels `wheel_fl`,
  `wheel_fr`, `wheel_rl`, `wheel_rr` (more axles `wheel_r2_l` …; the
  motorbike `wheel_front`, `wheel_rear`), each node at its axle (its mesh
  centred on it, standing on the ground), the lamps `light_head_l/r`,
  `light_brake_l/r`, `light_indicator_fl/fr/rl/rr` (the motorbike one
  `light_head` and `light_brake`) and the collision box `col_box`; powered
  aircraft the navigation lights `light_nav_l` (red, left), `light_nav_r`
  (green, right), `light_tail`, `light_beacon`, plus `prop` or `rotor_main`
  and `rotor_tail`; the balloon `light_burner`, the UFO at least eight
  `light_rim_<n>`; the motorbike its rider `rider` (the slots `jersey`,
  `accent`, `shorts`, `helmet`, `helmet_detail`, `glove`, `shoe`: the game gives
  each rider a kit by the vehicle's seed). Every `light_*` node is a lens drawn only in the lamp slots
  `light_head`, `light_brake`, `light_indicator`, `light_nav_red`,
  `light_nav_green`, `light_white`, `light_glow` (the game lights them).
  The paint slot `body` (a bus: `livery`) is the colour the game varies per
  vehicle; `glass`, `chrome`, `trim`, `plate`, `reflector`, `tyre`, `rim`,
  `display` (a bus's signs) are the others. The front is +Z in the file like
  every model; no physics or driving numbers (`mass`, `speed`, `power`, …) in any extras.
- **Names: function first, then shape:**
  `<folder>/<function>-<shape>[-<detail>][-<variant>].glb`, lower-case ASCII
  letters and digits with hyphens, no colours, no versions. The id of a file
  is its path without `.glb` (`bikes/bike-tt`).
- **Deterministic files:** the writer gives byte-identical files for the same
  model (no timestamps; `asset.generator = "ocw-assets (Open Cycling World)"`),
  so a re-export without changes leaves git clean.

## The manifest

`manifest.toml` has one `[[asset]]` per file: `file`, `kind`, `license`,
`source`, `author`, and per kind `profile` (bike), `species` and `variant`
(plant), `anchor` (wearable); `generator` names the code a file was exported
from. Files without `generator` were made as files (spec Q6: the file is the
source; the status signs of §2.6): the exporters keep their entries.
It is sorted by `file`; the exporters keep it so.

## Tools

```bash
cargo run -p ocw-assets -- validate artwork/3dmodels [--json]   # the contract, licences, budgets (findings with fixes)
cargo run -p ocw-assets -- info artwork/3dmodels/bikes/bike-tt.glb
cargo run -p ocw-assets -- model diff A B [--json]      # structural diff of two files or ids (exit 1: they differ)
make models-diff [BASE=main] [MACHINE=marge]             # model diff of every model file changed against main (also uncommitted ones)
make deps-blender && make test-blender                   # Blender (pinned LTS, no sudo) and the round trip of every file (on marge)
cargo run -p ocw-assets -- model export bikes/bike-tt [--gltf] --out DIR   # an editable copy for Blender
cargo run -p ocw-assets -- model import FILE.glb --kind prop --id post-square [--license … --source … --author …] [--dry-run]
cargo run -p ocw-studio -- --model bikes/bike-tt          # the Models workspace: view, stats, findings, try-on
cargo run -p ocw-assets -- model export-all [--check]    # bikes, riders, helmets from the generators
cargo run -p ocw-render --example export-flora [-- --check]   # the plants
# props/: the obstacle and lamp files are the source (exported once, spec 15H MX; Q6)
ocw-desktop --models artwork/3dmodels                     # read the files from disk (also $OCW_MODELS)
OCW_FLORA=files ocw-desktop …                             # draw the plants from their files
```

Until the generators are removed (spec Q6), the tests check that every
exported file is what its generator makes, mesh by mesh and byte for byte.

## Blender

Import: *File → Import → glTF 2.0*. Export: *File → Export → glTF 2.0* with
**glTF Binary (.glb)**, *Include → Selected Objects* and *Custom Properties*
on, *Transform → +Y Up* on, *Mesh → Apply Modifiers* on, *Materials →
Export*, no Draco compression; *Data → Shape Keys* on (the face files' one
shape key, `female`, is the face's female end, spec 14 Phase 4, 4S F3:
positions only – *Shape Key Normals* off, no sparse accessors). Keep material names as paint-slot names and
node names as they are (Blender adds `.001` to duplicate names: rename them
back). Then validate the folder before committing.

`model import` does the clean-up for you (spec §14 Phase 15, 15D): it strips
Blender's `.001` suffixes where the plain name is free, renames materials
that are close to a paint slot (`Frame.001`, `Bar Tape`), merges a node's
primitives per material, drops unused materials, computes missing normals,
stamps `extras.ocw` and writes the canonical file with its manifest entry. A
model lying on its back (exported without *+Y Up*) or with any contract error
is refused with the findings and their fixes.

Blender's glTF importer drops the asset's `extras` and the copyright (only
node extras survive, as custom properties). So that an edit in Blender does
not lose a bike's `extras.ocw.frame` / `sizing`, a plant's `height_m` or a
wearable's `rider_node`, `model import` keeps the asset's extras keys and
the copyright of the file it replaces wherever the import has none (it never
overwrites a value the import brings); the notes name what it kept.

### The round trip (`make test-blender`, spec 15F)

`make deps-blender` installs the pinned Blender LTS (version and SHA-256 in
`scripts/deps-blender.sh`, the one place; the official tarball from
download.blender.org into `~/.local/opt/blender-X.Y.Z`, linked as
`~/.local/bin/blender`; no sudo, Linux x64; marge has it). `make
test-blender` takes every file of the manifest (`MODELS="bikes/*"` limits
it) through Blender – import, export with the preset above
(`tools/blender/roundtrip.py`, `blender -b`) – back through `model import`
under its own manifest entry, replacing a copy of the committed file, and
`model diff` must report no structural change. The geometry is compared as
drawn: triangles in any order and from any corner, vertices re-indexed,
split or merged (Blender does all of these) and normals within 0.1° are the
same mesh. Without Blender it is skipped with a notice. The summary
(`summary.md`, every command in `roundtrip.log`) goes to
`test-output/blender-roundtrip/`.

`make models-diff` shows the same diff for a review: every model file that
differs between the merge base with `main` (`BASE=…`) and the working tree –
committed, uncommitted or new – with its structural changes, the removed
files and the manifest lines changed. With `MACHINE=marge` git runs here
and the diff there (the old files sent as a tar), for a machine that does
not build.
