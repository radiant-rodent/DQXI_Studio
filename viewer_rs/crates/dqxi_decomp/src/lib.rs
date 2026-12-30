//! Readable C from the game's own machine code.
//!
//! - `program`: which functions there are (also those the list of the project misses) and who calls whom
//! - `worker`: Ghidra's decompiler core in a process of its own, so that a crash or an endless loop stays there
//! - `store`: what was decompiled once, in one file
//! - `engine`: decompiles on demand in the background, and everything at once when asked to
//! - `readable`: names, fields, globals and comments on top of the decompiler's text

pub mod align;
pub mod engine;
pub mod names;
pub use dqxi_formats::program;
pub mod project;
pub mod readable;
pub mod store;
pub mod token;
pub mod worker;
