#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod ast;
pub mod cpu;
pub mod error;
pub mod framebuffer;
pub mod lexer;
pub mod parser;
pub mod platform;
pub mod runtime;
pub mod value;

#[cfg(feature = "std")]
pub mod arm;
#[cfg(feature = "std")]
pub mod library;

pub use error::{BasicError, Result};
pub use parser::{parse_program, Program};
#[cfg(feature = "std")]
pub use runtime::{run_file, run_file_capturing, run_file_with_input};
pub use runtime::{run_program, run_source};
pub use value::Value;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
