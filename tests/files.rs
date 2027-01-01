// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use std::collections::HashMap;
#[cfg(feature = "std")]
use std::fs;
#[cfg(feature = "std")]
use std::time::{SystemTime, UNIX_EPOCH};

use sophie_basic::platform::{FileError, FileIO};
#[cfg(feature = "std")]
use sophie_basic::run_source;

#[cfg(feature = "std")]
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

#[cfg(feature = "std")]
#[test]
fn failed_open_burns_channel_id() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("sophie_rust_burn_{stamp}.txt"));
    let path_text = path.to_string_lossy().replace('\\', "\\\\");
    let missing = std::env::temp_dir()
        .join(format!("sophie_rust_missing_{stamp}.txt"))
        .to_string_lossy()
        .replace('\\', "\\\\");
    let source = format!(
        "10 ON ERROR GOTO 100\n20 F=OPENIN(\"{missing}\")\n30 END\n100 G=OPENOUT(\"{path_text}\")\n110 PRINT G\n120 CLOSE#G\n130 END\n"
    );
    let output = run_source(&source, Vec::new()).unwrap();
    assert_eq!(output, "         2\n");
    fs::remove_file(&path).unwrap();
}

#[test]
fn platform_fileio_in_memory_round_trip() {
    #[derive(Default)]
    struct MemFiles {
        store: HashMap<String, Vec<u8>>,
        open: HashMap<u32, (String, usize)>,
        next: u32,
    }
    impl MemFiles {
        fn take_id(&mut self) -> u32 {
            let id = self.next;
            self.next += 1;
            id
        }
    }
    impl FileIO for MemFiles {
        fn open_read(&mut self, path: &str) -> Option<u32> {
            let id = self.take_id();
            self.store.get(path)?;
            self.open.insert(id, (path.to_string(), 0));
            Some(id)
        }
        fn open_write(&mut self, path: &str) -> Option<u32> {
            let id = self.take_id();
            self.store.insert(path.to_string(), Vec::new());
            self.open.insert(id, (path.to_string(), 0));
            Some(id)
        }
        fn open_update(&mut self, path: &str) -> Option<u32> {
            let id = self.take_id();
            self.store.entry(path.to_string()).or_default();
            self.open.insert(id, (path.to_string(), 0));
            Some(id)
        }
        fn write(&mut self, handle: u32, bytes: &[u8]) -> Result<(), FileError> {
            let (path, _) = self
                .open
                .get(&handle)
                .cloned()
                .ok_or(FileError::BadHandle)?;
            self.store.get_mut(&path).unwrap().extend_from_slice(bytes);
            Ok(())
        }
        fn read_line(&mut self, handle: u32) -> Result<Option<String>, FileError> {
            let (path, pos) = self.open.get_mut(&handle).ok_or(FileError::BadHandle)?;
            let data = self.store.get(path).cloned().unwrap_or_default();
            if *pos >= data.len() {
                return Ok(None);
            }
            let rest = &data[*pos..];
            let end = rest
                .iter()
                .position(|b| *b == b'\n')
                .map_or(data.len(), |i| *pos + i + 1);
            let line = String::from_utf8_lossy(&data[*pos..end]).into_owned();
            *pos = end;
            Ok(Some(line))
        }
        fn close(&mut self, handle: u32) -> bool {
            self.open.remove(&handle).is_some()
        }
        fn close_all(&mut self) {
            self.open.clear();
        }
    }

    let mut files = MemFiles {
        next: 1,
        ..Default::default()
    };
    let write_id = files.open_write("mem.txt").unwrap();
    assert_eq!(write_id, 1);
    files.write(write_id, b"a,b\n").unwrap();
    assert!(matches!(files.write(99, b"x"), Err(FileError::BadHandle)));
    assert!(files.close(write_id));
    assert!(!files.close(write_id));
    let read_id = files.open_read("mem.txt").unwrap();
    assert_eq!(read_id, 2);
    assert_eq!(files.read_line(read_id).unwrap(), Some("a,b\n".to_string()));
    assert_eq!(files.read_line(read_id).unwrap(), None);
    files.close_all();
    assert!(!files.close(read_id));
}
