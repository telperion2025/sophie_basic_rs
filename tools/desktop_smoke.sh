#!/usr/bin/env bash
# Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
# Smoke-test a built `sophie` binary on a desktop OS (Linux, macOS,
# Windows under Git Bash). Used by CI and by the release workflow on the
# exact binary that gets packaged.
#
#   tools/desktop_smoke.sh path/to/sophie[.exe]
set -euo pipefail

bin="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

check() { # name expected actual
  # Normalise CRLF (Windows console output) before comparing.
  local got
  got="$(printf '%s' "$3" | tr -d '\r')"
  if [ "$got" == "$2" ]; then
    echo "ok   $1"
  else
    echo "FAIL $1"
    echo "  expected: $(printf '%s' "$2" | tr '\n' '|')"
    echo "  actual:   $(printf '%s' "$got" | tr '\n' '|')"
    fail=1
  fi
}

# Built-in self-test.
"$bin" --test >/dev/null

# Run a program from a file.
check "run example" \
  "$(printf 'SOPHIE BASIC 1\nSOPHIE BASIC 2\nSOPHIE BASIC 3\nRust core OK')" \
  "$("$bin" "$root/examples/hello.bas" </dev/null)"

# Program saved with Windows (CRLF) line endings.
printf '10 FOR I=1 TO 2:PRINT "L";I:NEXT\r\n20 PRINT FNd(3)\r\n30 END\r\n40 DEF FNd(N)=N*2\r\n' >"$work/crlf.bas"
check "CRLF program" "$(printf 'L1\nL2\n         6')" "$("$bin" "$work/crlf.bas" </dev/null)"

# INPUT from a pipe, including a CRLF line.
printf '10 INPUT A$\n20 INPUT N\n30 PRINT A$;N*2\n' >"$work/input.bas"
check "piped INPUT" "? ? bob42" "$(printf 'bob\r\n21\n' | "$bin" "$work/input.bas")"

# File channels, relative to the working directory.
printf '10 F=OPENOUT("data.txt"):PRINT#F,"alpha,";7:CLOSE#F\n20 G=OPENIN("data.txt"):INPUT#G,A$,N:CLOSE#G\n30 PRINT A$;N\n' >"$work/files.bas"
check "file I/O" "alpha7" "$(cd "$work" && "$bin" files.bas </dev/null)"

# Library loading with USE, from the examples folder.
check "USE library" "HELLO USE" "$(cd "$root/examples" && "$bin" use.bas </dev/null)"

# Interactive prompt: enter, list, run and quit.
repl="$(printf '10 PRINT 6*7\nLIST\nRUN\nQUIT\n' | "$bin" 2>&1 | tr -d '\r')"
case "$repl" in
  *"10 PRINT 6*7"*"42"*) echo "ok   interactive prompt" ;;
  *) echo "FAIL interactive prompt"; printf '%s\n' "$repl" | sed 's/^/  /'; fail=1 ;;
esac

# The screen renderer: run a graphics program headlessly and check the
# PNG it saves (signature, then 640x512 in the IHDR chunk).
printf '10 MODE 1:GCOL 0,2:CIRCLE 160,128,50:FILL 160,128\n20 COLOUR 1:PRINT "graphics"\n' >"$work/gfx.bas"
"$bin" --screenshot "$work/gfx.png" "$work/gfx.bas" </dev/null
header="$(od -An -tx1 -N24 "$work/gfx.png" | tr -d ' \n')"
check "screenshot PNG" "89504e470d0a1a0a0000000d494844520000028000000200" "$header"

exit "$fail"
