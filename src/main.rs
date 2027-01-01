// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use std::collections::VecDeque;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::sync::{Arc, Mutex};

use sophie_basic::arm::{compile_numeric, ArmMode};
use sophie_basic::parser::parse_expression;
use sophie_basic::platform::ConsoleIO;
use sophie_basic::runtime::Session;
use sophie_basic::{run_source, VERSION};

/// Nested-call depth for desktop runs. Every interpreter here runs on a
/// 512 MB stack; a release build needs at most ~5.5 KB per level, so
/// 10,000 levels use ~55 MB. Debug builds need ~60x more per level.
const DESKTOP_CALL_DEPTH: usize = if cfg!(debug_assertions) {
    1_000
} else {
    10_000
};

const SMOKE: &str = r#"
10 REM SOPHIE BASIC Rust smoke test
20 FOR I=1 TO 3
30 PRINT "SOPHIE ";I
40 NEXT I
50 PRINT "Rust core OK"
"#;

fn main() {
    // Older macOS versions pass `-psn_...` to apps started from Finder.
    let args: Vec<String> = env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with("-psn_"))
        .collect();
    let mac_app = launched_as_mac_app();
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("SOPHIE BASIC Rust {}", VERSION);
        return;
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return;
    }
    if let Some(index) = args.iter().position(|arg| {
        arg == "--emit-arm32"
            || arg == "--emit-arm64"
            || arg == "--compile-arm32"
            || arg == "--compile-arm64"
            || arg == "--elf-arm32"
            || arg == "--elf-arm64"
            || arg == "--elf-arm32-bare"
            || arg == "--elf-arm64-bare"
    }) {
        let elf_mode = args[index].starts_with("--elf");
        let compile_program_mode = args[index].starts_with("--compile") || elf_mode;
        let mode = if args[index].contains("32") {
            ArmMode::Arm32
        } else {
            ArmMode::Arm64
        };
        if compile_program_mode {
            let Some(file) = args.get(index + 1) else {
                eprintln!("missing file");
                std::process::exit(2);
            };
            let source = match std::fs::read_to_string(file) {
                Ok(source) => source,
                Err(error) => {
                    eprintln!("cannot read {file}: {error}");
                    std::process::exit(1);
                }
            };
            if elf_mode {
                let Some(out) = args.get(index + 2) else {
                    eprintln!("missing output file");
                    std::process::exit(2);
                };
                let compiled = if args[index].ends_with("-bare") {
                    sophie_basic::arm::compile_program_baremetal_elf(&source, mode)
                } else {
                    sophie_basic::arm::compile_program_elf(&source, mode)
                };
                match compiled {
                    Ok(bytes) => {
                        if let Err(error) = std::fs::write(out, bytes) {
                            eprintln!("cannot write {out}: {error}");
                            std::process::exit(1);
                        }
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(1);
                    }
                }
                return;
            }
            match sophie_basic::arm::compile_program(&source, mode) {
                Ok(code) => {
                    println!("{}", code.hex());
                    for line in code.asm {
                        println!("{line}");
                    }
                }
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
            return;
        }
        let mode = if args[index] == "--emit-arm32" {
            ArmMode::Arm32
        } else {
            ArmMode::Arm64
        };
        let Some(expression) = args.get(index + 1) else {
            eprintln!("missing expression");
            std::process::exit(2);
        };
        match parse_expression(expression).and_then(|expr| compile_numeric(&expr, mode)) {
            Ok(code) => {
                println!("{}", code.hex());
                for line in code.asm {
                    println!("{line}");
                }
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|arg| arg == "--test") {
        match run_source(SMOKE, Vec::new()) {
            Ok(output) => {
                print!("{output}");
                if output.contains("Rust core OK") {
                    println!("All Rust self-tests passed.");
                } else {
                    eprintln!("Rust self-test failed: missing marker");
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }

    // `--screenshot OUT.png FILE.bas`: run headlessly through the screen
    // renderer and save the final screen (tests, docs, CI).
    let screenshot = args
        .iter()
        .position(|arg| arg == "--screenshot")
        .map(|index| match args.get(index + 1) {
            Some(path) => path.clone(),
            None => {
                eprintln!("missing output file for --screenshot");
                std::process::exit(2);
            }
        });
    let file = args
        .iter()
        .filter(|arg| !arg.starts_with('-'))
        .find(|arg| Some(*arg) != screenshot.as_ref())
        .cloned();
    if let Some(out) = screenshot {
        let Some(file) = file else {
            eprintln!("missing program file for --screenshot");
            std::process::exit(2);
        };
        std::process::exit(run_screenshot(&file, &out));
    }

    let force_terminal = args.iter().any(|arg| arg == "--terminal" || arg == "--tty");
    // An app started from Finder or the Dock has no terminal: it always
    // uses the window, and starts in Documents (Finder starts apps in /).
    let force_window = args.iter().any(|arg| arg == "--window") || mac_app;
    let mut folder_note = None;
    if mac_app && !force_terminal {
        if let Some(folder) = app_start_folder() {
            if env::set_current_dir(&folder).is_ok() {
                folder_note = Some(folder.display().to_string());
            }
        }
    }
    #[cfg(feature = "window")]
    if !force_terminal && (force_window || window_wanted()) {
        let job_file = file.clone();
        match sophie_basic::window::run("SOPHIE BASIC", move |console| {
            window_session(console, job_file, folder_note)
        }) {
            Ok(()) => std::process::exit(0),
            Err(error) if force_window => {
                eprintln!("cannot open a window: {error}");
                std::process::exit(1);
            }
            // No display (for example over SSH): carry on in the terminal.
            Err(_) => {}
        }
    }
    #[cfg(not(feature = "window"))]
    if force_window && !force_terminal {
        eprintln!("this build has no window support");
        std::process::exit(1);
    }

    let Some(file) = file else {
        // No file: interactive REPL (also the piped-stdin mode).
        match std::thread::Builder::new()
            .stack_size(512 * 1024 * 1024)
            .spawn(run_repl)
        {
            Ok(handle) => {
                let _ = handle.join();
            }
            Err(_) => run_repl(),
        }
        return;
    };

    // The interpreter executes spans recursively, so deep (but
    // legal) BASIC call nesting needs more host stack than the
    // main thread carries by default - especially in debug builds.
    // Run on a big-stack worker; the runtime's own depth cap turns
    // excess nesting into a BASIC `No room` error before this ends.
    // Output streams to stdout as the program prints; INPUT reads a
    // line from stdin only when the program asks for it.
    let file = file.to_string();
    let (output, error) = match std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(move || {
            sophie_basic::runtime::run_file_with_console_depth(
                &file,
                StdinConsole {
                    chars: VecDeque::new(),
                    interactive: io::stdin().is_terminal(),
                },
                DESKTOP_CALL_DEPTH,
            )
        }) {
        Ok(handle) => handle.join().unwrap_or_else(|_| {
            (
                String::new(),
                Some(sophie_basic::error::BasicError::new("Internal error")),
            )
        }),
        Err(_) => (
            String::new(),
            Some(sophie_basic::error::BasicError::new(
                "cannot start interpreter thread",
            )),
        ),
    };
    print!("{output}");
    if let Some(error) = error {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

/// Console for the terminal: writes go straight to stdout, lines are
/// read from stdin when asked for (REPL commands and BASIC INPUT).
struct StdinConsole {
    chars: VecDeque<char>,
    /// stdin is a keyboard: `INKEY$` cannot wait for single keys there
    /// (standard Rust has no raw mode), so it reports no key instead of
    /// blocking. Piped input is read as data.
    interactive: bool,
}

impl ConsoleIO for StdinConsole {
    fn write(&mut self, bytes: &[u8]) {
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(bytes);
        let _ = stdout.flush();
    }

    fn read_line(&mut self) -> Option<String> {
        let mut line = String::new();
        match io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim_end_matches(['\n', '\r']).to_string()),
        }
    }

    fn read_char(&mut self) -> Option<char> {
        if self.chars.is_empty() {
            let line = self.read_line()?;
            self.chars.extend(line.chars());
            self.chars.push_back('\n');
        }
        self.chars.pop_front()
    }

    fn poll_char(&mut self) -> Option<char> {
        if self.interactive && self.chars.is_empty() {
            return None;
        }
        self.read_char()
    }
}

fn run_repl() {
    println!("SOPHIE BASIC Rust v{VERSION} (BAOBAB)");
    println!("First-party reimagining honouring the BBC Micro lineage.");
    println!("Type HELP for commands.\n");
    let mut session = Session::new(StdinConsole {
        chars: VecDeque::new(),
        interactive: io::stdin().is_terminal(),
    });
    session.set_call_depth_limit(DESKTOP_CALL_DEPTH);
    loop {
        print!("{}", session.prompt());
        let _ = io::stdout().flush();
        let Some(line) = session.read_line() else {
            break;
        };
        session.enter_line(&line);
        if session.is_quit() {
            break;
        }
    }
}

/// Whether this process is a macOS app started from Finder or the Dock:
/// the executable sits in `NAME.app/Contents/MacOS/`.
fn launched_as_mac_app() -> bool {
    cfg!(target_os = "macos")
        && env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.ends_with("Contents/MacOS")))
            .unwrap_or(false)
}

/// Where an app launch starts: the user's Documents folder, or their
/// home folder if there is no Documents folder. `None` keeps the
/// current folder (for example when started with `open` from a shell
/// in a project folder).
fn app_start_folder() -> Option<std::path::PathBuf> {
    let current = env::current_dir().ok()?;
    if current != std::path::Path::new("/") {
        return None;
    }
    let home = std::path::PathBuf::from(env::var_os("HOME")?);
    let documents = home.join("Documents");
    Some(if documents.is_dir() { documents } else { home })
}

/// Whether to open a window: started from a terminal (not piped, so
/// scripts and tests keep plain text output) with a display available.
#[cfg(feature = "window")]
fn window_wanted() -> bool {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return false;
    }
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        return true;
    }
    ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|name| env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// The whole session in the window: optionally run a file, then the
/// prompt, all on the machine screen.
#[cfg(feature = "window")]
fn window_session(
    console: sophie_basic::window::WindowConsole,
    file: Option<String>,
    folder_note: Option<String>,
) {
    let mut session = Session::new(console);
    session.set_call_depth_limit(DESKTOP_CALL_DEPTH);
    session.emit(&format!(
        "SOPHIE BASIC Rust v{VERSION} (BAOBAB)\n\nType HELP for commands.\n"
    ));
    if let Some(folder) = folder_note {
        session.emit(&format!(
            "Folder: {folder}\n(*CHDIR \"path\" to change, *CAT to list)\n"
        ));
    }
    session.emit("\n");
    if let Some(file) = file {
        session.run_file(&file);
    }
    loop {
        let prompt = session.prompt();
        session.emit(&prompt);
        let Some(line) = session.read_line() else {
            break;
        };
        session.enter_line(&line);
        if session.is_quit() {
            break;
        }
    }
}

/// The last frame a [`CaptureConsole`] was shown.
type CapturedFrame = Arc<Mutex<(usize, usize, Vec<u32>)>>;

/// A display console with no window: keeps the last frame for
/// `--screenshot`, and reads keys and lines from piped input when the
/// program asks (a keyboard is never read: there is no window).
struct CaptureConsole {
    frame: CapturedFrame,
    piped: bool,
    chars: VecDeque<char>,
}

impl CaptureConsole {
    fn next_line(&mut self) -> Option<String> {
        if !self.piped {
            return None;
        }
        let mut line = String::new();
        match io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim_end_matches(['\n', '\r']).to_string()),
        }
    }

    fn next_char(&mut self) -> Option<char> {
        if self.chars.is_empty() {
            let line = self.next_line()?;
            self.chars.extend(line.chars());
            self.chars.push_back('\r');
        }
        self.chars.pop_front()
    }
}

