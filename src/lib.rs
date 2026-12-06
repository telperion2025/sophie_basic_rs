pub mod arm;
pub mod ast;
pub mod error;
pub mod lexer;
pub mod library;
pub mod parser;
pub mod runtime;
pub mod value;

pub use error::{BasicError, Result};
pub use parser::{parse_program, Program};
pub use runtime::{run_file, run_file_with_input, run_program, run_source};
pub use value::Value;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
