/// In a private module, but the crate root re-exports it.
#[derive(Clone, Debug)]
pub struct Exported {
    pub n: i64,
}

/// In a private module and not re-exported: not part of the crate's API.
#[derive(Clone, Debug)]
pub struct Unreachable {
    pub n: i64,
}
