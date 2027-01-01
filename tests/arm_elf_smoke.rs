// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    std::env::temp_dir().join(format!("sophie-{name}-{}-{nanos}", std::process::id()))
}

fn qemu(bin: &str) -> Option<String> {
    [format!("{bin}-static"), bin.to_string()]
        .into_iter()
        .find(|candidate| {
            Command::new(candidate)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
        })
}

fn run_case(mode_flag: &str, qemu_bin: &str) {
    let dir = temp_dir(qemu_bin);
    fs::create_dir_all(&dir).expect("mkdir");
    let src = dir.join("hello.bas");
    let out = dir.join("hello.elf");
    fs::write(&src, "10 PRINT \"HELLO\"\n20 PRINT 42\n30 END\n").expect("write");
    let status = Command::new(env!("CARGO_BIN_EXE_sophie"))
        .args([mode_flag, src.to_str().unwrap(), out.to_str().unwrap()])
        .status()
        .expect("compile elf");
    assert!(status.success());
    let run = Command::new(qemu_bin).arg(&out).output().expect("qemu run");
    assert!(run.status.success(), "qemu failed: {:?}", run);
    let stdout = String::from_utf8(run.stdout).expect("utf8");
    assert_eq!(stdout, "HELLO\n42\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn arm64_elf_runs_under_qemu_when_available() {
    let Some(qemu) = qemu("qemu-aarch64") else {
        eprintln!("skip: qemu-aarch64 not found");
        return;
    };
    run_case("--elf-arm64", &qemu);
}

#[test]
fn arm32_elf_runs_under_qemu_when_available() {
    let Some(qemu) = qemu("qemu-arm") else {
        eprintln!("skip: qemu-arm not found");
        return;
    };
    run_case("--elf-arm32", &qemu);
}
