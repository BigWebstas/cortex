//! Shared metadata types for the authoritative MCP action registry.

use super::action_flags::{Defaults, FlagSpec};

/// The scope required to invoke a given action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    /// Read-only query. Requires `cortex:read`.
    Read,
    /// State-mutating or outbound-notification operation. Requires
    /// `cortex:admin`.
    Admin,
    /// Informational action — auth context required when policy is `Mounted`,
    /// but no scope gate. Currently only `help`.
    InfoOnly,
}

/// Expected relative cost for agent planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cost {
    /// Lightweight metadata or indexed query; safe as a first-pass action.
    Cheap,
    /// Bounded but may scan/aggregate more data; use after narrowing scope.
    Moderate,
    /// Broad scan, baseline comparison, or host-level diagnostic; use only
    /// when a cheap/moderate pass leaves a concrete question.
    Expensive,
    /// State-changing operation.
    Write,
}

impl Cost {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Cheap => "cheap",
            Self::Moderate => "moderate",
            Self::Expensive => "expensive",
            Self::Write => "write",
        }
    }
}

/// Executable handler bound to an action registry row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionHandler {
    SearchLogs,
    FilterLogs,
    TailLogs,
    GetErrors,
    ListHosts,
    HomelabMap,
    HostState,
    FleetState,
    CorrelateEvents,
    CorrelateState,
    GetStats,
    GetStatus,
    ListApps,
    ListSessions,
    RenderedSessionPage,
    SearchSessions,
    SessionInvestigate,
    EvidenceScope,
    AgentRuns,
    AgentRun,
    AgentRunEvents,
    RepositoryRuns,
    AgentObservatoryStatus,
    SearchAbuse,
    AbuseIncidents,
    AbuseInvestigate,
    AiCorrelate,
    TopicCorrelate,
    UsageBlocks,
    ProjectContext,
    ListAiTools,
    ListAiProjects,
    ListSourceIps,
    Timeline,
    Patterns,
    Context,
    GetLog,
    IngestRate,
    SilentHosts,
    ClockSkew,
    Anomalies,
    Compare,
    ComposeStatus,
    ComposeDoctor,
    UnaddressedErrors,
    AckError,
    UnackError,
    NotificationsRecent,
    FileTails,
    NotificationsTest,
    LlmInvocations,
    SimilarIncidents,
    RecurringErrorComparison,
    IncidentContext,
    Graph,
    ArtifactEvidence,
    ArtifactEvidenceRecord,
    SkillEvents,
    SkillIncidents,
    SkillInvestigate,
    McpEvents,
    McpIncidents,
    McpInvestigate,
    HookEvents,
    HookIncidents,
    HookInvestigate,
    Help,
}

/// Machine-readable input contract for an MCP action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionInputContract {
    /// The action still relies on the shared flat schema and runtime parsing.
    LegacyFlat,
    /// The action advertises an exact allowed/required field set.
    Exact {
        /// Allowed fields other than the always-present `action` discriminator.
        allowed: &'static [&'static str],
        /// Required fields other than the always-required `action` discriminator.
        required: &'static [&'static str],
    },
}

/// Metadata for a single MCP action.
#[derive(Debug)]
pub(super) struct ActionSpec {
    /// Action name as passed in the `action` field of the MCP request.
    pub name: &'static str,
    /// Required scope (or `InfoOnly` for auth-but-no-scope actions).
    pub scope: Scope,
    /// Short human-readable description for schemas, prompts, and help text.
    pub description: &'static str,
    /// Relative cost for agent/tool planning.
    pub cost: Cost,
    /// Registry-owned executable handler for this action.
    pub handler: ActionHandler,
    /// Machine-readable public input contract used to generate JSON Schema.
    pub input_contract: ActionInputContract,
    /// CLI flags for this action (canonical names). Drives completion + help.
    pub flags: &'static [FlagSpec],
    /// Copy-paste example invocations.
    pub examples: &'static [&'static str],
    /// Canonical flag a bare positional argument binds to (`None` = the action
    /// takes no positional). E.g. `tail devhost` binds the positional to
    /// `--host`.
    pub positional: Option<&'static str>,
    /// Zero-flag defaults applied when the user omits `--limit` / `--since`.
    pub defaults: Defaults,
}