impl ConsoleIO for CaptureConsole {
    fn write(&mut self, _bytes: &[u8]) {}

    fn read_line(&mut self) -> Option<String> {
        self.next_line()
    }

    fn read_char(&mut self) -> Option<char> {
        self.next_char()
    }

    fn poll_char(&mut self) -> Option<char> {
        self.next_char()
    }

    fn is_display(&self) -> bool {
        true
    }

    fn present(&mut self, width: usize, height: usize, pixels: &[u32]) {
        *self.frame.lock().unwrap() = (width, height, pixels.to_vec());
    }
}

/// Runs `file` headlessly with display semantics and writes the final
/// screen to `out` as a PNG. Returns the process exit status.
fn run_screenshot(file: &str, out: &str) -> i32 {
    let frame: CapturedFrame = Arc::new(Mutex::new((0, 0, Vec::new())));
    let console = CaptureConsole {
        frame: Arc::clone(&frame),
        piped: !io::stdin().is_terminal(),
        chars: VecDeque::new(),
    };
    let file = file.to_string();
    let worker = std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(move || {
            let mut session = Session::new(console);
            session.set_call_depth_limit(DESKTOP_CALL_DEPTH);
            session.run_file(&file);
            session.refresh();
        });
    if !worker.is_ok_and(|handle| handle.join().is_ok()) {
        eprintln!("interpreter failed");
        return 1;
    }
    let (width, height, pixels) = &*frame.lock().unwrap();
    match write_png(out, *width, *height, pixels) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("cannot write {out}: {error}");
            1
        }
    }
}

