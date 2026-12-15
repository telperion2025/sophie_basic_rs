# SOPHIE BASIC Rust

SOPHIE BASIC is a BBC BASIC–style language. This is its Rust implementation:
a desktop interpreter for **Linux, macOS and Windows** with a BBC Micro–style
graphics window, a `no_std` core that runs on bare metal, and a native ARM
compiler. The Python SOPHIE BASIC repository is the reference implementation
and conformance target.

## Status

The hosted interpreter matches the Python reference:

- **All 99 Python golden programs** pass (`tests/golden_py`, every category,
  OOP, events and graphics included).
- **All 170 complete programs in the Python manuals** run without error
  (`tools/check_manual_examples.py`).
- **Six review packs** (68 programs of BBC BASIC edge cases: inline `IF`
  blocks, `ELSE` rules, `DEF` lines, `ON ERROR`, `CHAIN`, …) pass in CI.
- CI runs on Linux, macOS and Windows; bare-metal images run under QEMU
  (AArch64 and Cortex-M) on every push.

What is not finished is listed under [Known gaps](#known-gaps).

## Install

Ready-built versions for **Linux** (x86_64 and arm64), **macOS** (Apple
Silicon and Intel) and **Windows** (x86_64) are on the
[Releases](https://github.com/telperion2025/sophie_basic_rs/releases) page.
On a Mac, open the `.dmg` and drag **SOPHIE BASIC** to Applications: it is
an ordinary app. Elsewhere, unpack the archive for your system and run
`sophie` (`sophie.exe` on Windows) from a terminal. [docs/PLATFORMS.md](docs/PLATFORMS.md) has notes
for each system, building from source, making a release, and the plan for
BSD.

To build it yourself, install Rust from <https://rustup.rs> and run
`cargo build --release`.

## Using SOPHIE

```sh
sophie                       # the prompt, in the SOPHIE window
sophie examples/graphics.bas # run a program, then the prompt
sophie --terminal prog.bas   # stay in the terminal
printf '42\n' | sophie examples/input.bas   # piped input: terminal, line by line
sophie --screenshot out.png examples/graphics.bas   # no window; save the screen
sophie --help
```

Started from a terminal on a computer with a display, `sophie` opens its own
window and the whole session happens there, as on a BBC Micro: the prompt,
program text, `INPUT` and graphics share one screen. Escape stops a running
program. With piped input or output, or no display, everything stays in the
terminal, so scripts get plain text. Details:
[docs/PLATFORMS.md](docs/PLATFORMS.md#the-sophie-window).

The prompt has the usual commands: `RUN`, `LIST`, `NEW`, `OLD`, `LOAD`,
`SAVE`, `APPEND`, `CHAIN`, `DELETE`, `RENUMBER`, `AUTO`, `EDIT`, `TRACE`,
`STEP`, `BREAK`, `LVAR`, `KEY`, `QUIT`, and star commands (`*CAT`,
`*CHDIR`, `*EXEC`, `*HELP`, …).

```basic
10 MODE 1
20 FOR R=10 TO 120 STEP 10
30   GCOL 0,R DIV 10 MOD 4
40   CIRCLE 160,128,R
50 NEXT
60 PRINT TAB(12,1);"SOPHIE BASIC"
```

## The language

- **Core:** numbered and unnumbered lines, `:` separators, numeric, string
  and `%` integer variables, 1-D/2-D arrays, `+ - * / ^ MOD DIV`, BBC
  `AND`/`OR`/`NOT` with `-1`/`0`, `PRINT` with `;` `,` `TAB` `SPC` and `@%`,
  `INPUT`, `LINE INPUT`, `DATA`/`READ`/`RESTORE`, `SWAP`, `EVAL`.
- **Control flow:** single-line and block `IF`, `CASE … OF`,
  `FOR`/`WHILE`/`REPEAT` with `EXIT`, `GOTO`, `GOSUB`, `ON … GOTO`,
  `END`, `STOP`, `CHAIN`. Loops opened inside one-line `IF`s, and `GOTO` out of
  loops, follow BBC BASIC's rules.
- **Procedures and functions:** `DEF PROC`/`DEF FN` (one-line or multi-line,
  statements allowed on the `DEF` line), `LOCAL`, `PRIVATE`, `RETURN`
  output parameters, recursion.
- **Errors:** `ON ERROR` (global and `LOCAL`), `ON ERROR OFF`, `ERROR`,
  `ERR`, `ERL`, `REPORT$`, `RESTORE ERROR`.
- **Files:** `OPENIN`/`OPENOUT`/`OPENUP`, `PRINT#`, `INPUT#`, `BGET#`,
  `BPUT#`, `PTR#`, `EOF#`, `EXT#`, `CLOSE#`.
- **Objects and events:** `CLASS` with `PUBLIC`/`PRIVATE` members,
  `FUNCTION`/`SUB`, `PROPERTY`, `INHERITS`, `SUPER`, `NEW`, `WITH`; event
  handlers and `WAIT`.
- **Graphics and screen:** `MODE` 0–29 (2 to 16 million colours), `GCOL`,
  `MOVE`, `DRAW`, `PLOT` (styles, triangles), `LINE`, `CIRCLE`, `ELLIPSE`,
  `RECTANGLE`, `FILL`, `ORIGIN`, `POINT`, `CLG`, `CLS`, `COLOUR`, `VDU`,
  `POS`, `VPOS`, `WIDTH`, `FRAMEBEGIN`/`FRAMEEND`; keyboard (`GET`, `INKEY`)
  and mouse (`MOUSE`, `MOUSEX`, `MOUSEY`, `BUTTON`).
- **Libraries:** `LIBRARY "file"` and `USE "file" AS name` with
  `name.PROC(...)`; the pure-BASIC `sophiemaths` and `sophiedata` libraries
  are in `lib/`.
- **Machine level:** an inline assembler (`ASM`) and `CPU` emulation for
  6502, Z80, 8086 and classic ARM subsets; `?`, `!` and `$` memory
  indirection; `CALL`/`USR`.
- **Hardware:** `HWOPEN`/`HW`/`HWCLOSE`, with `fake` and FT232H back ends.

### Choices where SOPHIE differs or had to decide

- **Colours are the BBC Micro's** in modes of 16 colours or fewer (0 black,
  1 red, 2 green, 3 yellow, 4 blue, 5 magenta, 6 cyan, 7 white; 8–15, which
  flash on a BBC Micro, show steadily in their first colour), with the BBC's
  default palettes; `VDU 19,l,p` and `VDU 19,l,16,r,g,b` change them. Wider
  modes use 3-3-2, 5-6-5 and 8-8-8 RGB, as in the Python reference.
- **`ORIGIN` adds to coordinates**, as the user manual's examples and the
  BBC Micro do, and `POINT` uses the same shifted coordinates.
- **`CHAIN`** keeps the resident integers `A%`–`Z%`, as on the BBC Micro;
  `RUN` clears every variable, as in the Python reference.
- **Recursion** is limited to 10,000 nested calls in the desktop builds
  (512 in the library default, for small stacks); beyond that a program gets
  the catchable `No room` error.
- `SOUND`, `ENVELOPE` and `VOICE` are accepted but silent, and `TINT` is
  recorded only, both as in the Python reference.

## Known gaps

- **No sound.**
- **Raspberry Pi bare-metal boot is not done yet:** the bare-metal images
  target QEMU's `virt` and `mps2` boards. Booting a Raspberry Pi 3A+ straight
  to a BASIC prompt is planned in issue #6. On Raspberry Pi OS (64-bit), the
  desktop `linux-arm64` build works, window included.
- **The native ARM compiler covers a subset** of the language (see below):
  for example, `ON ERROR LOCAL` handlers are treated as global, and string
  support is partial.
- **`USE` libraries share the caller's global variables** (procedures and
  functions are namespaced; globals are not isolated).
- **Hardware back ends:** only `fake` and FT232H; the Python version's
  Pico/STM32/micro:bit/BLE bridges are not ported.
- **CPU emulation** covers 6502, Z80, 8086 and classic ARM subsets only.
- The macOS and Windows binaries are not code-signed yet, so both systems
  warn on first run ([how to get past it](docs/PLATFORMS.md#installing)).

## Native ARM compiler

`sophie --elf-arm64 prog.bas out` (or `--elf-arm32`, and `-bare` variants for
QEMU `virt`) compiles a program to genuine ARM/AArch64 machine code rather
than emulating a CPU. It covers numeric expressions and the maths functions
(trigonometry, `EXP`, `LN`, `^`), `PRINT` with `@%` formats and `TAB`,
`INPUT`, `DATA`/`READ`, `IF`/`CASE`/loops with `EXIT`, `GOTO`/`GOSUB`,
`PROC`/`FN` with `LOCAL`/`PRIVATE` and output parameters, arrays, file
channels, top-level `ON ERROR`, `CALL`/`USR`, and a string subset (printing,
comparison, concatenation, `LEFT$`/`MID$`/`RIGHT$`/`INSTR`/`STRING$`/`CHR$`/`ASC`,
string arrays, parameters and `FN` results). CI runs the emitted programs
under QEMU (Linux and bare-metal lanes).

## Bare metal

The core (lexer, parser, interpreter and the screen model) builds `no_std` +
alloc: `cargo check --no-default-features`, and it cross-compiles for
`thumbv7em-none-eabihf` and `aarch64-unknown-none`
(`tools/check_baremetal.sh`). The `baremetal` example links it into QEMU
images (AArch64 `virt`, Cortex-M `mps2-an385`) that run an interpreted
program over the UART in a 256 KB heap; `tests/baremetal_budget.rs` keeps
the interpreter inside that budget. The `framebuffer` example runs a program
on a virtio-GPU screen. The interpreter talks to its platform only through
the `ConsoleIO` and `FileIO` traits in `src/platform.rs`.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --no-default-features -- -D warnings
cargo test
cargo run -- --test
tools/desktop_smoke.sh target/release/sophie   # after cargo build --release
python3 tools/check_manual_examples.py --python-repo ../sophie_basic
```

```text
src/lexer.rs, ast.rs, parser.rs   tokens, syntax tree, parser
src/value.rs                      values and number formatting
src/runtime.rs                    interpreter, REPL session, graphics state
src/screen.rs, font8x8.rs         text screen and frame renderer (no_std)
src/window.rs                     desktop window (feature `window`, minifb)
src/library.rs                    LIBRARY/USE file loading
src/platform.rs                   console and file traits (platform boundary)
src/framebuffer.rs                virtio-GPU console for bare metal
src/arm.rs                        native ARM/AArch64 compiler
src/cpu.rs                        CPU emulators for ASM/CPU
src/main.rs                       command line
```

The `window` feature (on by default) adds the one outside library,
`minifb`; `--no-default-features` builds have no dependencies.

## Roadmap

1. Raspberry Pi 3A+: boot to a BASIC prompt over serial, then on HDMI using
   the shared screen renderer (issue #6).
2. Sound.
3. Notarised macOS and code-signed Windows releases, opening `.bas` files
   from Finder, and package-manager installs.
4. BSD support ([plan](docs/PLATFORMS.md#future-work-bsd)).
5. A more complete native ARM compiler.

## License

MIT.
