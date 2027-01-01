#![cfg_attr(not(feature = "std"), no_std)]
// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.

extern crate alloc;

pub mod ast;
pub mod cpu;
pub mod error;
pub mod font8x8;
pub mod framebuffer;
pub mod lexer;
pub mod parser;
pub mod platform;
pub mod runtime;
pub mod screen;
pub mod value;

#[cfg(feature = "std")]
pub mod arm;
#[cfg(feature = "std")]
pub mod library;
#[cfg(feature = "window")]
pub mod window;

pub use error::{BasicError, Result};
pub use parser::{parse_program, Program};
#[cfg(feature = "std")]
pub use runtime::{run_file, run_file_capturing, run_file_with_input};
pub use runtime::{run_program, run_source};
pub use value::Value;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
