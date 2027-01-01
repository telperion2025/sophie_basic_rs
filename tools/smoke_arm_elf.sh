#!/usr/bin/env bash
# Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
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
30 PRINT CHR$(67)+"D"
40 PRINT ASC(CHR$(66))
50 PRINT ASC(LEFT$("HELLO",1))
60 PRINT ASC(RIGHT$("HELLO",1))
70 PRINT ASC(RIGHT$("HELLO",0))
80 END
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

cat > "$TMP/str.bas" <<'BAS'
10 X=-42
20 PRINT STR$(X)
30 PRINT STR$(X+1)
40 A$=STR$(X)
50 PRINT A$
60 IF STR$(X)="-42" THEN PRINT "MATCH"
70 IF STR$(X)=STR$(X) THEN PRINT "SAME"
80 END
BAS

cat > "$TMP/val.bas" <<'BAS'
10 PRINT VAL(" -42 ")
20 PRINT VAL("+123")
30 PRINT VAL("00042")
40 PRINT VAL("X")
50 PRINT VAL(STR$(99))
60 PRINT VAL("-")
70 END
BAS

cat > "$TMP/float.bas" <<'BAS'
10 X=1.5
20 PRINT X
30 PRINT X*2
40 PRINT X+0.25
50 PRINT 1/3
60 PRINT 22/7
70 PRINT PI
80 PRINT SQR(2)
90 PRINT INT(-1.5)
100 PRINT INT(-0.5)
110 PRINT -0.001
120 PRINT 1E20
130 PRINT 1E10
140 PRINT STR$(1.5)
150 PRINT VAL("2.5")+1
160 PRINT VAL("12abc")
170 X%=1.5
180 PRINT X%
190 IF 1.5>1 THEN PRINT "yes"
200 FOR I=0.5 TO 2
210 PRINT I
220 NEXT
230 DIM A(2)
240 A(0)=1.5
250 A(1)=2.5
260 PRINT A(0)+A(1)
270 PRINT FNf(1.5)
280 PROCp(1.5)
290 PRINT -2
300 PRINT SIN(1)
310 PRINT COS(1)
320 PRINT TAN(1)
330 PRINT ATN(1)
340 PRINT EXP(1)
350 PRINT LN(10)
360 PRINT LOG(100)
370 PRINT ASN(0.5)
380 PRINT ACS(0.5)
390 PRINT 2.5^2
392 PRINT 9^0.5
394 PRINT 2^-2
395 @%=&1020A
396 PRINT 1/3;PI
397 @%=&2020A
398 PRINT 1/3;PI
399 @%=&90A
400 DATA 1.5,-2.25,42,"3.5"
401 READ A,B,C%,D
402 PRINT A
403 PRINT B
404 PRINT C%
405 PRINT D
406 PRINT "ABCDEFG";TAB(3);"X"
407 PRINT "AB";TAB(5);"C"
408 PRINT TAB(0);"Z"
410 END
420 DEF FNf(X)
430 =X*2
440 ENDFUNCTION
450 DEF PROCp(X)
460 PRINT X*2
470 ENDPROC
BAS

cat > "$TMP/slices.bas" <<'BAS'
10 A$="HELLO WORLD"
20 PRINT LEFT$(A$,5)
30 PRINT RIGHT$(A$,5)
40 PRINT MID$(A$,7,3)
50 PRINT MID$(A$,7)
60 PRINT LEFT$(A$,99)
70 PRINT RIGHT$(A$,99)
80 PRINT LEFT$(A$,-1)
90 PRINT MID$(A$,99,3)
100 PRINT MID$(A$,7,0)
110 B$=MID$(A$,7,3)
120 PRINT B$
130 END
BAS

cat > "$TMP/concat.bas" <<'BAS'
10 A$="HELLO"
20 B$=" WORLD"
30 PRINT A$+B$
40 PRINT A$+" "+B$
50 PRINT LEFT$(A$+B$,5)
60 PRINT RIGHT$(A$+B$,5)
70 PRINT MID$(A$+B$,6,2)
80 PRINT LEN(A$+B$)
90 C$=A$+B$+"!"
100 PRINT C$
110 IF A$+B$="HELLO WORLD" THEN PRINT "MATCH"
130 END
BAS

