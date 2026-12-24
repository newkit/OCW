#!/usr/bin/env python3
"""Writes the glasses-* scenes of scripts/scenes.toml to stdout (spec 14
Phase 4, 4C Cycling glasses): seven made-up riders - women and men, skin
tones, hair, helmets - each with one of the pairs that cost hearts, close
up from the front, three-quarter and from the side; the same riders in the
free sport wrap (the same places before); the dressing room's picker
and a short ride video."""

R = [
    # pair id, key, name, kg, cm, bike, character, kit, parts, frame, text
    ("budget.entry", "budget", "Ada Rider", 58, 168, "road",
     "--body b --shape normal --face oval --face-slider 1 --age 20s --hair ponytail --hair-colour auburn --skin 2 --lips rose",
     "--pattern band --jersey #1E88E5 --second #F2F2EE --helmet #F2F2EE", [], None,
     "fair skin, auburn ponytail, the free road helmet: the entry-level shield, smoke lens, black"),
    ("retro.mid", "retro", "Cyd Sprinter", 82, 184, "road-aero",
     "--body a --shape normal --face square --age 40s --hair crew-cut --hair-colour #3B2A20 --skin 11 --beard short-boxed",
     "--pattern stripes --jersey #FDD835 --second #1E1E22 --helmet #1E1E22", ["helmet.aero-road.top"], None,
     "brown skin, short boxed beard, the aero road helmet: the retro square shield, mirror gold, cream"),
    ("casual.mid", "casual", "Eve Tourer", 66, 171, "gravel",
     "--body b-curvy --shape normal --face heart --face-slider 0 --age 30s --hair bob --hair-colour black --skin 6 --lips berry",
     "--pattern plain --jersey #00897B --second #F2F2EE --helmet #F2F2EE", ["helmet.red-fedora.entry"], None,
     "light brown skin, black bob, the red fedora: the casual sunglasses, brown"),
    ("shield-half.upper", "shield-half", "Finn Gravel", 72, 180, "road-aero",
     "--body a --shape slim --face long --age 30s --hair short-textured --hair-colour blond --skin 3 --beard stubble",
     "--pattern chevrons --jersey #3949AB --second #F2F2EE --helmet #E53935", ["helmet.light.top"], None,
     "fair skin, blond, stubble, the light helmet: the half-frame shield, mirror blue, black"),
    ("twin-half.upper", "twin-half", "Jo Baroudeur", 60, 172, "road",
     "--body b-athletic --shape slim --face fine --face-slider 2 --age 20s --hair boxer-braids --hair-colour black --skin 15 --lips nude",
     "--pattern sash --jersey #F4511E --second #F2F2EE --helmet #F2F2EE", [], "#E53935",
     "very dark skin, boxer braids, the free road helmet: the twin-lens half frame, mirror red, its frame in red"),
    ("shield-rimless.upper", "shield-rimless", "Bea Climber", 55, 165, "road",
     "--body b --shape slim --face round --face-slider 1 --age 50s --hair low-bun --hair-colour light-brown --skin 8",
     "--pattern stripes --jersey #D81B60 --second #F2F2EE --helmet #F2F2EE", ["helmet.light.top"], None,
     "tan skin, greying low bun, the light helmet: the rimless shield, rose"),
    ("shield-full.top", "shield-full", "Gus Climber", 64, 174, "road-aero",
     "--body c --shape skinny --face classic --age 60s --hair side-part --hair-colour brown --skin 13 --moustache classic",
     "--pattern plain --jersey #43A047 --second #F2F2EE --helmet #F2F2EE", ["helmet.aero-road.top"], None,
     "dark skin, grey moustache, the aero road helmet: the full-frame shield, mirror green, white"),
]
V = [
    ("front", 180, 0, "from the front"),
    ("threeq", 140, -4, "three-quarter"),
    ("side", 90, 0, "from the side"),
]


def riders(n, kg, cm, bike):
    return (f'active = \\"{n}\\"\\n[[rider]]\\nname = \\"{n}\\"\\n'
            f'weight_kg = {kg}.0\\nheight_cm = {cm}.0\\nbike = \\"{bike}\\"\\n')


def dressed(r, pair=True, hearts=3000):
    """The timed commands that dress rider r (without the pair: the free
    sport wrap)."""
    pid, key, n, kg, cm, bike, ch, kit, parts, frame, text = r
    at = [f"1=hearts.grant {hearts}", f"1.2=character {ch} --glasses 2", f"1.4=kit.design {kit}"]
    at += [f"1.6=workshop.buy {p}" for p in parts]
    if pair:
        at.append(f"1.8=workshop.buy glasses.{pid}")
        if frame:
            at.append(f"2=character --glasses-frame {frame}")
    return at


def scene(name, text, args, r, at, tail):
    at = ", ".join(f'"{a}"' for a in at)
    print(f'''
[[scene]]
name = "{name}"
description = "Cycling glasses (4C): {text}"
args = ["--route", "hills", {args}]
riders = "{riders(r[2], r[3], r[4], r[5])}"
at = [{at}]
{tail}''')


