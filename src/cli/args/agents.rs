//! CLI argument definitions for `cortex agents <subcommand>` (AO-064).

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentsCommand {
    List(AgentsListArgs),
    Show(AgentsShowArgs),
    Events(AgentsEventsArgs),
    Repositories(AgentsRepositoriesArgs),
    Status(AgentsStatusArgs),
    Watch(AgentsWatchArgs),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentsListArgs {
    pub repository_id: Option<i64>,
    pub worktree_id: Option<i64>,
    pub branch: Option<String>,
    pub statuses: Vec<String>,
    pub tools: Vec<String>,
    pub host: Option<String>,
    pub query: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub active_only: bool,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentsShowArgs {
    pub run_key: String,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentsEventsArgs {
    pub run_key: String,
    pub kinds: Vec<String>,
    pub severity_min: Option<i64>,
    pub actor_key: Option<String>,
    pub trace_id: Option<String>,
    pub query: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub include_payload: bool,
    pub asc: bool,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub json: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentsRepositoriesArgs {
    pub host: Option<String>,
    pub query: Option<String>,
    pub active_runs_only: bool,
    pub include_removed: bool,
    pub since: Option<String>,
    pub until: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub json: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentsStatusArgs {
    pub json: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentsWatchArgs {
    pub after: Option<i64>,
    pub repository_id: Option<i64>,
    pub worktree_id: Option<i64>,
    pub run_key: Option<String>,
    pub json: bool,
}
