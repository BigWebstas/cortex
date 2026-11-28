//! CLI argument definitions for `cortex ingest filetail`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileTailCommand {
    List(FileTailListArgs),
    Status(FileTailListArgs),
    Add(FileTailAddArgs),
    Remove(FileTailIdArgs),
    Enable(FileTailIdArgs),
    Disable(FileTailIdArgs),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileTailListArgs {
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileTailIdArgs {
    pub id: String,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileTailAddArgs {
    pub id: Option<String>,
    pub path: String,
    pub tag: Option<String>,
    pub host: Option<String>,
    pub facility: Option<String>,
    pub severity: Option<String>,
    pub start_at_end: bool,
    pub json: bool,
}
