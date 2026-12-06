use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sophie_basic::run_source;

#[test]
fn file_channels_round_trip() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("sophie_rust_file_{stamp}.txt"));
    let path_text = path.to_string_lossy().replace('\\', "\\\\");
    let source = format!(
        "10 F=OPENOUT(\"{path}\")\n20 PRINT#F,\"alpha,\";42\n30 CLOSE#F\n40 G=OPENIN(\"{path}\")\n50 INPUT#G,A$,N\n60 CLOSE#G\n70 PRINT A$;N\n",
        path = path_text
    );
    let output = run_source(&source, Vec::new()).unwrap();
    assert_eq!(output, "alpha42\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), "alpha,42\n");
    fs::remove_file(&path).unwrap();
}