/// Writes 0xRRGGBB pixels as an RGB PNG (stored, uncompressed deflate:
/// no compression library needed).
fn write_png(path: &str, width: usize, height: usize, pixels: &[u32]) -> io::Result<()> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    let mut raw = Vec::with_capacity(height * (1 + width * 3));
    for row in pixels.chunks(width.max(1)).take(height) {
        raw.push(0);
        for &p in row {
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(i + 1 == blocks.len()));
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png)
}

fn print_help() {
    const HELP: &str = r#"usage: sophie [options] [FILE.bas]

  sophie                    interactive prompt
  sophie FILE.bas           run a program, then the prompt

From a terminal with a display, SOPHIE opens its own window (text and
graphics on one screen, like a BBC Micro). Piped input or output, or no
display, keeps everything in the terminal.

  --terminal, --tty         use the terminal, never a window
  --window                  insist on a window (error if none can open)
  --screenshot OUT.png FILE.bas
                            run without a window; save the final screen
  --test                    built-in self-test
  --help                    this text

Native ARM compiler:
  --emit-arm32|--emit-arm64 "2+3*4"          show the code for an expression
  --compile-arm32|--compile-arm64 FILE.bas   assembly for a program
  --elf-arm32|--elf-arm64 FILE.bas OUT       Linux ARM executable
  --elf-arm32-bare|--elf-arm64-bare FILE.bas OUT
                                             bare-metal image (QEMU virt)

Documentation: README.md and docs/PLATFORMS.md"#;
    println!("SOPHIE BASIC Rust {VERSION}\n\n{HELP}");
}
