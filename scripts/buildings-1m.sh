#!/bin/bash
# The 1 m rule's measurement (spec 4.8.13): unit tests, then the report per
# world (data/buildings-1m/NAME.txt, sketches in sketch-NAME/).
#   scripts/remote.sh marge run 'bash scripts/buildings-1m.sh'
cargo test -p ocw-worldgen buildings_on_roads 2>&1 | grep -E "^test |test result|error|panicked" | tail -40
ONLY="${ONLY:-}" bash scripts/buildings-on-roads.sh 2>&1 | grep -E "^===|THE 1 m|sketch" 
