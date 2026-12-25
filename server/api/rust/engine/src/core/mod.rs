//! The API platform logic with no database (core/ in Go, #803): collections as
//! files, Postman and curl import and export, the design editor's operations, version
//! bumps, docs and mock answers. Lint and change detection stay in Go (see #802).

pub mod curl;
pub mod files;
pub mod import;
pub mod left_out;
pub mod model;
mod operations;
pub mod postman;
pub mod spec_merge;
pub mod yaml;
pub(crate) mod yaml_size;

pub use self::operations::*;
