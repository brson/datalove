//! Worldfile generator for datalove-datafun.
//!
//! Generates worldfiles that fully typecheck, containing multiple modules
//! with type aliases, functions, control flow, and cross-module imports.

mod config;
mod context;
mod gen_type;
mod gen_expr;
mod gen_stmt;
mod gen_function;
mod gen_const;
mod gen_enum;
mod gen_generic;
mod gen_module;
mod gen_script;
mod pretty;
mod std_lib;
mod worldfile;
mod moves;

pub use config::{Feature, WorldGenConfig};
pub use moves::moves_script;
pub use datalove_datalit::Database;
pub use worldfile::{GenSession, GenUnit, gen_session_seeded, gen_session_with, gen_worldfile_seeded, gen_worldfile_with};
