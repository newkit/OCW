# Colour reference pictures

How the game should look: the user graded test pictures of the game by hand,
and `make test-colour` measures how far today's renders are from them
(SPECIFICATION.md 11.4.5; `scripts/colour_grade.py`).

- **Content:** sRGB JPEGs, converted once from the Display P3 exports (what
  sRGB cannot show is clipped), at most 1920 pixels long, without any
  metadata – a test refuses a file that carries some.
- **Source and licence:** the user's own edits of our own renders, under the
  repository's licence (MIT or Apache-2.0). The worlds in them are made from
  OpenStreetMap data, © OpenStreetMap contributors (ODbL).
- **Adding one:** `scripts/capped.sh -- python3 scripts/colour_grade.py import
  EDIT NAME --original PICTURE` writes `NAME.jpg` here and prints the
  `[scene.reference]` lines for the scene `NAME` in
  `scripts/colour-reference-scenes.toml`.

The files are Git LFS objects (`git lfs pull`).
