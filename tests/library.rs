#![cfg(feature = "std")]
// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Unique temp dir per call. Nanosecond stamps alone collide when
/// tests run in parallel threads (same-microsecond starts write
/// the same main.bas), so include pid + a process-wide counter.
fn unique_temp_dir(prefix: &str) -> std::path::PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}_{}_{stamp}_{n}", std::process::id()))
}

use sophie_basic::run_file_with_input;

#[test]
fn library_files_merge_into_the_program() {
    let dir = unique_temp_dir("sophie_rust_lib");
    fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.bas");
    let main = dir.join("main.bas");
    fs::write(&lib, "100 PRINT \"LIB\":RETURN\n").unwrap();
    fs::write(
        &main,
        "10 LIBRARY \"lib.bas\"\n20 GOSUB 100\n30 PRINT \"DONE\"\n40 END\n",
    )
    .unwrap();
    let output = run_file_with_input(main.to_str().unwrap(), Vec::new()).unwrap();
    assert_eq!(output, "LIB\nDONE\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn use_namespaces_procedures() {
    let dir = unique_temp_dir("sophie_rust_use");
    fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.bas");
    let main = dir.join("main.bas");
    fs::write(
        &lib,
        "100 DEF PROCGREET(S$)\n110 PRINT \"HELLO \";S$\n120 ENDPROC\n",
    )
    .unwrap();
    fs::write(
        &main,
        "10 USE \"lib.bas\" AS g\n20 g.GREET(\"x\")\n30 END\n",
    )
    .unwrap();
    let output = run_file_with_input(main.to_str().unwrap(), Vec::new()).unwrap();
    assert_eq!(output, "HELLO x\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn library_statement_without_loader_is_an_error() {
    let error = sophie_basic::run_source("10 LIBRARY \"x.bas\"\n", Vec::new()).unwrap_err();
    assert!(error.message.contains("file loader"));
}

fn temp_main(source: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = unique_temp_dir("sophie_rust_port");
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.bas");
    fs::write(&main, source).unwrap();
    (dir, main)
}

fn lib_path(name: &str) -> String {
    format!("{}/lib/{name}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn sophiemaths_library_driver() {
    let source = format!(
        "10 USE \"{}\" AS maths\n\
         20 A%=maths.SM_ARANGE(1,6,1)\n\
         30 B%=maths.SM_FULL(5,10)\n\
         40 C%=maths.SM_ADD(A%,B%)\n\
         50 PRINT maths.SM_SUM(C%)\n\
         60 PRINT maths.SM_GET(C%,2)\n\
         70 D%=maths.SM_EYE(3)\n\
         80 PRINT maths.SM_GET2(D%,1,1)\n\
         90 E%=maths.SM_ONES2(2,3)\n\
         100 PRINT maths.SM_SUM(E%)\n\
         110 F%=maths.SM_DOT(A%,A%)\n\
         120 PRINT F%\n\
         130 END\n",
        lib_path("sophiemaths.bas")
    );
    let (dir, main) = temp_main(&source);
    let output = run_file_with_input(main.to_str().unwrap(), Vec::new()).unwrap();
    assert_eq!(
        output,
        "        65\n        13\n         1\n         6\n        55\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sophiedata_library_driver() {
    let (dir, main) = temp_main("");
    let csv = dir.join("people.csv");
    fs::write(
        &csv,
        "name,age,city\nAda,36,London\nBob,41,Paris\nCid,25,Rome\nDee,52,Paris\n",
    )
    .unwrap();
    let source = format!(
        "10 USE \"{}\" AS data\n\
         20 D%=data.SD_READCSV(\"{}\")\n\
         30 PRINT data.SD_ROWS(D%);\",\";data.SD_COLS(D%)\n\
         40 X%=data.SD_PRINT(D%)\n\
         50 F%=data.SD_FILTER(D%,1,\">\",\"40\")\n\
         60 X%=data.SD_PRINT(F%)\n\
         70 S%=data.SD_SORT(D%,0,1)\n\
         80 X%=data.SD_PRINT(S%)\n\
         90 PRINT data.SD_GET$(D%,0,0);\"/\";data.SD_GET(D%,1,1)\n\
         100 PRINT data.SD_SHAPE$(D%)\n\
         110 END\n",
        lib_path("sophiedata.bas"),
        csv.to_str().unwrap()
    );
    fs::write(&main, source).unwrap();
    let output = run_file_with_input(main.to_str().unwrap(), Vec::new()).unwrap();
    assert_eq!(
        output,
        "         4,3\n\
         name\tage\tcity\n\
         Ada\t36\tLondon\n\
         Bob\t41\tParis\n\
         Cid\t25\tRome\n\
         Dee\t52\tParis\n\
         name\tage\tcity\n\
         Bob\t41\tParis\n\
         Dee\t52\tParis\n\
         name\tage\tcity\n\
         Ada\t36\tLondon\n\
         Bob\t41\tParis\n\
         Cid\t25\tRome\n\
         Dee\t52\tParis\n\
         Ada/41\n\
         (4,3)\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn device_libraries_load_and_pure_helpers_run() {
    // i2c/mpu6050/ssd1306/storage load via USE; only their pure
    // (non-HW) helpers are exercised - the Rust port has no hardware
    // bridge backend yet, so HW calls evaluate to 0.
    let source = format!(
        "10 USE \"{}\" AS i2c\n\
         20 USE \"{}\" AS imu\n\
         30 USE \"{}\" AS oled\n\
         40 USE \"{}\" AS store\n\
         50 PRINT i2c.HEXVAL(65)\n\
         60 PRINT imu.MPU_HEXVAL(57)\n\
         70 oled.SSD_INITBUF()\n\
         80 oled.SSD_PIXEL(3,4,1)\n\
         90 PRINT \"OK\"\n\
         100 END\n",
        lib_path("i2c.bas"),
        lib_path("mpu6050.bas"),
        lib_path("ssd1306.bas"),
        lib_path("storage.bas")
    );
    let (dir, main) = temp_main(&source);
    let output = run_file_with_input(main.to_str().unwrap(), Vec::new()).unwrap();
    assert_eq!(output, "        10\n         9\nOK\n");
    fs::remove_dir_all(&dir).unwrap();
}
