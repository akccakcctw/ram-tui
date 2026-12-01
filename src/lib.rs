//! ram-tui：依 app 分組看 RAM 用量、標出可釋放的行程，並在終端機上處理（macOS、Linux）。

pub mod config;
pub mod detect;
pub mod format;
pub mod guard;
pub mod json;
pub mod model;
pub mod parse;
pub mod procfs;
pub mod search;
pub mod transcript;
pub mod types;
pub mod agent;
pub mod system;
pub mod ui;