cat > "$TMP/comma.bas" <<'BAS'
10 PRINT "A", "B", "C"
20 PRINT "HELLO", "X"
30 PRINT 1, 22, 333, 4
40 PRINT "ABCDEFGH", "X"
50 PRINT "ABCDEFG", "X"
60 PRINT "ABCDEFGHI", "X"
70 PRINT LEFT$("HELLO", 3), MID$("WORLD", 2, 3)
80 PRINT STR$(123), STR$(-45)
90 PRINT "A",
100 PRINT "B",
110 END
BAS

cat > "$TMP/sfn.bas" <<'BAS'
10 DEF FN GREET$(NAME$)
20 = "HELLO " + NAME$ + "!"
30 ENDPROC
40 X$=FN GREET$("WORLD")
50 PRINT X$
60 PRINT FN GREET$("SOPHIE")
70 IF FN GREET$("X")="HELLO X!" THEN PRINT "MATCH"
80 PRINT LEN(FN GREET$("AB"))
90 PRINT LEFT$(FN GREET$("ABC"),6)
100 DEF FNDOUBLE(X)=X*2
110 PRINT FNDOUBLE(21)
120 END
BAS

cat > "$TMP/instr.bas" <<'BAS'
10 A$="HELLO WORLD"
20 PRINT INSTR(A$,"WORLD")
30 PRINT INSTR(A$,"HELLO")
40 PRINT INSTR(A$,"L")
50 PRINT INSTR(A$,"L",4)
60 PRINT INSTR(A$,"L",5)
70 PRINT INSTR(A$,"X")
80 PRINT INSTR(A$,"")
90 PRINT INSTR("","X")
100 PRINT INSTR(A$,"WORLD",1)
110 PRINT INSTR(A$,"WORLD",7)
120 PRINT INSTR(A$,"WORLD",8)
130 PRINT INSTR(A$,"WORLD",0)
140 PRINT INSTR(A$,"WORLD",99)
150 PRINT INSTR(CHR$(65)+CHR$(66),"AB")
160 PRINT INSTR(LEFT$(A$,5)+RIGHT$(A$,5),"WORLD")
170 END
BAS

cat > "$TMP/stringrep.bas" <<'BAS'
10 PRINT STRING$(3, "A")
20 PRINT STRING$(4, 66)
30 PRINT STRING$(4, CHR$(67))
40 PRINT STRING$(5, LEFT$("HELLO",1))
50 PRINT STRING$(0, "X")
60 PRINT STRING$(-1, "X")
70 PRINT STRING$(1, "X")
80 A$=STRING$(4, "Z") + "!"
90 PRINT A$
100 PRINT LEN(STRING$(5, "Q"))
110 PRINT STRING$(3, STR$(65))
120 END
BAS

cat > "$TMP/strarray.bas" <<'BAS'
10 DIM A$(3)
20 A$(0)="ZERO"
30 A$(1)="HELLO"
40 A$(2)="WORLD"
50 A$(3)=A$(1)+" "+A$(2)
60 PRINT A$(0); A$(1); A$(2); A$(3)
70 DIM B$(1,1)
80 B$(0,0)="A"
90 B$(0,1)="B"
100 B$(1,0)="C"
110 B$(1,1)="D"
120 PRINT B$(0,0); B$(0,1); B$(1,0); B$(1,1)
130 B$(1,1)=B$(0,0)+B$(0,1)
140 PRINT B$(1,1)
150 END
BAS


# Writes $3 as $4 little-endian bytes at offset $2 of file $1.
patch_int() {
  local file="$1" off="$2" val="$3" n="$4" i byte hex=""
  for ((i = 0; i < n; i++)); do
    byte=$(( (val >> (8 * i)) & 255 ))
    hex="$hex$(printf '\\%03o' "$byte")"
  done
  printf "$hex" | dd of="$file" seek="$off" conv=notrunc bs=1 status=none
}

capture() {
  local qemu="$1" bin="$2"
  "$qemu" "$bin"
  printf '__SOPHIE_CAPTURE_END__'
}

