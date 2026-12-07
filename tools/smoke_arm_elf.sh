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

cat > "$TMP/ret.bas" <<'BAS'
10 DEF PROC ADD1(RETURN X)
20 X=X+1
30 ENDPROC
40 A=41
50 PROC ADD1(RETURN A)
60 PRINT A
70 END
BAS

cat > "$TMP/len.bas" <<'BAS'
10 A$="HELLO"
20 PRINT LEN(A$)
30 END
BAS

cat > "$TMP/cmp.bas" <<'BAS'
10 A$="YES"
20 IF A$="YES" THEN PRINT "OK"
30 END
BAS

cat > "$TMP/chr.bas" <<'BAS'
10 PRINT CHR$(65)
20 PRINT ASC("B")
30 END
BAS

cat > "$TMP/sproc.bas" <<'BAS'
10 DEF PROC P(S$)
20 PRINT S$
30 ENDPROC
40 PROC P("HI")
50 END
BAS

cat > "$TMP/sret.bas" <<'BAS'
10 DEF PROC SET(RETURN S$)
20 S$="OK"
30 ENDPROC
40 A$=""
50 PROC SET(RETURN A$)
60 PRINT A$
70 END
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
  "$BIN" "$flag" "$TMP/ret.bas" "$TMP/ret.$arch"
  chmod +x "$TMP/ret.$arch"
  out2="$("$qemu" "$TMP/ret.$arch")"
  if [ "$out2" != $'42\n' ]; then
    echo "FAIL $arch return-param"
    printf 'got: [%s]\n' "$out2"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/len.bas" "$TMP/len.$arch"
  chmod +x "$TMP/len.$arch"
  out3="$("$qemu" "$TMP/len.$arch")"
  if [ "$out3" != $'5\n' ]; then
    echo "FAIL $arch len"
    printf 'got: [%s]\n' "$out3"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/cmp.bas" "$TMP/cmp.$arch"
  chmod +x "$TMP/cmp.$arch"
  out4="$("$qemu" "$TMP/cmp.$arch")"
  if [ "$out4" != $'OK\n' ]; then
    echo "FAIL $arch strcmp"
    printf 'got: [%s]\n' "$out4"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/chr.bas" "$TMP/chr.$arch"
  chmod +x "$TMP/chr.$arch"
  out5="$("$qemu" "$TMP/chr.$arch")"
  if [ "$out5" != $'A\n66\n' ]; then
    echo "FAIL $arch chr/asc"
    printf 'got: [%s]\n' "$out5"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/sproc.bas" "$TMP/sproc.$arch"
  chmod +x "$TMP/sproc.$arch"
  out6="$("$qemu" "$TMP/sproc.$arch")"
  if [ "$out6" != $'HI\n' ]; then
    echo "FAIL $arch string-proc"
    printf 'got: [%s]\n' "$out6"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/sret.bas" "$TMP/sret.$arch"
  chmod +x "$TMP/sret.$arch"
  out7="$("$qemu" "$TMP/sret.$arch")"
  if [ "$out7" != $'OK\n' ]; then
    echo "FAIL $arch string-return"
    printf 'got: [%s]\n' "$out7"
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
