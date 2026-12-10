//! Platform boundary for console and file I/O.
//!
//! The language core (lexer/parser/AST/values) is `no_std` + alloc only.
//! Hosted execution implements these traits with `std` in the runtime; the
//! native ARM compiler maps them to Linux syscalls today, and baremetal
//! targets will map them to UART/storage drivers later.

use alloc::string::String;

/// Line-oriented console input and byte-oriented output.
pub trait ConsoleIO {
    fn write(&mut self, bytes: &[u8]);
    /// Returns the next input line without its terminator, or `None` at EOF.
    fn read_line(&mut self) -> Option<String>;
    /// Reads one character (blocking; for `GET$`/`GET`). Line-based
    /// consoles synthesize a character stream of lines each followed
    /// by a newline. `None` at EOF.
    fn read_char(&mut self) -> Option<char> {
        None
    }
    /// Reads one character if immediately available (for `INKEY$`).
    fn poll_char(&mut self) -> Option<char> {
        None
    }
    /// Consumes the console and returns any output it buffered.
    /// Rendering consoles (framebuffer, UART) return an empty string:
    /// their output has already gone to the device.
    fn into_output(self) -> String
    where
        Self: Sized,
    {
        String::new()
    }
    /// Drains output buffered since the last call (REPL sessions).
    /// Direct-to-device consoles return an empty string.
    fn take_output(&mut self) -> String {
        String::new()
    }
}

/// Why a file operation failed: unknown/wrong-mode handle vs. I/O error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    BadHandle,
    Io,
    AccessDenied,
}

/// File access by platform-assigned handle ids (sequential from 1,
/// never reused, mirroring hosted `OPENIN`/`OPENOUT` channel numbering).
pub trait FileIO {
    fn open_read(&mut self, path: &str) -> Option<u32>;
    fn open_write(&mut self, path: &str) -> Option<u32>;
    fn open_update(&mut self, path: &str) -> Option<u32>;
    fn write(&mut self, handle: u32, bytes: &[u8]) -> Result<(), FileError>;
    /// Returns the next line including any terminator, or `Ok(None)` at EOF.
    fn read_line(&mut self, handle: u32) -> Result<Option<String>, FileError>;
    /// Whether the handle is positioned at end-of-file (for `EOF#`).
    fn is_eof(&mut self, _handle: u32) -> bool {
        false
    }
    /// Current file position (`PTR#`).
    fn tell(&mut self, _handle: u32) -> Result<i64, FileError> {
        Err(FileError::BadHandle)
    }
    /// Seek to an absolute position (`PTR#chan = pos`).
    fn seek(&mut self, _handle: u32, _pos: i64) -> Result<(), FileError> {
        Err(FileError::BadHandle)
    }
    /// Read one byte (`BGET#`); `None` at end of file.
    fn read_byte(&mut self, _handle: u32) -> Result<Option<u8>, FileError> {
        Err(FileError::BadHandle)
    }
    /// Write one byte (`BPUT#`).
    fn write_byte(&mut self, _handle: u32, _byte: u8) -> Result<(), FileError> {
        Err(FileError::BadHandle)
    }
    /// Total file length in bytes (`EXT#`).
    fn file_len(&mut self, _handle: u32) -> Result<i64, FileError> {
        Err(FileError::BadHandle)
    }
    /// Closes a handle; returns whether it was open.
    fn close(&mut self, handle: u32) -> bool;
    fn close_all(&mut self);
}
