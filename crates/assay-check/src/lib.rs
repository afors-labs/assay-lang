//! Semantic analysis, type/unit checking, diagnostics, vocabulary, and project management
//! for Assay. Shared by the IR lowering (`assay-ir`), graphs (`assay-graph`), and editor
//! features (`assay-ide`).

pub mod analysis;
pub mod binding;
pub mod diagnostics;
pub mod line_index;
pub mod lint_rules;
pub mod lints;
pub mod project;
pub mod suggest;
pub mod typeck;
pub mod views;
pub mod vocab;

pub use analysis::{Analysis, FileId};
pub use project::{Project, Workspace};
