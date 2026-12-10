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
    /// Consumes the console and returns any output it buffered.
    /// Rendering consoles (framebuffer, UART) return an empty string:
    /// their output has already gone to the device.
    fn into_output(self) -> String
    where
        Self: Sized,
    {
        String::new()
    }
}

/// Why a file operation failed: unknown/wrong-mode handle vs. I/O error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileError {
    BadHandle,
    Io,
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
    /// Closes a handle; returns whether it was open.
    fn close(&mut self, handle: u32) -> bool;
    fn close_all(&mut self);
}
