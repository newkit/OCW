#!/usr/bin/env bash
# Find the C/C++ compiler pair for the voice build (LiveKit's bindings: clang >= 21;
# spec 7 / 11.2). Prints "CC=<clang> CXX=<clang++>" (use it as `env $(scripts/find-clang.sh) cargo …`)
# or fails (exit 1) with a message saying what to install. Accepted: clang++-NN (NN >= 21),
# or plain clang++ whose major version is >= 21; on macOS Apple clang. The compiler must
# also compile `#include <algorithm>` (a broken Command Line Tools install does not).
# Usage: find-clang.sh [-q]   (-q: no message, only the exit status)
quiet=0; [ "${1:-}" = "-q" ] && quiet=1
MIN=21
fail() { [ "$quiet" = 1 ] || echo "voice: $1" >&2; exit 1; }

works() { # $1 = clang++ : does it compile the standard library headers?
    echo '#include <algorithm>' | "$1" -x c++ -fsyntax-only - >/dev/null 2>&1
}
major() { # $1 = clang++ : its major version
    "$1" --version 2>/dev/null | sed -n 's/.*clang version \([0-9][0-9]*\)\..*/\1/p' | head -n 1
}

os=$(uname -s)
tried=""; broken=""
if [ "$os" = Darwin ]; then
    cxx=$(command -v clang++) || fail "no clang++ (install the Command Line Tools: xcode-select --install)"
    works "$cxx" || fail "clang++ cannot compile '#include <algorithm>' (broken Command Line Tools): sudo rm -rf /Library/Developer/CommandLineTools; xcode-select --install"
    echo "CC=$(command -v clang || echo clang) CXX=$cxx"; exit 0
fi

# candidates: clang++-NN for NN >= MIN found on PATH (highest first), then plain clang++
cands=""
IFS=: read -ra dirs <<< "$PATH"
for d in "${dirs[@]}"; do
    for f in "$d"/clang++-[0-9]*; do
        [ -x "$f" ] || continue
        n=${f##*clang++-}
        case "$n" in ''|*[!0-9]*) continue;; esac
        [ "$n" -ge "$MIN" ] && cands="$cands $n"
    done
done
cands=$(printf '%s\n' $cands | sort -rnu)
for n in $cands; do
    cxx=$(command -v "clang++-$n"); tried="$tried clang++-$n"
    if works "$cxx"; then
        cc=$(command -v "clang-$n" || command -v clang || true)
        [ -n "$cc" ] || { broken="$broken clang++-$n (no matching clang-$n)"; continue; }
        echo "CC=$cc CXX=$cxx"; exit 0
    fi
    broken="$broken clang++-$n"
done
if cxx=$(command -v clang++); then
    v=$(major "$cxx")
    if [ -n "$v" ] && [ "$v" -ge "$MIN" ]; then
        if works "$cxx"; then
            echo "CC=$(command -v clang || echo clang) CXX=$cxx"; exit 0
        fi
        broken="$broken clang++ $v"
    else
        tried="$tried clang++(${v:-unknown version})"
    fi
fi
[ -z "$broken" ] || fail "$broken found but cannot compile '#include <algorithm>' (broken toolchain: missing libstdc++ headers or a broken install)"
fail "needs clang >= $MIN (found:${tried:- none}); on Fedora: sudo dnf install clang clang-devel lld; on Debian / Ubuntu: make deps-llvm-debian; on Windows: winget install --id LLVM.LLVM -e (and set LIBCLANG_PATH)"
