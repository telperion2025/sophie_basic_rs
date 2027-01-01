// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use std::fs;
use std::path::{Path, PathBuf};

use sophie_basic::run_source;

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

#[test]
fn shared_golden_corpus() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut cases = Vec::new();
    collect(&root, &mut cases);
    cases.sort();
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        // TIME$ is empty on no_std/bare-metal builds by design.
        if cfg!(not(feature = "std")) && case.ends_with("time_string.bas") {
            continue;
        }
        let source = fs::read_to_string(&case).unwrap();
        let expected = fs::read_to_string(case.with_extension("out")).unwrap();
        match run_source(&source, Vec::new()) {
            Ok(actual) if canon(&actual) == canon(&expected) => {}
            Ok(actual) => failures.push(format!(
                "{}:\n expected {:?}\n actual   {:?}",
                case.display(),
                expected,
                actual
            )),
            Err(error) => failures.push(format!("{}: {error}", case.display())),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

fn canon(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}
