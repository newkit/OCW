#!/usr/bin/env python3
"""Writes the hair-* scenes of scripts/scenes.toml to stdout (spec 14
Phase 4, 4N Hair): one made-up rider per hair style - skin tones, ages,
base bodies, hair colours with grey - each under the helmet from the front,
three-quarter and from behind, with the helmet off in the character
editor, and a group at riding distance. The same looks render before and
after a change of the hair (the software close-ups of every style from
every side: the hair-preview example of ocw-assets)."""

R = [
    # key, name, body, age, skin, hair, colour, helmet colour, text
    ("short", "Ada Rider", "a", "30s", 5, "short", "#6B4426", "#E53935", "base body A, 30s, light skin, short brown hair"),
    ("buzz", "Bo Climber", "a", "40s", 13, "buzz-cut", "#15110F", "#F2F2EE", "base body A, 40s, dark skin, black buzz cut"),
    ("long", "Cara Tourer", "b", "20s", 2, "long", "#7E3A24", "#1E88E5", "base body B, 20s, fair skin, long auburn hair"),
    ("tail", "Dee Sprinter", "b", "30s", 9, "ponytail", "#3B2A20", "#212121", "base body B, 30s, tan skin, dark-brown ponytail"),
    ("bun", "Elin Gravel", "b", "50s", 7, "bun", "#D8B27A", "#43A047", "base body B, 50s, light skin, greying blond bun"),
    ("shaved", "Gil Puncheur", "a", "30s", 16, "shaved", "#15110F", "#FDD835", "base body A, 30s, very dark skin, shaved head"),
    ("crew", "Hugo Rouleur", "a", "60s", 4, "crew-cut", "#A0703F", "#3949AB", "base body A, 60s, light skin, greying crew cut"),
    ("textured", "Ivo Baroudeur", "c", "20s", 10, "short-textured", "#3B2A20", "#F4511E", "base body C, 20s, olive skin, short textured dark-brown hair"),
    ("side", "Jon Climber", "c", "50s", 3, "side-part", "#6B4426", "#D81B60", "base body C, 50s, fair skin, greying brown side part"),
    ("curly", "Kofi Sprinter", "c", "30s", 12, "short-curly", "#15110F", "#F2F2EE", "base body C, 30s, brown skin, short black curls"),
    ("afro", "Lena Tourer", "b", "20s", 15, "afro", "#15110F", "#7E57C2", "base body B, 20s, dark skin, black afro"),
    ("pixie", "Mia Gravel", "b", "40s", 1, "pixie", "#B3482A", "#00897B", "base body B, 40s, very fair skin, red pixie cut"),
    ("mid", "Nora Rider", "b", "20s", 8, "mid-length", "#D8B27A", "#212121", "base body B, 20s, light-tan skin, blond mid-length hair"),
    ("longcurly", "Oda Climber", "b", "30s", 14, "long-curly", "#3B2A20", "#FB8C00", "base body B, 30s, dark skin, long dark-brown curls"),
    ("lowtail", "Pia Rouleur", "b", "60s", 11, "low-ponytail", "#15110F", "#F2F2EE", "base body B, 60s, brown skin, greying black low ponytail"),
    ("braid", "Quin Puncheur", "b", "20s", 4, "single-braid", "#C0682E", "#3949AB", "base body B, 20s, light skin, copper braid"),
    ("braids", "Rae Sprinter", "b", "30s", 16, "two-braids", "#15110F", "#E53935", "base body B, 30s, very dark skin, two black braids"),
    ("lowbun", "Sol Tourer", "b", "70+", 5, "low-bun", "#6B4426", "#43A047", "base body B, 70+, light skin, grey low bun"),
    ("locs", "Tam Gravel", "a", "30s", 15, "locs-tied-back", "#3B2A20", "#FDD835", "base body A, 30s, dark skin, dark-brown locs tied back"),
    ("rows", "Uli Baroudeur", "a", "20s", 13, "cornrows", "#15110F", "#F2F2EE", "base body A, 20s, dark skin, black cornrows"),
]
V = [
    ("front", 180, 2, "from the front"),
    ("threeq", 140, -4, "three-quarter"),
    ("back", 25, -10, "from behind (three-quarter)"),
]


