//! Editor features for Assay, independent of the LSP: hover, completion,
//! go-to-definition, references, rename, semantic tokens and document symbols. Quick fixes
//! are the `fixes` of each diagnostic (`assay_check::diagnostics`).

pub mod completion;
pub mod context;
pub mod hover;
pub mod refs;
pub mod semantic;
pub mod symbols;

pub use assay_check::{Analysis, FileId, Project, Workspace};
