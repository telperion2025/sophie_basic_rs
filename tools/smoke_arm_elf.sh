#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/target/debug/sophie"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cd "$ROOT"
cargo build --quiet

cat > "$TMP/hello.bas" <<'BAS'
10 PRINT "HELLO"
20 PRINT 42
30 END
BAS

run_one() {
  local arch="$1" flag="$2" qemu="$3"
  "$BIN" "$flag" "$TMP/hello.bas" "$TMP/hello.$arch"
  chmod +x "$TMP/hello.$arch"
  out="$("$qemu" "$TMP/hello.$arch")"
  expected=$'HELLO\n42\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL $arch"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  echo "ok $arch"
}

try() {
  local arch="$1" flag="$2"
  shift 2
  for q in "$@"; do
    if command -v "$q" >/dev/null 2>&1; then
      run_one "$arch" "$flag" "$q"
      return 0
    fi
  done
  if [ "${REQUIRE_QEMU:-0}" = "1" ]; then
    echo "FAIL $arch: no qemu found" >&2
    exit 1
  fi
  echo "skip $arch: no qemu found"
  return 0
}

try arm64 --elf-arm64 qemu-aarch64-static qemu-aarch64
try arm32 --elf-arm32 qemu-arm-static qemu-arm
