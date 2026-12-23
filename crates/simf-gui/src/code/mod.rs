//! The code editor: the source files of the circuit's programs, open in the window.
//!
//! What works on text alone (reading and writing a file unchanged, colouring, finding,
//! indenting, undo) knows nothing of the window and is tested without one; `view` draws
//! a file, and `app/code_pane.rs` puts it in the window. Positions in a text are byte
//! offsets everywhere but in `view`, where egui counts characters.

pub mod clangd;
pub mod complete;
pub mod edit;
pub mod file;
pub mod find;
pub mod highlight;
pub mod history;
pub mod include;
pub mod lsp;
pub mod new_program;
pub mod rust_analyzer;
pub mod view;