def riders(n):
    return (f'active = \\"{n}\\"\\n[[rider]]\\nname = \\"{n}\\"\\n'
            f'weight_kg = 68.0\\nheight_cm = 175.0\\nbike = \\"road\\"\\n')


def character(body, age, skin, hair, colour):
    return (f"--body {body} --shape normal --age {age} --hair {hair} --hair-colour {colour} "
            f"--skin {skin} --beard none --moustache none --glasses 1")


print("""
# Hair (4N Hair, 2026-11-28: the haircuts rebuilt): one look per style,
# under the helmet from the front / three-quarter / behind, the editor's
# bare-head close-up, and a group at riding distance. Made-up rider names
# only. Written by scripts/hair-scenes.py.""")
for k, n, body, age, skin, hair, colour, helmet, text in R:
    ch = character(body, age, skin, hair, colour)
    kit = f"--pattern plain --jersey #5D4037 --second #F2F2EE --helmet {helmet}"
    for v, yaw, pitch, vt in V:
        print(f'''
[[scene]]
name = "hair-{k}-{v}"
description = "Hair (4N): {n}, {vt} - {text}"
args = ["--route", "hills", "--bots", "0", "--power", "150"]
riders = "{riders(n)}"
at = ["0.5=time 2026-06-21 15:00", "0.5=hud off", "0.5=hud.profile off", "1.5=character {ch}", "1.6=kit.design {kit}", "4=camera.closeup face {yaw} {pitch} 0.42"]
shot = 9
pick = false''')
    print(f'''
[[scene]]
name = "hair-{k}-bare"
description = "Hair (4N): {n}, the helmet off in the character editor's face close-up - {text}"
args = ["--route", "hills", "--bots", "0"]
riders = "{riders(n)}"
at = ["0.5=time pause", "0.5=time 2026-06-20 13:00", "2=character {ch}", "2.4=menu workshop-page", "2.8=menu down", "3.2=menu down", "3.6=menu select", "4.0=menu down", "4.4=menu select"]
shot = 9
pick = false''')
k, n, body, age, skin, hair, colour, helmet, text = R[2]
print(f'''
[[scene]]
name = "hair-ride"
description = "Hair (4N): riding distance - {n} ({text}) on the Hills route with six bots in their own looks (orbit camera 4 m behind): the hair at the distance of a ride, the frame-rate overlay on"
args = ["--route", "hills", "--bots", "6", "--power", "220"]
riders = "{riders(n)}"
at = ["0.5=time 2026-06-21 15:00", "0.5=hud off", "0.5=hud.profile off", "1.5=character {character(body, age, skin, hair, colour)}", "4=camera.orbit 20 8 4"]
shot = 12
pick = false''')
# Close-ups of the hairline: the forehead and the temple (helmet off in the
# character editor, the camera nearer), and the temple and sideburn under
# the helmet; light and dark skin, red, grey and black hair.
for k, n, body, age, skin, hair, colour, helmet, text in [R[2], R[6], R[11], R[10]]:
    ch = character(body, age, skin, hair, colour)
    print(f'''
[[scene]]
name = "hair-line-{k}-forehead"
description = "Hair (4N): the hairline at the forehead and the temple, {n} with the helmet off in the character editor, the camera 25 cm off - {text}"
args = ["--route", "hills", "--bots", "0"]
riders = "{riders(n)}"
at = ["0.5=time pause", "0.5=time 2026-06-20 13:00", "2=character {ch}", "2.4=menu workshop-page", "2.8=menu down", "3.2=menu down", "3.6=menu select", "4.0=menu down", "4.4=menu select", "5=camera.closeup face 150 10 0.24"]
shot = 9
pick = false''')
    print(f'''
[[scene]]
name = "hair-line-{k}-temple"
description = "Hair (4N): the temple and the sideburn under the helmet, {n} 25 cm off - {text}"
args = ["--route", "hills", "--bots", "0", "--power", "150"]
riders = "{riders(n)}"
at = ["0.5=time 2026-06-21 15:00", "0.5=hud off", "0.5=hud.profile off", "1.5=character {ch}", "4=camera.closeup face 120 2 0.25"]
shot = 9
pick = false''')
# The hairline with age (4N Q36 (c)): made-up riders bare-headed in the
# character editor's hair page (the helmet off) at 30s / 50s / 70+ with
# every hairline, from the front and a high three-quarter view, light and
# dark skin, dark, grey and red hair; one more where the age proposes it
# for base body B; and the hair page itself with its Hairline row.
H = [
    # key, name, body, age, skin, hair, colour, greying, text
    ("v30", "Vito Rider", "a", "30s", 4, "short", "#3B2A20", "on", "base body A, 30s, light skin, short dark-brown hair"),
    ("w50", "Wes Climber", "a", "50s", 14, "crew-cut", "#15110F", "on", "base body A, 50s, dark skin, greying black crew cut"),
    ("x70", "Xan Tourer", "a", "70+", 7, "side-part", "#6B4426", "on", "base body A, 70+, medium skin, grey side part"),
    ("y60", "Yuri Gravel", "c", "60s", 2, "short", "#B3482A", "off", "base body C, 60s, fair skin, red short hair (kept its colour)"),
]
LINES = [("full", "Full"), ("receding", "Receding"), ("thinning-crown", "Thinning crown"), ("both", "Both")]
HV = [("front", 180, 10, "from the front", 0.62), ("top", 150, 50, "from a high three-quarter view", 0.7)]
HAIR_PAGE = '"2.4=menu workshop-page", "2.8=menu down", "3.2=menu down", "3.6=menu select", "4.0=menu down", "4.4=menu down", "4.8=menu select"'
print("""
# The hairline with age (4N Q36 (c)): every hairline bare-headed in the
# character editor, front and high three-quarter. Written by
# scripts/hair-scenes.py.""")
for k, n, body, age, skin, hair, colour, grey, text in H:
    for line, lname in LINES:
        ch = character(body, age, skin, hair, colour) + f" --greying {grey} --hairline {line}"
        for v, yaw, pitch, vt, dist in HV:
            print(f'''
[[scene]]
name = "hairline-{k}-{line}-{v}"
description = "Hairline (4N Q36): {n}, {lname}, bare-headed in the character editor, {vt} - {text}"
args = ["--route", "hills", "--bots", "0"]
riders = "{riders(n)}"
at = ["0.5=time pause", "0.5=time 2026-06-20 13:00", "2=character {ch}", {HAIR_PAGE}, "5.5=camera.closeup face {yaw} {pitch} {dist}"]
shot = 10
pick = false''')
for k, n, body, age, skin, hair, colour, text in [
    ("zoe70", "Zoe Rouleur", "b", "70+", 12, "mid-length", "#3B2A20", "base body B, 70+, brown skin, grey mid-length hair"),
]:
    ch = character(body, age, skin, hair, colour) + " --hairline by-age"
    for v, yaw, pitch, vt, dist in HV:
        print(f'''
[[scene]]
name = "hairline-{k}-by-age-{v}"
description = "Hairline (4N Q36): {n}, the hairline the age proposes for body B at 70+ (thinning crown), {vt} - {text}"
args = ["--route", "hills", "--bots", "0"]
riders = "{riders(n)}"
at = ["0.5=time pause", "0.5=time 2026-06-20 13:00", "2=character {ch}", {HAIR_PAGE}, "5.5=camera.closeup face {yaw} {pitch} {dist}"]
shot = 10
pick = false''')
k, n, body, age, skin, hair, colour, grey, text = H[1]
print(f'''
[[scene]]
name = "hairline-editor-page"
description = "Hairline (4N Q36): the character editor's hair page with its Hairline row (by age: receding), {n} - {text}"
args = ["--route", "hills", "--bots", "0"]
riders = "{riders(n)}"
at = ["0.5=time pause", "0.5=time 2026-06-20 13:00", "2=character {character(body, age, skin, hair, colour)} --hairline by-age", {HAIR_PAGE}, "5.4=menu down", "5.8=menu down", "6.2=menu down"]
shot = 9
pick = false''')
