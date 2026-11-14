//! What is wrong with a component file.

use std::fmt;

/// An error in a component file, with the line it is on.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentError {
    /// The file, as it was found: its path, or its name for a component shipped with
    /// SimF.
    pub file: String,
    /// The line (from 1) where the problem is; 0 when it is not in a line (the file
    /// could not be read).
    pub line: usize,
    /// What is wrong, naming the key.
    pub message: String,
}

impl fmt::Display for ComponentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            0 => write!(f, "{}: {}", self.file, self.message),
            line => write!(f, "{} line {line}: {}", self.file, self.message),
        }
    }
}

impl std::error::Error for ComponentError {}
