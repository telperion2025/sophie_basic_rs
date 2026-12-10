#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod ast;
pub mod error;
pub mod lexer;
pub mod parser;
pub mod platform;
pub mod value;

#[cfg(feature = "std")]
pub mod arm;
#[cfg(feature = "std")]
pub mod library;
#[cfg(feature = "std")]
pub mod runtime;

pub use error::{BasicError, Result};
pub use parser::{parse_program, Program};
#[cfg(feature = "std")]
pub use runtime::{run_file, run_file_with_input, run_program, run_source};
pub use value::Value;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