DAY = ["0.5=time 2026-06-21 15:00", "0.5=hud off", "0.5=hud.profile off"]
print("""
# Cycling glasses (4C Cycling glasses): the seven pairs that cost hearts, each
# on another made-up rider, and the same riders in the free sport wrap; the
# picker; on the road. Written by scripts/glasses-scenes.py.""")
for r in R:
    for v, yaw, pitch, vt in V:
        scene(f"glasses-{r[1]}-{v}", f"{r[2]}, {vt} - {r[-1]}", '"--bots", "0", "--power", "150"', r,
              DAY + dressed(r) + [f"4=camera.closeup face {yaw} {pitch} 0.38"], "shot = 9\npick = false")
    scene(f"glasses-{r[1]}-before", f"{r[2]}, from the front, in the free sport wrap (as before the new pairs)",
          '"--bots", "0", "--power", "150"', r,
          DAY + dressed(r, pair=False) + ["4=camera.closeup face 180 0 0.38"], "shot = 9\npick = false")
r = R[0]
scene("glasses-picker", f"the dressing room's glasses - {r[2]}, None, Sport wrap and Round, then the seven pairs (all free here: the desktop's local ride is Training mode; the prices in hearts: make test-workshop-web), the retro shield focused",
      '"--bots", "0", "--power", "0"', r,
      dressed(r, pair=False) + ["2.2=workshop open", "2.8=workshop.dress face glasses", "7=workshop right", "7.4=workshop right", "7.8=workshop right"],
      "shot = 12\npick = false")
r = R[4]
scene("glasses-picker-worn", f"the dressing room's glasses - {r[2]} wears the twin-lens half frame, owned and marked",
      '"--bots", "0", "--power", "0"', r,
      dressed(r) + ["2.4=workshop open", "3=workshop.dress face glasses"], "shot = 12\npick = false")
scene("glasses-frame-picker", f"the dressing room's frame colours - {r[2]} with the twin-lens half frame",
      '"--bots", "0", "--power", "0"', r,
      dressed(r) + ["2.4=workshop open", "3=workshop.dress face frame-colour"], "shot = 12\npick = false")
r = R[3]
scene("glasses-ride", f"{r[2]} on the Hills route in the half-frame shield, from the front at riding distance",
      '"--bots", "4", "--power", "220"', r,
      DAY + dressed(r) + ["4=camera.orbit 165 6 2.6"], "shot = 10\nvideo = 8\nwarmup = 6\npick = false")

# The self-tinting lens (4C, S2): the same rider and place in the sun, under
# an overcast sky and at night, both ends of the lens in the dressing room.
LENS = "2.2=workshop.buy lens.self-tinting.mid"
CLOSE = ["4=camera.closeup face 180 0 0.38"]
for key, r, when, sky, text in [
    ("sun", R[2], "2026-06-21 13:00", "clear", "in full sun: dark"),
    ("overcast", R[2], "2026-06-21 13:00", "overcast", "under an overcast sky (the shade the app knows): nearly clear"),
    ("night", R[2], "2026-06-21 23:00", "clear", "at night: clear"),
    ("shield-sun", R[4], "2026-06-21 13:00", "clear", "the twin-lens half frame in full sun: dark"),
    ("shield-overcast", R[4], "2026-06-21 13:00", "overcast", "the twin-lens half frame under an overcast sky: nearly clear"),
]:
    scene(f"glasses-tinting-{key}", f"the self-tinting lens - {r[2]}, {text}",
          '"--bots", "0", "--power", "150"', r,
          [f"0.5=time {when}", f"0.6=weather {sky}", "0.5=hud off", "0.5=hud.profile off"] + dressed(r) + [LENS] + CLOSE,
          "shot = 45\npick = false")
r = R[2]
scene("glasses-lens-page", f"the dressing room's lens page - {r[2]}: the self-tinting lens focused, half dark and half clear in its tile",
      '"--bots", "0", "--power", "0"', r,
      dressed(r) + ["2.4=workshop open", "3=workshop.dress face lens", "7=workshop right"], "shot = 14\npick = false")


def in_tunnel(name, text, r, at, tail):
    """A scene on the Vaduz-Malbun route (the Steg tunnel, km 8.75-9.4)."""
    at = ", ".join(f'"{a}"' for a in DAY + dressed(r) + [LENS] + at)
    print(f'''
[[scene]]
name = "{name}"
description = "Cycling glasses (4C): {text}"
world = true
args = ["--world", "{{world}}", "--route-file", "{{world_dir}}/vaduz-malbun.route", "--no-neighbours", "--bots", "0", "--power", "400"]
riders = "{riders(r[2], r[3], r[4], r[5])}"
at = [{at}]
{tail}''')


in_tunnel("glasses-tinting-tunnel", f"the self-tinting lens - {R[2][2]} in the Steg tunnel (km 9.0) after half a minute: clear", R[2],
          ["0.5=fps off", "2.5=teleport 9.0"] + CLOSE, "shot = 45\npick = false")
in_tunnel("glasses-tinting-video", f"Video: {R[4][2]} rides into the Steg tunnel with the self-tinting lens, which clears; then (a cut) out at its upper end, where it darkens", R[4],
          ["0.5=fps off", "2.5=teleport 8.71"] + CLOSE + ["42=teleport 9.37"], "warmup = 6\nvideo = 58\npick = false")
