# Artwork

Original artwork made for Open Cycling World, licensed like the code
(MIT OR Apache-2.0), except the third-party logo named below. Third-party assets do not go here without a licence
entry (CLAUDE.md, spec §4.6).

## logos/

- `ocw.svg` – the app logo: a unicorn riding a bike over a rainbow (the
  source; edit this one).
- `ocw-<size>.png` – renders of it for icons (16 … 512 px).
- `ocw-studio.svg` – OCW Studio's logo (the editor, `ocw-studio`): a
  horn-gold pencil drawing the rainbow on drafting paper, the rest of the
  rainbow still a dashed construction line. Same tile, sky, rainbow and
  clouds as `ocw.svg`, so the two read as siblings. Original artwork, MIT OR
  Apache-2.0 (stated in the file).
- `ocw-studio-small.svg` – the studio logo simplified for 16 and 32 px
  (four wider bands, a thicker pencil, no grid or sparkles).
- `ocw-studio-<size>.png` – renders for icons (16 … 512 px; 16 and 32 from
  the small variant).

- `aumer92-service-course.svg` – the AUMER*92 SERVICE*COURSE logo (black
  lettering, pink asterisk `#F033A3`, trimmed to the artwork, no background;
  converted from the rights holder's vector PDF with `pdftocairo -svg`). **Not
  original OCW artwork and not covered by the project's MIT / Apache-2.0
  licence:** used with the full permission of the rights holder (granted to the
  project's owner, 2026-12-12). It hangs on the workshop's back wall under the
  "newk it" logo, drawn there as a colour variant (white lettering, the
  asterisk `#E6007D`, on the navy wall; `ocw_assets::posters::draw_aumer92_logo`,
  spec 4P).
- `newkit-logo-outline.svg` – the "newk it" logo (the project owner's own
  artwork: italic magenta `#E6007D` lettering, a thin gap in the wall colour
  `#1F2A39` and a white outline), traced to three filled vector layers with
  potrace (no background). Hangs on the workshop's back wall
  (`ocw_assets::posters::draw_newkit_logo`).

The PNGs are made with `scripts/render-logos.sh [LOGO…]` (rsvg-convert; on
marge: `scripts/remote.sh marge run 'scripts/render-logos.sh ocw-studio'`):
`LOGO-<size>.png` from `LOGO.svg`, 16 and 32 px from `LOGO-small.svg` when
there is one. The game's PNGs were made the same way before the script
(`rsvg-convert -w $s -h $s ocw.svg -o ocw-$s.png`); the script reproduces them
byte for byte (rsvg-convert 2.60 on marge, 2026-11-17).

The game's logo is the window icon of `ocw-desktop`, the studio's that of
`ocw-studio` (shared code: `ocw_ui::app_icon`; X11, Windows title bar and
taskbar), the icon of each Windows exe (`crates/ocw-winres`:
`OCW` for `ocw-desktop` and `ocw-server`, `OCW_STUDIO` for `ocw-studio`),
the desktop entry icon (`packaging/linux/ocw-desktop.desktop`,
`ocw-studio.desktop`, installed by each app at start; Wayland compositors
take the icon from it via the app ids `ocw-desktop` / `ocw-studio`), the
AppImage icon (`scripts/build-appimage.sh`, the game) and the `.icns` of the
macOS bundles (`scripts/build-macos-app.sh`; `OCW_APP=studio` for
`OCW Studio.app`).

## 3dmodels/

The 3D models of the app as glTF 2.0 files (Git LFS), with their manifest
and the model contract: see [`3dmodels/README.md`](3dmodels/README.md)
(spec §14 Phase 15).

## textures/

- `workshop/oak-floor-{albedo,normal,roughness}.jpg` – the workshop's oak
  floor (spec 14 Phase 4, 4A *The oak floor*): 1024² copies of the colour,
  normal (OpenGL convention) and roughness maps of **Oak Wood Planks** by
  Dimitrios Savva, Poly Haven (<https://polyhaven.com/a/oak_wood_planks>),
  **CC0 1.0** – not original OCW artwork. The sources are pinned by URL and
  SHA-256 in `assets/materials.toml` (`workshop_oak`); `cargo run -p
  ocw-assets --features tools -- materials workshop-floor` writes these files
  from them and prints their SHA-256 for `ocw_assets::oak_floor::FILES` (a
  test checks them). Git LFS objects like the models.
