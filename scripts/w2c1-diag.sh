set -e
cargo build -q --release -p world-builder 2>&1 | grep -E "^error" -A9 | head -40
WB=target/release/world-builder
mkdir -p data/w2c1-diag
A=~/src/OCW-worktree-agent-a3e45944b5df5baf9/data/w2b-test/ad-after.ocwpkg
L=${OCW_W2C_LI:-~/src/OCW-worktree-agent-a3e45944b5df5baf9/data/w2b-test/liechtenstein-solve.ocwpkg}
B=${OCW_W2C_BF:-~/src/OCW/data/w2b-b-test/bf-north-buehl-solve.ocwpkg}
for x in ${W:-li:$L bf:$B ad:$A}; do n=${x%%:*}; p=${x#*:}; echo "== $n"; $WB road-rules --world $p --csv data/w2c1-diag/$n.csv --top 0 | sed -n 2,4p
grep -E "mouth_step|end_step" data/w2c1-diag/$n.csv | sed 's/.*; end: //; s/, [0-9.]* m from.*//; s/grade -\?[0-9]* %//; s/arm patch slope.*/arm/; s/([0-9] roads)//' | sort | uniq -c | sort -rn | head -${TOP:-8}; done
