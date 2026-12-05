# Fonts

Third-party fonts bundled into `ocw-desktop` (compiled in with
`include_bytes!` in `crates/ocw-render/src/font.rs`, so the binary needs no
font files at run time). Each font keeps its own licence; it is not covered
by the MIT/Apache-2.0 licence of the code.

| File | Font | Version | Licence | Source | SHA-256 |
|---|---|---|---|---|---|
| `Oswald-Bold.ttf` | Oswald Bold, © 2016 The Oswald Project Authors | the variable font of google/fonts (fetched 2026-12-01), instanced at weight 700 and subset (Latin-1, Latin Extended-A, dashes, quotes, €, ™, arrows; kern, liga) with fontTools 4.55.3 – see below | SIL Open Font License 1.1 (no Reserved Font Name), [`OFL-Oswald.txt`](OFL-Oswald.txt) | [google/fonts `ofl/oswald`](https://github.com/google/fonts/tree/main/ofl/oswald) (`Oswald[wght].ttf`, SHA-256 `5b38c246e255a12f5712d640d56bcced0472466fc68983d2d0410ec0457c2817`) | `1d901f2339c03b510925606d36a16114493fdfcc640e680cd1a19a45c27d39a1` |
| `NotoColorEmoji-Ride.ttf` | Noto Color Emoji, © 2013 Google LLC | 2.057 (`noto-emoji` commit fc4ca365, fetched 2026-12-05), subset to U+1F6B4 (bicyclist), U+1F3FB (light skin tone) and U+200D with their ligature (the colour bitmaps, CBDT) with fontTools 4.55.3 – see below | SIL Open Font License 1.1, [`OFL-NotoColorEmoji.txt`](OFL-NotoColorEmoji.txt) | [googlefonts/noto-emoji `2D/fonts/NotoColorEmoji.ttf`](https://github.com/googlefonts/noto-emoji/tree/main/2D/fonts) (SHA-256 `15671215ab769fdc7162a045d56fd7d7e477c51b04e6b3c761d914d8fdd6cc44`) | `daac98ed7fa1cbfc0ad9da276230d9c01cf63e497588d795001db825ae8a1b14` |
| `FiraMono-Regular.ttf` | Fira Mono Regular, © 2012-2015 The Mozilla Foundation and Telefonica S.A. | 3.206 (unmodified, not subset) | SIL Open Font License 1.1, [`OFL.txt`](OFL.txt) | [google/fonts `ofl/firamono`](https://github.com/google/fonts/tree/main/ofl/firamono) | `2e00b0cf3106a3d792f35711b7722740b76c02ee7300ea8c60f940584b7a8ac9` |

Fira Mono is the font Bevy's built-in default is a subset of (ASCII only), so
the UI looks and measures the same (glyphs 0.6 em wide), but now covers
Latin-1, Latin Extended-A (all but U+017F long s), Greek, Cyrillic, the degree sign, arrows
(← ↑ → ↓), bullets (• ●), dashes and the middle dot. The test
`font::tests` checks the characters the UI relies on.

## Headings: the brand font and its open fallback (spec 3.2.7 *Brand font*)

Headings (menu titles, the workshop's station and picker titles, dialog
titles; the web pages' headings) ask for the family list
`"Gobold Uplow", "Oswald", "Fira Mono"`. **Gobold Uplow** – the newk it
typeface, by Situjuh Nazara – is licensed commercially to the project's
owner and **is not in this repository** (nor any subset, conversion or
embedding of it): the apps load it at run time where it is present (the
desktop: `<config dir>/ocw/fonts/`, `--fonts DIR`, `fonts/` next to the
executable; the browser: from the public server's `/fonts/`), and the
test `no_private_font_is_tracked` fails if a Gobold file is ever tracked.
Without it the headings use **Oswald Bold**, a condensed bold sans of a
similar feel, compiled in.

`Oswald-Bold.ttf` was made from the variable font with:

    fonttools varLib.instancer -o Oswald-Bold-full.ttf 'Oswald[wght].ttf' wght=700 --update-name-table
    pyftsubset Oswald-Bold-full.ttf --output-file=Oswald-Bold.ttf \
      --unicodes="U+0020-007E,U+00A0-017F,U+0192,U+02C6-02DD,U+2010-2027,U+2030-203A,U+2044,U+20AC,U+2122,U+2190-2193,U+2212" \
      --layout-features="kern,liga,calt,case,lnum,tnum" --name-IDs="*" --name-languages="*" --notdef-outline

## Emoji: the workshop's "Go Ride! 🚴🏻" (spec 4C *Go Ride*)

Neither Fira Mono nor Oswald has emoji, so the bicyclist of the workshop's
"Go Ride! 🚴🏻" would be a box. The headings' family list ends with
**Noto Color Emoji**, subset to what the UI shows (about 11 KB; Bevy's text
draws its colour bitmaps):

    pyftsubset NotoColorEmoji.ttf --output-file=NotoColorEmoji-Ride.ttf \
      --unicodes="U+1F6B4,U+1F3FB,U+200D,U+FE0F" --layout-features='*' \
      --name-IDs='*' --notdef-outline

A new emoji in the UI is added to the `--unicodes` list and the subset made
again; the test `font::tests::the_go_ride_label_has_every_glyph` checks the
label's glyphs.
