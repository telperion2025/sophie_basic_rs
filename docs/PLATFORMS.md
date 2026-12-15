# Platforms

SOPHIE BASIC's hosted interpreter (`sophie`) is plain Rust with no
operating-system-specific code, so one source tree builds for every desktop
system below. Its one outside library is `minifb`, for the desktop window;
bare-metal builds leave it out.

## Supported desktop platforms

| Platform | Release archive | Notes |
|---|---|---|
| Linux x86_64 | `sophie-basic-VERSION-linux-x86_64.tar.gz` | Needs glibc 2.35 or newer: Ubuntu 22.04+, Debian 12+, Fedora 36+ and similar |
| Linux arm64 | `sophie-basic-VERSION-linux-arm64.tar.gz` | The same requirement. Also covers 64-bit Raspberry Pi OS (bookworm). |
| macOS | `sophie-basic-VERSION-macos-universal.tar.gz` | One binary for Apple Silicon and Intel Macs |
| Windows x86_64 | `sophie-basic-VERSION-windows-x86_64.zip` | Doesn't need the Visual C++ runtime installed. Windows on ARM can run it under emulation. |

Every archive contains the `sophie` binary, `README.md`, `LICENSE`, the
example programs (`examples/`, including `graphics.bas`) and the BASIC
library (`lib/`). Each release also has a `SHA256SUMS` file for checking
downloads.

## The SOPHIE window

Started from a terminal on a computer with a display, `sophie` opens its own
window, and the whole session happens there, as on a BBC Micro: the prompt,
program text, `INPUT`, and graphics all share one screen.

- **Graphics:** every `MODE` from 0 to 29, `GCOL`, `MOVE`, `DRAW`, `PLOT`
  (including dotted lines and filled triangles), `LINE`, `CIRCLE`, `ELLIPSE`,
  `RECTANGLE`, `FILL`, `ORIGIN`, `POINT`, `CLG`, and the palette (`VDU 19`,
  `VDU 20`). The low-resolution modes are shown at the BBC Micro's shape,
  with wide pixels in `MODE 2`.
- **Text:** a real character screen with a cursor: `CLS`, `COLOUR n` (and
  `COLOUR 128+n` for a background in modes of up to 16 colours),
  `TAB(x,y)`, `POS`, `VPOS`, `WIDTH`, and the `VDU` cursor codes. The text
  scrolls; graphics stay put, as in the Python reference.
- **Keyboard:** `INPUT` and the prompt have a line editor (Backspace/Delete,
  Enter). `GET`, `GET$`, `INKEY$`, and `INKEY(n)` waiting up to n
  hundredths of a second. The cursor keys return the BBC Micro's codes 136
  (left), 137 (right), 138 (down) and 139 (up).
- **Escape** stops a running program with the `Escape` error, which
  `ON ERROR` can catch, just as on the BBC Micro.
- **Mouse:** `MOUSEX`, `MOUSEY` in machine pixels, `MOUSE` (buttons: 1 left,
  2 middle, 4 right) and `BUTTON`.
- **Smooth animation:** draw a frame between `FRAMEBEGIN` and `FRAMEEND`
  and it appears all at once.
- The window can be resized; the picture keeps its shape.
- `SOUND`, `ENVELOPE` and `VOICE` are accepted but silent, and `TINT` is
  recorded without changing colours, both as in the Python reference.

Try `sophie examples/graphics.bas`.

### Choosing window or terminal

| Command | What happens |
|---|---|
| `sophie` / `sophie FILE.bas` from a terminal | The window opens. A file runs first, then the prompt appears in the window. |
| `sophie --terminal ...` (or `--tty`) | Everything stays in the terminal, as before. |
| Input or output piped (`... \| sophie`, scripts, CI) | Terminal, automatically, so scripts get plain text. |
| No display (for example over SSH) | Terminal, automatically. `--window` turns this into an error instead. |
| `sophie --screenshot OUT.png FILE.bas` | No window: runs the program and saves the final screen as a PNG. Useful for documentation and tests. A program that waits for the mouse never finishes in this mode. |

Closing the window, or typing `QUIT`, ends the session.

On Linux the window needs X11 or Wayland, which every desktop provides.

Every push is tested on Linux, macOS and Windows: the full test suite, plus
`tools/desktop_smoke.sh` on the release binary. That smoke test covers
running a program, programs saved with Windows (CRLF) line endings, `INPUT`
from a pipe, file channels, `USE` libraries and the interactive prompt. The
release workflow runs the same smoke test on the exact binary it packages.

## Installing

### Linux

```sh
tar -xzf sophie-basic-VERSION-linux-x86_64.tar.gz
cd sophie-basic-VERSION-linux-x86_64
./sophie examples/hello.bas
```

To use `sophie` from anywhere, copy it to a folder on your `PATH`, for
example `~/.local/bin`.

### macOS

```sh
tar -xzf sophie-basic-VERSION-macos-universal.tar.gz
cd sophie-basic-VERSION-macos-universal
xattr -d com.apple.quarantine sophie   # see below
./sophie examples/hello.bas
```

The binary isn't signed with an Apple Developer ID yet. macOS therefore
blocks it when it was downloaded with a browser, and the `xattr` command
above removes that block. Archives downloaded with `curl` aren't affected.
Signing and notarisation need a paid Apple Developer account; see "Future
work" below.

### Windows

Unzip `sophie-basic-VERSION-windows-x86_64.zip`, open a terminal
(PowerShell or Windows Terminal) in the unzipped folder, and run:

```powershell
.\sophie.exe examples\hello.bas
```