run_one() {
  local arch="$1" flag="$2" qemu="$3"
  "$BIN" "$flag" "$TMP/hello.bas" "$TMP/hello.$arch"
  chmod +x "$TMP/hello.$arch"
  out="$(capture "$qemu" "$TMP/hello.$arch")"
  out="${out%__SOPHIE_CAPTURE_END__}"
  expected=$'HELLO\n        42\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL $arch"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/ret.bas" "$TMP/ret.$arch"
  chmod +x "$TMP/ret.$arch"
  out2="$(capture "$qemu" "$TMP/ret.$arch")"
  out2="${out2%__SOPHIE_CAPTURE_END__}"
  if [ "$out2" != $'        42\n' ]; then
    echo "FAIL $arch return-param"
    printf 'got: [%s]\n' "$out2"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/len.bas" "$TMP/len.$arch"
  chmod +x "$TMP/len.$arch"
  out3="$(capture "$qemu" "$TMP/len.$arch")"
  out3="${out3%__SOPHIE_CAPTURE_END__}"
  if [ "$out3" != $'         5\n' ]; then
    echo "FAIL $arch len"
    printf 'got: [%s]\n' "$out3"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/cmp.bas" "$TMP/cmp.$arch"
  chmod +x "$TMP/cmp.$arch"
  out4="$(capture "$qemu" "$TMP/cmp.$arch")"
  out4="${out4%__SOPHIE_CAPTURE_END__}"
  if [ "$out4" != $'OK\n' ]; then
    echo "FAIL $arch strcmp"
    printf 'got: [%s]\n' "$out4"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/chr.bas" "$TMP/chr.$arch"
  chmod +x "$TMP/chr.$arch"
  out5="$(capture "$qemu" "$TMP/chr.$arch")"
  out5="${out5%__SOPHIE_CAPTURE_END__}"
  if [ "$out5" != $'A\n        66\nCD\n        66\n        72\n        79\n         0\n' ]; then
    echo "FAIL $arch chr/asc"
    printf 'got: [%s]\n' "$out5"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/sproc.bas" "$TMP/sproc.$arch"
  chmod +x "$TMP/sproc.$arch"
  out6="$(capture "$qemu" "$TMP/sproc.$arch")"
  out6="${out6%__SOPHIE_CAPTURE_END__}"
  if [ "$out6" != $'HI\n' ]; then
    echo "FAIL $arch string-proc"
    printf 'got: [%s]\n' "$out6"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/sret.bas" "$TMP/sret.$arch"
  chmod +x "$TMP/sret.$arch"
  out7="$(capture "$qemu" "$TMP/sret.$arch")"
  out7="${out7%__SOPHIE_CAPTURE_END__}"
  if [ "$out7" != $'OK\n' ]; then
    echo "FAIL $arch string-return"
    printf 'got: [%s]\n' "$out7"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/str.bas" "$TMP/str.$arch"
  chmod +x "$TMP/str.$arch"
  out8="$(capture "$qemu" "$TMP/str.$arch")"
  out8="${out8%__SOPHIE_CAPTURE_END__}"
  if [ "$out8" != $'-42\n-41\n-42\nMATCH\nSAME\n' ]; then
    echo "FAIL $arch str$"
    printf 'got: [%s]\n' "$out8"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/val.bas" "$TMP/val.$arch"
  chmod +x "$TMP/val.$arch"
  out9="$(capture "$qemu" "$TMP/val.$arch")"
  out9="${out9%__SOPHIE_CAPTURE_END__}"
  if [ "$out9" != $'       -42\n       123\n        42\n         0\n        99\n         0\n' ]; then
    echo "FAIL $arch val"
    printf 'got: [%s]\n' "$out9"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/float.bas" "$TMP/float.$arch"
  chmod +x "$TMP/float.$arch"
  out9f="$(capture "$qemu" "$TMP/float.$arch")"
  out9f="${out9f%__SOPHIE_CAPTURE_END__}"
  if [ "$out9f" != $'       1.5\n         3\n      1.75\n0.333333333\n3.14285714\n3.14159265\n1.41421356\n        -2\n        -1\n    -0.001\n      1E20\n10000000000\n1.5\n       3.5\n         0\n         2\nyes\n       0.5\n       1.5\n         4\n         3\n         3\n        -2\n0.841470985\n0.540302306\n1.55740772\n0.785398163\n2.71828183\n2.30258509\n         2\n0.523598776\n1.04719755\n      6.25\n         3\n      0.25\n    3.3E-13.1E0\n      0.333.14\n       1.5\n     -2.25\n        42\n       3.5\nABCDEFG\n   X\nAB   C\nZ\n' ]; then
    echo "FAIL $arch float"
    printf 'got: [%s]\n' "$out9f"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/slices.bas" "$TMP/slices.$arch"
  chmod +x "$TMP/slices.$arch"
  out10="$(capture "$qemu" "$TMP/slices.$arch")"
  out10="${out10%__SOPHIE_CAPTURE_END__}"
  if [ "$out10" != $'HELLO\nWORLD\nWOR\nWORLD\nHELLO WORLD\nHELLO WORLD\n\n\n\nWOR\n' ]; then
    echo "FAIL $arch string-slices"
    printf 'got: [%s]\n' "$out10"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/concat.bas" "$TMP/concat.$arch"
  chmod +x "$TMP/concat.$arch"
  out11="$(capture "$qemu" "$TMP/concat.$arch")"
  out11="${out11%__SOPHIE_CAPTURE_END__}"
  if [ "$out11" != $'HELLO WORLD\nHELLO  WORLD\nHELLO\nWORLD\n W\n        11\nHELLO WORLD!\nMATCH\n' ]; then
    echo "FAIL $arch string-concat"
    printf 'got: [%s]\n' "$out11"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/comma.bas" "$TMP/comma.$arch"
  chmod +x "$TMP/comma.$arch"
  out12="$(capture "$qemu" "$TMP/comma.$arch")"
  out12="${out12%__SOPHIE_CAPTURE_END__}"
  if [ "$out12" != $'A       B       C\nHELLO   X\n         1      22      333     4\nABCDEFGH        X\nABCDEFG X\nABCDEFGHI       X\nHEL     ORL\n123     -45\nA       B       ' ]; then
    echo "FAIL $arch comma-print"
    printf 'got: [%s]\n' "$out12"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/sfn.bas" "$TMP/sfn.$arch"
  chmod +x "$TMP/sfn.$arch"
  out13="$(capture "$qemu" "$TMP/sfn.$arch")"
  out13="${out13%__SOPHIE_CAPTURE_END__}"
  if [ "$out13" != $'HELLO WORLD!\nHELLO SOPHIE!\nMATCH\n         9\nHELLO \n        42\n' ]; then
    echo "FAIL $arch string-fn-return"
    printf 'got: [%s]\n' "$out13"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/instr.bas" "$TMP/instr.$arch"
  chmod +x "$TMP/instr.$arch"
  out14="$(capture "$qemu" "$TMP/instr.$arch")"
  out14="${out14%__SOPHIE_CAPTURE_END__}"
  if [ "$out14" != $'         7\n         1\n         3\n         4\n        10\n         0\n         0\n         0\n         7\n         7\n         0\n         7\n         0\n         1\n         6\n' ]; then
    echo "FAIL $arch instr"
    printf 'got: [%s]\n' "$out14"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/stringrep.bas" "$TMP/stringrep.$arch"
  chmod +x "$TMP/stringrep.$arch"
  out15="$(capture "$qemu" "$TMP/stringrep.$arch")"
  out15="${out15%__SOPHIE_CAPTURE_END__}"
  if [ "$out15" != $'AAA\nBBBB\nCCCC\nHHHHH\n\n\nX\nZZZZ!\n         5\n666\n' ]; then
    echo "FAIL $arch string-repeat"
    printf 'got: [%s]\n' "$out15"
    exit 1
  fi
  "$BIN" "$flag" "$TMP/strarray.bas" "$TMP/strarray.$arch"
  chmod +x "$TMP/strarray.$arch"
  out16="$(capture "$qemu" "$TMP/strarray.$arch")"
  out16="${out16%__SOPHIE_CAPTURE_END__}"
  if [ "$out16" != $'ZEROHELLOWORLDHELLO WORLD\nABCD\nAB\n' ]; then
    echo "FAIL $arch string-arrays"
    printf 'got: [%s]\n' "$out16"
    exit 1
  fi
  if [ "$arch" = arm64 ]; then
    cat > "$TMP/nasm.bas" <<'BAS'
10 DIM code 64
20 ASM code
30 MOV X0,#42
40 RET
50 ENDASM
60 PRINT USR(code)
70 S%=P%
80 ASM
90 MOV X0,#9
100 RET
110 ENDASM
120 PRINT USR(S%)
130 END
BAS
  else
    cat > "$TMP/nasm.bas" <<'BAS'
10 DIM code 64
20 ASM code
30 MOV R0,#42
40 BX LR
50 ENDASM
60 PRINT USR(code)
70 S%=P%
80 ASM
90 MOV R0,#9
100 BX LR
110 ENDASM
120 PRINT USR(S%)
130 END
BAS
  fi
  "$BIN" "$flag" "$TMP/nasm.bas" "$TMP/nasm.$arch"
  chmod +x "$TMP/nasm.$arch"
  out17="$(capture "$qemu" "$TMP/nasm.$arch")"
  out17="${out17%__SOPHIE_CAPTURE_END__}"
  if [ "$out17" != $'        42\n         9\n' ]; then
    echo "FAIL $arch native-asm"
    printf 'got: [%s]\n' "$out17"
    exit 1
  fi
  cat > "$TMP/fileio.bas" <<'BAS'
10 F=OPENOUT("data.txt")
20 PRINT#F,"first,line"
30 PRINT#F,"second"
40 CLOSE#F
50 G=OPENIN("data.txt")
60 LINE INPUT#G,A$
70 LINE INPUT#G,B$
80 INPUT#G,C$
90 CLOSE#G
100 PRINT A$
110 PRINT B$
120 PRINT C$
130 END
BAS
  "$BIN" "$flag" "$TMP/fileio.bas" "$TMP/fileio.$arch"
  chmod +x "$TMP/fileio.$arch"
  out18="$(capture "$qemu" "$TMP/fileio.$arch")"
  out18="${out18%__SOPHIE_CAPTURE_END__}"
  if [ "$out18" != $'first,line\nsecond\n\n' ]; then
    echo "FAIL $arch fileio"
    printf 'got: [%s]\n' "$out18"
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

cat > "$TMP/bare.bas" <<'BAS'
10 X=0
20 FOR I=1 TO 3
30 X=X+I*10
40 NEXT
50 PRINT X
60 PRINT "HELLO"
70 A$="WORLD"
80 PRINT A$
90 PRINT LEN(A$)
100 PRINT STR$(42)
110 END
BAS

run_baremetal() {
  local arch="$1" flag="$2" qsys="$3" cpu="$4"
  if ! command -v "$qsys" >/dev/null 2>&1; then
    if [ "${REQUIRE_QEMU:-0}" = "1" ]; then
      echo "FAIL $arch baremetal: no $qsys" >&2
      exit 1
    fi
    echo "skip $arch baremetal: no $qsys"
    return 0
  fi
  "$BIN" "$flag" "$TMP/bare.bas" "$TMP/bare.$arch"
  # Semihosting exit codes differ by target (0 on AArch64 SYS_EXIT_EXTENDED,
  # 1 on ARM32 SYS_EXIT in QEMU 8.2); the UART output is the check.
  out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/bare.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  out="${out%__SOPHIE_CAPTURE_END__}"
  expected=$'        60\nHELLO\nWORLD\n         5\n42\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL $arch baremetal"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  cat > "$TMP/barein.bas" <<'BAS'
10 INPUT A
20 INPUT B$
30 INPUT C,D$
40 PRINT "[";A;",";B$;",";C;",";D$;"]"
50 END
BAS
  printf '7\nhello\n-12\nworld\n' > "$TMP/bstdin.txt"
  "$BIN" "$flag" "$TMP/barein.bas" "$TMP/barein.$arch"
  out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/barein.$arch" -display none -serial stdio -monitor none -semihosting < "$TMP/bstdin.txt" 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  out="${out%__SOPHIE_CAPTURE_END__}"
  expected=$'[7,hello,-12,world]\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL $arch baremetal-input"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  cat > "$TMP/arena.bas" <<'BAS'
10 A$="HELLO"
20 PRINT A$+"!"
30 PRINT STRING$(3,"X")
40 PRINT LEFT$(A$+"?",2)
50 B$=A$+" WORLD"
60 PRINT B$
70 PRINT MID$(B$,7,3)
80 C$=STRING$(4,"Z")+"!"
90 PRINT C$
100 FOR I=1 TO 3
110 PRINT A$+A$
120 NEXT
130 END
BAS
  "$BIN" "$flag" "$TMP/arena.bas" "$TMP/arena.$arch"
  out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/arena.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  out="${out%__SOPHIE_CAPTURE_END__}"
  expected=$'HELLO!\nXXX\nHE\nHELLO WORLD\nWOR\nZZZZ!\nHELLOHELLO\nHELLOHELLO\nHELLOHELLO\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL $arch baremetal-arena"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  # CALL/USR against a stub appended just past the emitted code:
  # compile to a fixpoint so the literal address == 0x40000000 +
  # aligned ELF size, append `mov r0/x0, #42; ret/bx lr`, grow PT_LOAD.
  local stub_hex addr=0 size newaddr newsize pad usr_out
  if [ "$arch" = arm64 ]; then
    stub_hex='\x40\x05\x80\xd2\xc0\x03\x5f\xd6'
  else
    stub_hex='\x2a\x00\xa0\xe3\x1e\xff\x2f\xe1'
  fi
  for _try in 1 2 3 4; do
    cat > "$TMP/usr.bas" <<BAS
10 PRINT USR($addr)
20 CALL $addr
30 PRINT 7
40 END
BAS
    "$BIN" "$flag" "$TMP/usr.bas" "$TMP/usr.$arch"
    size=$(wc -c < "$TMP/usr.$arch")
    newaddr=$((0x40000000 + ((size + 15) & ~15)))
    if [ "$newaddr" = "$addr" ]; then
      break
    fi
    addr=$newaddr
  done
  pad=$((addr - 0x40000000 - size))
  while [ "$pad" -gt 0 ]; do
    printf '\x00' >> "$TMP/usr.$arch"
    pad=$((pad - 1))
  done
  printf "$stub_hex" >> "$TMP/usr.$arch"
  newsize=$((addr - 0x40000000 + 8))
  if [ "$arch" = arm64 ]; then
    patch_int "$TMP/usr.$arch" 96 "$newsize" 8
    patch_int "$TMP/usr.$arch" 104 "$newsize" 8
  else
    patch_int "$TMP/usr.$arch" 68 "$newsize" 4
    patch_int "$TMP/usr.$arch" 72 "$newsize" 4
  fi
  chmod +x "$TMP/usr.$arch"
  usr_out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/usr.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  usr_out="${usr_out%__SOPHIE_CAPTURE_END__}"
  if [ "$usr_out" != $'        42\n         7\n' ]; then
    echo "FAIL $arch baremetal-usr/call"
    printf 'expected: [42\n7\n]\n'
    printf 'got: [%s]\n' "$usr_out"
    exit 1
  fi
  # Native ASM placement: explicit DIM address and the P% cave.
  if [ "$arch" = arm64 ]; then
    cat > "$TMP/nasm.bas" <<'BAS'
10 DIM code 64
20 ASM code
30 MOV X0,#42
40 RET
50 ENDASM
60 PRINT USR(code)
70 CALL code
80 PRINT 7
90 S%=P%
100 ASM
110 MOV X0,#9
120 RET
130 ENDASM
140 PRINT USR(S%)
150 END
BAS
  else
    cat > "$TMP/nasm.bas" <<'BAS'
10 DIM code 64
20 ASM code
30 MOV R0,#42
40 BX LR
50 ENDASM
60 PRINT USR(code)
70 CALL code
80 PRINT 7
90 S%=P%
100 ASM
110 MOV R0,#9
120 BX LR
130 ENDASM
140 PRINT USR(S%)
150 END
BAS
  fi
  "$BIN" "$flag" "$TMP/nasm.bas" "$TMP/nasm.$arch"
  asm_out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/nasm.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  asm_out="${asm_out%__SOPHIE_CAPTURE_END__}"
  if [ "$asm_out" != $'        42\n         7\n         9\n' ]; then
    echo "FAIL $arch baremetal-native-asm"
    printf 'expected: [42\n7\n9\n]\n'
    printf 'got: [%s]\n' "$asm_out"
    exit 1
  fi
  # ON GOTO/GOSUB dispatch, ELSE IF chains, LINE INPUT (console).
  cat > "$TMP/on.bas" <<'BAS'
10 X=2
20 ON X GOTO 100,200
30 PRINT "bad"
40 END
100 PRINT "one"
110 END
200 PRINT "two"
210 END
BAS
  "$BIN" "$flag" "$TMP/on.bas" "$TMP/on.$arch"
  on_out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/on.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  on_out="${on_out%__SOPHIE_CAPTURE_END__}"
  if [ "$on_out" != $'two\n' ]; then
    echo "FAIL $arch baremetal-on-goto"
    printf 'got: [%s]\n' "$on_out"
    exit 1
  fi
  cat > "$TMP/ongosub.bas" <<'BAS'
10 X=1
20 ON X GOSUB 100,200
30 PRINT "done"
40 END
100 PRINT "one"
110 RETURN
200 PRINT "two"
210 RETURN
BAS
  "$BIN" "$flag" "$TMP/ongosub.bas" "$TMP/ongosub.$arch"
  on_out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/ongosub.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  on_out="${on_out%__SOPHIE_CAPTURE_END__}"
  if [ "$on_out" != $'one\ndone\n' ]; then
    echo "FAIL $arch baremetal-on-gosub"
    printf 'got: [%s]\n' "$on_out"
    exit 1
  fi
  cat > "$TMP/elseif.bas" <<'BAS'
10 FOR X=1 TO 3
20 IF X=1 THEN
30 PRINT "one"
40 ELSE IF X=2 THEN
50 PRINT "two"
60 ELSE
70 PRINT "other"
80 ENDIF
90 NEXT
100 PRINT "done"
110 END
BAS
  "$BIN" "$flag" "$TMP/elseif.bas" "$TMP/elseif.$arch"
  on_out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/elseif.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  on_out="${on_out%__SOPHIE_CAPTURE_END__}"
  if [ "$on_out" != $'one\ntwo\nother\ndone\n' ]; then
    echo "FAIL $arch baremetal-else-if"
    printf 'got: [%s]\n' "$on_out"
    exit 1
  fi
  cat > "$TMP/linein.bas" <<'BAS'
10 LINE INPUT A$
20 PRINT A$
30 END
BAS
  printf 'hello, world\n' > "$TMP/linein.txt"
  "$BIN" "$flag" "$TMP/linein.bas" "$TMP/linein.$arch"
  on_out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/linein.$arch" -display none -serial stdio -monitor none -semihosting < "$TMP/linein.txt" 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  on_out="${on_out%__SOPHIE_CAPTURE_END__}"
  if [ "$on_out" != $'hello, world\n' ]; then
    echo "FAIL $arch baremetal-line-input"
    printf 'got: [%s]\n' "$on_out"
    exit 1
  fi
  # Float arithmetic/formatting, float FOR/arrays/FN/PROC params.
  "$BIN" "$flag" "$TMP/float.bas" "$TMP/floatbare.$arch"
  on_out="$(timeout 6s "$qsys" -M virt -cpu "$cpu" -kernel "$TMP/floatbare.$arch" -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  on_out="${on_out%__SOPHIE_CAPTURE_END__}"
  if [ "$on_out" != $'       1.5\n         3\n      1.75\n0.333333333\n3.14285714\n3.14159265\n1.41421356\n        -2\n        -1\n    -0.001\n      1E20\n10000000000\n1.5\n       3.5\n         0\n         2\nyes\n       0.5\n       1.5\n         4\n         3\n         3\n        -2\n0.841470985\n0.540302306\n1.55740772\n0.785398163\n2.71828183\n2.30258509\n         2\n0.523598776\n1.04719755\n      6.25\n         3\n      0.25\n    3.3E-13.1E0\n      0.333.14\n       1.5\n     -2.25\n        42\n       3.5\nABCDEFG\n   X\nAB   C\nZ\n' ]; then
    echo "FAIL $arch baremetal-float"
    printf 'got: [%s]\n' "$on_out"
    exit 1
  fi
  echo "ok $arch baremetal"
}

run_baremetal_rust() {
  if ! command -v qemu-system-aarch64 >/dev/null 2>&1; then
    if [ "${REQUIRE_QEMU:-0}" = "1" ]; then
      echo "FAIL arm64 baremetal-rust: no qemu-system-aarch64" >&2
      exit 1
    fi
    echo "skip arm64 baremetal-rust: no qemu-system-aarch64"
    return 0
  fi
  if ! command -v rustup >/dev/null 2>&1; then
    echo "skip arm64 baremetal-rust: no rustup"
    return 0
  fi
  rustup target add aarch64-unknown-none >/dev/null 2>&1 || true
  RUSTFLAGS="-C link-arg=-Texamples/baremetal-aarch64.ld" \
    cargo build --quiet --example baremetal --no-default-features --target aarch64-unknown-none
  out="$(timeout 6s qemu-system-aarch64 -M virt -cpu cortex-a57 -kernel target/aarch64-unknown-none/debug/examples/baremetal -display none -serial stdio -monitor none -semihosting 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  out="${out%__SOPHIE_CAPTURE_END__}"
  expected=$'?         42\nOK\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL arm64 baremetal-rust"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  echo "ok arm64 baremetal-rust"
}

run_framebuffer_rust() {
  if ! command -v qemu-system-aarch64 >/dev/null 2>&1; then
    if [ "${REQUIRE_QEMU:-0}" = "1" ]; then
      echo "FAIL arm64 framebuffer-rust: no qemu-system-aarch64" >&2
      exit 1
    fi
    echo "skip arm64 framebuffer-rust: no qemu-system-aarch64"
    return 0
  fi
  if ! command -v rustup >/dev/null 2>&1; then
    echo "skip arm64 framebuffer-rust: no rustup"
    return 0
  fi
  rustup target add aarch64-unknown-none >/dev/null 2>&1 || true
  RUSTFLAGS="-C link-arg=-Texamples/baremetal-aarch64.ld" \
    cargo build --quiet --example framebuffer --no-default-features --target aarch64-unknown-none
  out="$(printf '21\n' | timeout 6s qemu-system-aarch64 -M virt -cpu cortex-a57 -device virtio-gpu-device -kernel target/aarch64-unknown-none/debug/examples/framebuffer -display none -serial stdio -monitor none 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  out="${out%__SOPHIE_CAPTURE_END__}"
  expected=$'FB-OK\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL arm64 framebuffer-rust"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  echo "ok arm64 framebuffer-rust"
}

run_baremetal_thumb() {
  if ! command -v qemu-system-arm >/dev/null 2>&1; then
    if [ "${REQUIRE_QEMU:-0}" = "1" ]; then
      echo "FAIL thumb baremetal-rust: no qemu-system-arm" >&2
      exit 1
    fi
    echo "skip thumb baremetal-rust: no qemu-system-arm"
    return 0
  fi
  if ! command -v rustup >/dev/null 2>&1; then
    echo "skip thumb baremetal-rust: no rustup"
    return 0
  fi
  rustup target add thumbv7em-none-eabi >/dev/null 2>&1 || true
  RUSTFLAGS="-C link-arg=-Texamples/baremetal-thumb.ld" \
    cargo build --quiet --example baremetal --no-default-features --target thumbv7em-none-eabi
  out="$(timeout 6s qemu-system-arm -M mps2-an385 -kernel target/thumbv7em-none-eabi/debug/examples/baremetal -display none -serial stdio -monitor none -semihosting < /dev/null 2>/dev/null || true; printf '__SOPHIE_CAPTURE_END__')"
  out="${out%__SOPHIE_CAPTURE_END__}"
  expected=$'?         42\nOK\n'
  if [ "$out" != "$expected" ]; then
    echo "FAIL thumb baremetal-rust"
    printf 'expected: [%s]\n' "$expected"
    printf 'got: [%s]\n' "$out"
    exit 1
  fi
  echo "ok thumb baremetal-rust"
}

try arm64 --elf-arm64 qemu-aarch64-static qemu-aarch64
try arm32 --elf-arm32 qemu-arm-static qemu-arm
run_baremetal arm64 --elf-arm64-bare qemu-system-aarch64 cortex-a57
run_baremetal arm32 --elf-arm32-bare qemu-system-arm cortex-a15
run_baremetal_rust
run_baremetal_thumb
run_framebuffer_rust
