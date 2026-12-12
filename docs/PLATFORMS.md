# Platforms

SOPHIE BASIC's hosted interpreter (`sophie`) is plain Rust with no outside
libraries and no operating-system-specific code, so one source tree builds
for every desktop system below.

## Supported desktop platforms

| Platform | Release archive | Notes |
|---|---|---|
| Linux x86_64 | `sophie-basic-VERSION-linux-x86_64.tar.gz` | Static (musl) binary: runs on any distribution, no dependencies |
| Linux arm64 | `sophie-basic-VERSION-linux-arm64.tar.gz` | Static (musl) binary. Also covers 64-bit Raspberry Pi OS. |
| macOS | `sophie-basic-VERSION-macos-universal.tar.gz` | One binary for Apple Silicon and Intel Macs |
| Windows x86_64 | `sophie-basic-VERSION-windows-x86_64.zip` | Doesn't need the Visual C++ runtime installed. Windows on ARM can run it under emulation. |

Every archive contains the `sophie` binary, `README.md`, `LICENSE`, the
example programs (`examples/`) and the BASIC library (`lib/`). Each release
also has a `SHA256SUMS` file for checking downloads.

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

## Known limitations of the desktop versions

- **No graphics window.** Graphics commands (`MODE`, `DRAW`, `PLOT`, …) draw
  into an internal picture that isn't shown on screen yet. Text programs work
  fully.
- **The `CHAIN` statement isn't implemented yet.** It gives `Mistake`.
  `*CHAIN` at the prompt works.
- **Input piped from another program is read in full before the program
  starts.** Running at a terminal isn't affected.
- **Hardware access** (`HWOPEN`) supports the `fake` back end and an FT232H
  USB adapter only.
- **32-bit Linux on ARM** (for example 32-bit Raspberry Pi OS) has no ready-built
  binary yet. Build from source there, or use 64-bit Raspberry Pi OS.

## Raspberry Pi

There are two separate routes:

- **As a program on Raspberry Pi OS (64-bit):** use the `linux-arm64`
  archive.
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
- A graphics window for the desktop versions, so graphics programs can be
  seen.
- Package-manager installs: Homebrew (macOS and Linux), winget or Scoop
  (Windows), and `.deb` packages.
- Windows on ARM and 32-bit ARM Linux binaries.
