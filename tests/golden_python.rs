//! Runs the Python interpreter's golden corpus (copied into
//! `tests/golden_py/`) through the Rust interpreter, comparing
//! whitespace-normalised output the same way the Python harness
//! (`tests/test_golden.py`) does: screen text with errors rendered
//! as `MSG at line N`, `.in` files feeding INPUT lines, and a
//! per-case temporary working directory for file programs.
//!
//! Categories not yet ported (oop, events, graphics) are skipped
//! and reported; everything else must pass.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sophie_basic::parser::parse_program;
use sophie_basic::runtime::Runtime;

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "bas") {
            out.push(path);
        }
    }
}

fn canon(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn render(source: &str, input: Vec<String>) -> String {
    let program = match parse_program(source) {
        Ok(program) => program,
        Err(error) => return format_error(&error),
    };
    let (output, result) = Runtime::new(&program, input).run_capturing();
    match result {
        Ok(()) => output,
        Err(error) => format!("{output}\n{}", format_error(&error)),
    }
}

fn format_error(error: &sophie_basic::error::BasicError) -> String {
    match error.line {
        Some(line) => format!("{} at line {}\n", error.message, line),
        None => format!("{}\n", error.message),
    }
}

fn run_case(case: &Path) -> Result<(), String> {
    let source = fs::read_to_string(case).unwrap();
    let expected = fs::read_to_string(case.with_extension("out")).unwrap();
    let input_path = case.with_extension("in");
    let input: Vec<String> = if input_path.exists() {
        fs::read_to_string(&input_path)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };
    let actual = render(&source, input);
    if canon(&actual) == canon(&expected) {
        Ok(())
    } else {
        Err(format!(
            "{}:\n expected {:?}\n actual   {:?}",
            case.display(),
            expected,
            actual
        ))
    }
}

fn categorize(cases: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>) {
    let mut main = Vec::new();
    let mut fileio = Vec::new();
    let mut skipped = Vec::new();
    for case in cases {
        let rel = case
            .strip_prefix(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden_py"))
            .unwrap_or(case)
            .to_path_buf();
        let first = rel
            .components()
            .next()
            .map(|c| c.as_os_str().to_str().unwrap_or(""))
            .unwrap_or("");
        match first {
            "oop" | "events" | "graphics" => skipped.push(case.clone()),
            "fileio" => fileio.push(case.clone()),
            _ => {
                // Error cases that exercise unported OOP/CLASS features.
                const OOP_ERROR_CASES: &[&str] = &[
                    "interface_args",
                    "interface_class",
                    "interface_method",
                    "no_setter",
                    "property_type",
                ];
                let stem = case.file_stem().unwrap().to_str().unwrap_or("");
                if OOP_ERROR_CASES.contains(&stem) {
                    skipped.push(case.clone());
                } else {
                    main.push(case.clone());
                }
            }
        }
    }
    (main, fileio, skipped)
}

fn all_cases() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden_py");
    let mut cases = Vec::new();
    collect(&root, &mut cases);
    cases.sort();
    cases
}

#[test]
fn python_golden_corpus() {
    let cases = all_cases();
    assert!(!cases.is_empty(), "golden_py corpus is empty");
    let (main, fileio, skipped) = categorize(&cases);
    let mut failures = Vec::new();
    let original_dir = std::env::current_dir().unwrap();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    for (index, case) in main.iter().enumerate() {
        // Per-case temp working directory (the Python harness does
        // the same): file-writing cases must not pollute the repo.
        let dir = std::env::temp_dir().join(format!("sophie_golden_{stamp}_{index}"));
        fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let result = run_case(case);
        std::env::set_current_dir(&original_dir).unwrap();
        let _ = fs::remove_dir_all(&dir);
        if let Err(failure) = result {
            failures.push(failure);
        }
    }
    eprintln!(
        "python golden: {} run, {} skipped (oop/events/graphics/interface), {} failures",
        main.len(),
        skipped.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));

    // Fileio cases run in per-case temporary directories; doing them
    // in this same test (not a parallel one) avoids cwd races with
    // the in-process corpus above.
    if fileio.is_empty() {
        return;
    }
    let original_dir = std::env::current_dir().unwrap();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut failures = Vec::new();
    for case in &fileio {
        let dir = std::env::temp_dir().join(format!("sophie_golden_fileio_{stamp}"));
        fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let result = run_case(case);
        std::env::set_current_dir(&original_dir).unwrap();
        let _ = fs::remove_dir_all(&dir);
        if let Err(failure) = result {
            failures.push(failure);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
