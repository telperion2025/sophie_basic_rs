# SOPHIE BASIC Rust

A Rust implementation of SOPHIE BASIC, starting from the hosted core.

This repository is **not yet full SOPHIE BASIC parity**. It is the first working
vertical slice of the Rust port: a clean, dependency-free interpreter core that
can grow toward the portable `no_std` / baremetal target.

## Current status

Implemented:

- numbered and unnumbered program lines, `:` statement separators
- `REM`
- `PRINT` with `;` and `,`, including trailing-separator semantics
- SOPHIE/BBC numeric field width for the first numeric item in `PRINT`
- `LET`/assignment
- numeric and string variables, `$` and `%` suffixes, case-insensitive names
- `DIM` and 1-D/2-D numeric/string arrays
- arithmetic: `+ - * / MOD DIV ^`
- comparisons: `= <> < <= > >=`
- boolean operators: `AND OR NOT` using BBC-style `-1`/`0`
- `IF ... THEN ... ELSE ...` single-line form
- block `IF ... THEN` / `ELSE` / `ENDIF`
- `CASE ... OF` / `WHEN` / `OTHERWISE` / `ENDCASE`
- `LOCAL`, `PRIVATE`, `SWAP`, `EVAL`
- `FOR ... NEXT` with `STEP`, `EXIT FOR`
- `WHILE ... ENDWHILE`, `EXIT WHILE`
- `REPEAT ... UNTIL`, `EXIT REPEAT`
- `EXIT PROC` / `EXIT FN`
- `GOTO`
- `GOSUB ... RETURN`
- `END`, `STOP`
- `INPUT` from supplied input lines
- `DEF PROC` / `DEF PROCname` and `DEF FN` / `DEF FNname`
- `PROC` / `PROCname` calls and `FN` calls
- inline `DEF FNname(x)=expr`
- function return with `=expr`
- `DATA` / `READ` / `RESTORE`
- `LIBRARY "file.bas"` expansion through `run_file` / CLI
- `USE "file.bas" AS alias` namespaced procedure/function imports
- dotted calls such as `g.GREET(...)` and `g.DOUBLE(...)`
- `ON ERROR GOTO` / `ON ERROR` handlers / `ON ERROR OFF`
- `ERROR`, `ERR`, `ERL`, `REPORT$`
- `RETURN` output parameters (`DEF PROCx(..., RETURN y)` and
  `PROCx(..., RETURN y)` / implicit output arguments)
- built-ins: `ABS INT SGN SQR SIN COS TAN ATN EXP LN LOG ROUND RND LEN
  LEFT$ RIGHT$ MID$ CHR$ ASC STR$ VAL INSTR STRING$`
- constants `PI`, `TRUE`, `FALSE`
- line-numbered runtime errors
- library API and CLI
- unit and integration tests
- golden conformance corpus for the implemented core
- imported Python SOPHIE golden cases where the Rust core already supports them

Not yet implemented:

