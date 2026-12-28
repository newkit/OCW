# Reference board: Liechtenstein

Reference photos for the look of the Liechtenstein world (spec Phase 8D):
links only, never copies. Looking is free; pixels may only be used from
files whose licence is accepted by spec Phase 8A (CC0, public domain,
CC BY with attribution) – CC BY-SA files stay reference-only.

## Ground and roads (Phase 8 T1 / T2, 2026-11-13)

Collected from Wikimedia Commons (categories Malbun, Roads in Liechtenstein,
Rhine in Liechtenstein, Triesenberg) before choosing the ground and road
materials and their blending.

| Photo | Licence | What it shows |
|---|---|---|
| [Kreisverkehr in Malbun (2026-07-10)](https://commons.wikimedia.org/wiki/File:Kreisverkehr_in_Malbun_(2026-07-10).jpg) | CC BY-SA 4.0 (reference only) | Malbun in summer: light grey limestone boulders, smooth medium-grey asphalt, dark timber chalets with light plaster ground floors, steep forested slopes above |
| [LI Malbun 0710 003](https://commons.wikimedia.org/wiki/File:LI_Malbun_0710_003_(17062841118).jpg) | CC BY-SA 2.0 (reference only) | Malbun village street: plaster and timber houses, grey asphalt, limestone cliffs in cloud |
| [Road Gamprin-Schellenberg 01](https://commons.wikimedia.org/wiki/File:Road_Gamprin-Schellenberg_01.jpg) | CC BY 4.0 | Typical country road: medium-grey asphalt, white dashed centre line, guard rail, beech forest with a steep grass verge |
| [Blumenwiese Gnalp 2](https://commons.wikimedia.org/wiki/File:Blumenwiese_Gnalp_2_%E2%80%93_WAF_300_J_FL.jpg) | CC0 | Mountain hay meadow near Gnalp (Triesenberg): long grass, yellow and white flowers – meadows read yellow-green, not lawn-green |
| [LIE Vaduz, Bannholz, Aussicht 0010](https://commons.wikimedia.org/wiki/File:LIE_Vaduz,_Bannholz,_Aussicht_0010.jpg) | CC BY 4.0 | The Rhine valley from above Vaduz: a patchwork of green fields and meadows, rows of trees, light grey gravel banks of the Rhine, Vaduz' houses |
| [3113-3117 - Schaan-Vaduz - Rheindamm](https://commons.wikimedia.org/wiki/File:3113-3117_-_Schaan-Vaduz_-_Rheindamm.jpg) | CC BY-SA 2.5 (reference only) | The Rhine dam: wide light grey-beige gravel tracks on the crest and along the foot, grass embankments, the river grey-green |
| [Between Steg and Triesenberg](https://commons.wikimedia.org/wiki/File:Between_Steg_and_Triesenberg,_Liechtenstein_-_panoramio.jpg) | CC BY 3.0 | The Malbun road between Steg and Triesenberg (listed by title; to look at next) |
| [Feld in Frühling, Rennhof](https://commons.wikimedia.org/wiki/File:Feld_in_Fr%C3%BChling,_Rennhof,_Liechtenstein_-_panoramio.jpg) | CC BY-SA 3.0 (reference only) | Farmland in the valley in spring (listed by title; to look at next) |
| [Alpine Rhine in Vaduz](https://commons.wikimedia.org/wiki/File:Alpine_Rhine_in_Vaduz,_Liechtenstein,_20250502_1328_8610.jpg) | CC BY 4.0 | The Rhine at Vaduz (listed by title; to look at next) |
| [Triesenberg, Bergstrasse 03](https://commons.wikimedia.org/wiki/File:2018-10-05_Liechtenstein,_Triesenberg,_Bergstrasse_(KPFC)_03.jpg) | CC BY-SA 4.0 (reference only) | Bergstrasse in Triesenberg (listed by title; to look at next) |

What we took from them for T1 / T2:

- **Rock:** light grey layered limestone (ambientCG Rock 023), not the brown
  sandstones of most rock libraries.
- **Meadows:** a dense, slightly yellowish grass (ambientCG Grass 004); the
  far colour comes from the material's mean, so valleys stay green, slopes
  under 60 % grass.
- **Gravel:** light grey river pebbles for the Rhine banks and the land
  classes "bare" and partly "water" (ambientCG Rocks 006); the dam tracks are
  OSM `surface=gravel|compacted` → gravel road (ambientCG Gravel 022).
- **Asphalt:** medium-grey fine aggregate (ambientCG Asphalt 015); the
  centre line stays the generated marking.
- **Farmland:** brown soil mixed with meadow in patches (fields are green
  most of the season).

## Shutters and front doors (realism plan TX29a, 2026-12-23)

Read from the two photos of Malbun above (spec 4.6 *Shutters and doors*):

- **All kinds side by side, painted as often as brown:** red panelled ones on
  a guest house, blue ones with slats on a block of flats, dark brown ones on
  a white chalet. So the style `alpine` mixes slats, panels and boards.
- **Not drawn yet:** the red and the blue; every house of a window style
  still has that style's one shutter colour.
- **Front doors** cannot be made out; panels, boards and smooth ones are a
  guess.
