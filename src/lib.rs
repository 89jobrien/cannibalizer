//! cnbl library crate — exposes internal modules so integration tests
//! (tests/conformance_classifier.rs) and the fuzz targets can drive the
//! classifier directly. The `cnbl` binary in main.rs consumes this lib;
//! lib+bin is the workspace-standard structure.

pub mod classifier;
pub mod cli;
pub mod cmd;
pub mod ecosystem;
pub mod model;
pub mod scanner;