The `.exe` isn't code-signed yet, so Windows SmartScreen may show a warning
the first time. Choose **More info**, then **Run anyway**.

### Running

- `sophie` starts the interactive prompt.
- `sophie FILE.bas` runs a program.
- `sophie --help` lists the other options.

Programs and data files can use either LF or CRLF line endings on any
system.

## Building from source

Install Rust from <https://rustup.rs>, then:

```sh
cargo build --release
# binary: target/release/sophie (target\release\sophie.exe on Windows)
tools/desktop_smoke.sh target/release/sophie
```

## Making a release

1. Set `version` in `Cargo.toml` (for example `0.2.0`) and commit.
2. Tag that commit with the same version and push the tag:
   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```
3. The `release` workflow builds all four archives, smoke-tests each binary,
   and creates a **draft** release with the archives and `SHA256SUMS`
   attached. It refuses to build if the tag doesn't match `Cargo.toml`.
4. Check the draft on the Releases page, then publish it.

To test the builds without making a release, run the `release` workflow by
hand (**Actions**, then **release**, then **Run workflow**). The archives
appear as downloadable artifacts on that run.

## Behaviour notes and known limitations

- **Colours are the BBC Micro's** in modes of 16 colours or fewer: 0 black,
  1 red, 2 green, 3 yellow, 4 blue, 5 magenta, 6 cyan, 7 white, with the
  BBC's default palettes (`MODE 1`: black, red, yellow, white). Colours
  8–15 flash on a BBC Micro; SOPHIE shows them steadily in their first
  colour. `VDU 19,l,p` sets a logical colour to physical colour p, and
  `VDU 19,l,16,r,g,b` to an exact colour. The default pen is white in every
  mode.
- **`ORIGIN` adds to coordinates**, as the Python user manual's examples
  and the BBC Micro do: after `ORIGIN 160,128`, `MOVE 0,0` is the screen
  centre in `MODE 1`. `POINT` uses the same shifted coordinates. (The
  Python reference manual, and one line of the user manual's graphics
  reference, still say it subtracts; that text needs correcting.)
- **`CHAIN "file"`**, in a program or at the prompt, loads and runs another
  program, keeping the resident integers `A%`–`Z%`, as on the BBC Micro.
- **Piped input is read a line at a time**, when the program asks for it,
  and output appears as it is printed. At a terminal, `INKEY$` cannot wait
  for single keys (standard Rust has no raw keyboard mode), so it reports
  no key there; in the window it works fully.
- **Recursion:** up to 10,000 nested `PROC`/`FN`/`GOSUB` calls; beyond that
  a program gets the catchable `No room` error.
- **Hardware access** (`HWOPEN`) supports the `fake` back end and an FT232H
  USB adapter only.
- **32-bit Linux on ARM** (for example 32-bit Raspberry Pi OS) has no ready-built
  binary yet. Build from source there, or use 64-bit Raspberry Pi OS.
- **The Linux binaries need glibc 2.35 or newer**, because the window loads
  the system's display libraries. On older systems, build from source.

## Raspberry Pi

There are two separate routes:

- **As a program on Raspberry Pi OS (64-bit):** use the `linux-arm64`
  archive. On the Pi desktop it opens the SOPHIE window, graphics included.
- **Booting straight into BASIC, with no operating system:** this is the
  project's bare-metal goal. Step 1, for the Raspberry Pi 3A+, is tracked in
  issue #6.

## Future work: BSD

The interpreter has no operating-system-specific code, so BSD support is
mostly a matter of CI and packaging rather than porting. Rust's support
differs between the BSDs, and that sets the order:

| System | Rust target | Rust support |
|---|---|---|
| FreeBSD x86_64 | `x86_64-unknown-freebsd` | Tier 2 with host tools: `rustup` provides the standard library |
| NetBSD x86_64 | `x86_64-unknown-netbsd` | Tier 2 with host tools: `rustup` provides the standard library |
| OpenBSD x86_64 | `x86_64-unknown-openbsd` | Tier 3: no `rustup` standard library. Use OpenBSD's own packaged Rust. |
| FreeBSD arm64 | `aarch64-unknown-freebsd` | Tier 3 |

Plan:

1. **Compile check in CI.** Add
   `cargo check --target x86_64-unknown-freebsd` and
   `cargo check --target x86_64-unknown-netbsd` to the Linux CI job. This
   catches anything Linux-specific that slips in, and needs no BSD machine
   or linker.
2. **Full tests on FreeBSD.** Run `cargo test` and
   `tools/desktop_smoke.sh` inside a FreeBSD virtual machine in GitHub
   Actions (for example with the `vmactions/freebsd-vm` action).
3. **FreeBSD release archive.** Build `sophie-basic-VERSION-freebsd-x86_64.tar.gz`
   in that VM as part of the release workflow.
4. **FreeBSD port.** Submit a port (`lang/sophie-basic`, using the ports
   framework's `USES=cargo`), so it installs with `pkg install`.
5. **NetBSD, then OpenBSD.** Repeat steps 2–3 for NetBSD (also tier 2). For
   OpenBSD, build natively with OpenBSD's packaged Rust (tier 3), and
   consider a port in OpenBSD's ports tree.

## Future work: desktop

- Code-sign and notarise the macOS binary, and code-sign the Windows
  `.exe`, so there are no security warnings.
- Sound for `SOUND`/`ENVELOPE`.
- Package-manager installs: Homebrew (macOS and Linux), winget or Scoop
  (Windows), and `.deb` packages.
- Windows on ARM and 32-bit ARM Linux binaries.
