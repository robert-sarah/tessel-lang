//! tessel-ir: Tessel's typed internal IR (Phase 1).
//!
//! Submodules:
//! - `ast`: language structures (kernels, schedules, expressions);
//! - `parser`: versioned S-expression .tir parser ("Parse valid .tir
//!   -> internal IR", "Parse invalid .tir -> clear error");
//! - `types`: scalar inference with the frontend's promotion rules;
//! - `emit`: canonical .tir emission (round-trip parse -> emit -> parse).

pub mod ast;
pub mod emit;
pub mod parser;
pub mod types;

pub use ast::*;
pub use parser::{parse_module, parse_sexp, TirError};