- native `ON ERROR LOCAL` scoping (hosted LOCAL handlers, `LOCAL ERROR`, and `RESTORE ERROR` are implemented; the native compiler treats LOCAL handlers as global)
- full `USE` global-state isolation (library globals currently share the caller's namespace)
- `PROPERTY`/`CLASS`/OOP
- sound (`SOUND`/`ENVELOPE`/`VOICE` are accepted but silent; graphics and the desktop window are in [docs/PLATFORMS.md](docs/PLATFORMS.md))
- full native ARM ABI: string params/ops, more output-parameter forms
- CPU cabinet / emulation backends beyond the retained 6502/Z80/8086/ARMv1-3 subset cores
- inline assembler beyond the 6502/Z80/8086/ARM subsets (`ASM`/`CPU`/`?&`/`!&` hosted support exists for those CPUs; native-ARM `CALL`/`USR` take a runtime address and branch to it with genuine machine code)
- hardware bridge for the device libraries (`HW(...)` calls evaluate to 0; the pure-BASIC `sophiemaths`/`sophiedata` libraries in `lib/` run in full)
- REPL
- `no_std` / baremetal platform layer

## Install

Ready-built versions for **Linux** (x86_64 and arm64), **macOS** (Apple
Silicon and Intel) and **Windows** (x86_64) are on the
[Releases](https://github.com/telperion2025/sophie_basic_rs/releases) page. Download the archive for your system,
unpack it, and run `sophie` (`sophie.exe` on Windows) from a terminal. It
opens the SOPHIE window, with text and graphics on one screen as on a BBC
Micro; `sophie --terminal` keeps everything in the terminal instead. Try
`sophie examples/graphics.bas`.
See [docs/PLATFORMS.md](docs/PLATFORMS.md) for per-system notes, building
from source, making a release, and the plan for BSD.

## Run

```sh
cargo run -- --test
cargo run -- examples/hello.bas
```

Pipe `INPUT` values in non-interactive runs:

```sh
printf '42\nSOPHIE\n' | cargo run -- examples/input.bas
```

## Example

```basic
10 REM SOPHIE BASIC Rust
20 FOR I=1 TO 3
30   PRINT "SOPHIE ";I
40 NEXT I
50 PRINT "done"
```

## Verify

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo run -- --test
```

## Architecture

```text
src/lexer.rs    tokens, strings, numbers, identifiers, comments
src/ast.rs      expressions and statements
src/parser.rs   line/statement/expression parser
src/value.rs    SOPHIE values and formatting
src/runtime.rs  execution, variables, arrays, built-ins, control flow
src/main.rs     CLI
```

The native ARM path is intentionally a genuine compiler: it emits ARM/AArch64
machine code rather than emulating an ARM CPU. Non-ARM CPU targets will use
emulation backends.

The current native ARM subset also includes `ABS`, `SGN`, `INT`, `ROUND`, literal-string `EVAL`, `NOT`, `AND`, `OR`, integer `DIV`/`MOD`, integer `^` (non-negative exponents), `RND(n)` (exact hosted LCG sequence for `n != 0`), numeric comparisons as expressions, `TRUE`/`FALSE`, `EXIT FOR/WHILE/REPEAT/PROC/FN`, and `CASE` (numeric and string value/range/compare tests), plus `DATA`/`READ`/`RESTORE` (integer numeric data; string data converted by leading-integer parse when read into numeric variables), console `INPUT` (line-based, 255-byte stored cap), `GOTO`/`GOSUB`/`RETURN`/`END` line control flow, `CALL address`/`USR(address)` (genuine `BLR`/`BLX` to a runtime-evaluated address; result in r0/x0), file channels (`OPENIN`/`OPENOUT`/`OPENUP`/`PRINT#`/`INPUT#`/`CLOSE#`, 16 channels), `ON ERROR`/`ERROR` with `ERR`/`ERL`/`REPORT$` (top-level handlers), with shared top-level scalar/string globals and arrays in `.data` (PROC/FN bodies read/write the same cells; parameters, `LOCAL`, and `PRIVATE` shadow scalars; `DIM` inside a PROC/FN remains frame-scoped). The current native ARM string subset includes literal/variable printing, `LEN`,
string equality/inequality + lexicographic ordering, `CHR$`, `ASC`, integer `STR$`, integer `VAL`,
`LEFT$`, `RIGHT$`, `MID$`, `INSTR`, `STRING$`, string concatenation,
comma `PRINT` zones, 1-D/2-D string arrays, numeric/string `SWAP`, whole-array `SWAP`, `LOCAL`,
numeric + string scalar `PRIVATE`, string procedure parameters, scalar string return outputs,
string `FN` returns (block and inline), and simple string assignment.

The core is deliberately free of third-party crates. The language core
(lexer/parser/AST/values) builds `no_std` + alloc with
`cargo check --no-default-features` (the `std` feature, on by default, adds
the hosted runtime, file library loader, CLI, and native ARM compiler). The
core (including the interpreter runtime) cross-compiles for
`thumbv7em-none-eabihf` and `aarch64-unknown-none`
(`tools/check_baremetal.sh`, CI-gated), and the `baremetal` example links it
into runnable QEMU images executing an interpreted program (AArch64 `virt`
and Cortex-M `mps2-an385`; panic handler, bump allocator, UART output,
FP/SIMD enabled at entry); `src/framebuffer.rs` provides the virtio-GPU
driver and an 8x8-font text renderer behind the console boundary
(`FrameBufferConsole`: scanout output, PL011 UART input with echo), and
the `framebuffer` example runs an interpreted BASIC program on it
(`FB-OK` over the UART when the program ends);
`src/platform.rs` defines the console/file traits forming the platform
boundary, `src/cpu.rs` defines the CPU emulation trait with MOS 6502,
Z80, 8086, and classic ARM cores for the retained (emulated) targets,
and the interpreter runtime is
generic over its console backend (`Runtime::with_console_io`); the hosted
runtime implements file I/O behind `FileIO` (`StdFiles`) and console I/O
behind `ConsoleIO` (`QueueConsole`, an injected input queue plus
accumulated output buffer).

## Roadmap

1. Full ARM32/ARM64 native compiler for the BASIC runtime and `CALL`.
2. Emulation backends for non-ARM CPUs.
3. Shared Python/Rust conformance expansion.
5. Serial/framebuffer backend on the `no_std` core (baremetal ARM ELF
   variant with PL011 UART output/input and a static string-allocation
   arena already available via `--elf-arm32-bare`/`--elf-arm64-bare`; the
   virtio-GPU framebuffer backend lives in the platform layer
   (`src/framebuffer.rs`) and drives `examples/framebuffer.rs`).
6. Baremetal bring-up.

The Python SOPHIE BASIC repository remains the reference implementation and
conformance target.

## License

MIT.
