use std::collections::VecDeque;
use std::env;
use std::io::{self, IsTerminal, Read, Write};

use sophie_basic::arm::{compile_numeric, ArmMode};
use sophie_basic::parser::parse_expression;
use sophie_basic::platform::ConsoleIO;
use sophie_basic::runtime::Session;
use sophie_basic::{run_file_capturing, run_source, VERSION};

const SMOKE: &str = r#"
10 REM SOPHIE BASIC Rust smoke test
20 FOR I=1 TO 3
30 PRINT "SOPHIE ";I
40 NEXT I
50 PRINT "Rust core OK"
"#;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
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

    let file = args.iter().find(|arg| !arg.starts_with('-'));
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

    let input = if io::stdin().is_terminal() {
        Vec::new()
    } else {
        let mut text = String::new();
        if let Err(error) = io::stdin().read_to_string(&mut text) {
            eprintln!("cannot read input: {error}");
            std::process::exit(1);
        }
        text.lines().map(str::to_string).collect()
    };

    // The interpreter executes spans recursively, so deep (but
    // legal) BASIC call nesting needs more host stack than the
    // main thread carries by default - especially in debug builds.
    // Run on a big-stack worker; the runtime's own depth cap turns
    // excess nesting into a BASIC `No room` error before this ends.
    let file = file.to_string();
    let (output, error) = match std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(move || run_file_capturing(&file, input))
    {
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

/// Console for the interactive REPL: writes go straight to stdout,
/// lines are read from stdin (shared with BASIC INPUT).
struct StdinConsole {
    chars: VecDeque<char>,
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
        // No non-blocking stdin on std alone; INKEY$ falls back to
        // the blocking read on this console.
        self.read_char()
    }
}

fn run_repl() {
    println!("SOPHIE BASIC Rust v{VERSION} (BAOBAB)");
    println!("First-party reimagining honouring the BBC Micro lineage.");
    println!("Type HELP for commands.\n");
    let mut session = Session::new(StdinConsole {
        chars: VecDeque::new(),
    });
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

fn print_help() {
    println!(
        "SOPHIE BASIC Rust {VERSION}\n\
         \n\
         usage: sophie [--test] FILE.bas\n\
         \n\
         sophie                (interactive REPL)\n\
         \n\
         native ARM codegen: sophie --emit-arm32|--emit-arm64 \"2+3*4\"\n\
         native ARM program: sophie --compile-arm32|--compile-arm64 FILE.bas\n\
         native ARM ELF: sophie --elf-arm32|--elf-arm64 FILE.bas OUT\n\
         baremetal ARM ELF (QEMU virt): sophie --elf-arm32-bare|--elf-arm64-bare FILE.bas OUT\n\
         hosted std-first core: line-numbered programs, PRINT/INPUT,\n\
         variables, arrays, expressions, IF, FOR/NEXT, WHILE/ENDWHILE,\n\
         REPEAT/UNTIL, GOTO and GOSUB/RETURN."
    );
}
