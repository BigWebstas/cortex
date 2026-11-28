//! Mode-agnostic dispatch for `cortex agents <subcommand>` (AO-064).

use std::io::{self, Write};

use anyhow::Result;
use cortex::agent_observatory::stream::StreamHub;
use cortex::app::agent_observatory_detail::RunDetail;
use cortex::app::agent_observatory_ops::ObservatoryStatusResponse;
use cortex::app::{AgentEventQuery, AgentRunQuery, RepositoryQuery};

use super::http_or_cancel;
use crate::cli::args::{
    AgentsCommand, AgentsEventsArgs, AgentsListArgs, AgentsRepositoriesArgs, AgentsShowArgs,
    AgentsStatusArgs,
};
use crate::cli::output::agents::{
    AgentsEventsPage, AgentsRepositoriesPage, AgentsRunsPage, format_events_table,
    format_repositories_table, format_run_detail, format_runs_table, format_status,
};
use crate::cli::run::CliMode;

pub(crate) async fn run_agents(mode: &CliMode, command: AgentsCommand) -> Result<()> {
    match command {
        AgentsCommand::List(args) => {
            let json = args.json;
            let page = fetch_agents_list(mode, args).await?;
            write_rendered(&mut io::stdout(), &page, json, format_runs_table)
        }
        AgentsCommand::Show(args) => {
            let json = args.json;
            let detail = fetch_agents_show(mode, args).await?;
            write_rendered(&mut io::stdout(), &detail, json, format_run_detail)
        }
        AgentsCommand::Events(args) => {
            let json = args.json;
            let page = fetch_agents_events(mode, args).await?;
            write_rendered(&mut io::stdout(), &page, json, format_events_table)
        }
        AgentsCommand::Repositories(args) => {
            let json = args.json;
            let page = fetch_agents_repositories(mode, args).await?;
            write_rendered(&mut io::stdout(), &page, json, format_repositories_table)
        }
        AgentsCommand::Status(args) => {
            let json = args.json;
            let status = fetch_agents_status(mode, args).await?;
            write_rendered(&mut io::stdout(), &status, json, format_status)
        }
        AgentsCommand::Watch(args) => super::agents_watch::run_agents_watch(mode, args).await,
    }
}

fn write_rendered<T: serde::Serialize, W: Write>(
    out: &mut W,
    value: &T,
    json: bool,
    table: impl FnOnce(&T) -> String,
) -> Result<()> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(value)?)?;
    } else {
        write!(out, "{}", table(value))?;
    }
    out.flush()?;
    Ok(())
}

pub(crate) async fn fetch_agents_list(
    mode: &CliMode,
    args: AgentsListArgs,
) -> Result<AgentsRunsPage> {
    match mode {
        CliMode::Local(service) => {
            let page = service
                .observatory_runs(
                    AgentRunQuery {
                        repository_id: args.repository_id,
                        worktree_id: args.worktree_id,
                        branch: args.branch,
                        statuses: args.statuses,
                        tools: args.tools,
                        host: args.host,
                        query: args.query,
                        since: args.since,
                        until: args.until,
                        active_only: args.active_only,
                        ..Default::default()
                    },
                    args.cursor,
                    args.limit.unwrap_or(50),
                )
                .await?;
            Ok(AgentsRunsPage {
                runs: page.items,
                pagination: page.pagination,
                as_of: page.as_of,
                stream_cursor: page.stream_cursor,
            })
        }
        CliMode::Http(client) => http_or_cancel(client.agents_list(&args)).await,
    }
}

pub(crate) async fn fetch_agents_show(mode: &CliMode, args: AgentsShowArgs) -> Result<RunDetail> {
    match mode {
        CliMode::Local(service) => Ok(service.observatory_run(args.run_key).await?),
        CliMode::Http(client) => http_or_cancel(client.agents_show(&args.run_key)).await,
    }
}

pub(crate) async fn fetch_agents_events(
    mode: &CliMode,
    args: AgentsEventsArgs,
) -> Result<AgentsEventsPage> {
    match mode {
        CliMode::Local(service) => {
            let run_key = args.run_key.clone();
            let page = service
                .observatory_events(
                    args.run_key,
                    AgentEventQuery {
                        kinds: args.kinds,
                        severity_min: args.severity_min,
                        actor_key: args.actor_key,
                        trace_id: args.trace_id,
                        query: args.query,
                        since: args.since,
                        until: args.until,
                        include_payload: args.include_payload,
                    },
                    args.cursor,
                    args.limit.unwrap_or(100),
                    args.asc,
                )
                .await?;
            Ok(AgentsEventsPage {
                run_key,
                events: page.items,
                pagination: page.pagination,
                as_of: page.as_of,
                stream_cursor: page.stream_cursor,
            })
        }
        CliMode::Http(client) => http_or_cancel(client.agents_events(&args)).await,
    }
}

pub(crate) async fn fetch_agents_repositories(
    mode: &CliMode,
    args: AgentsRepositoriesArgs,
) -> Result<AgentsRepositoriesPage> {
    match mode {
        CliMode::Local(service) => {
            let page = service
                .observatory_repositories(
                    RepositoryQuery {
                        host: args.host,
                        query: args.query,
                        active_runs_only: args.active_runs_only,
                        include_removed: args.include_removed,
                        since: args.since,
                        until: args.until,
                    },
                    args.cursor,
                    args.limit.unwrap_or(50),
                )
                .await?;
            Ok(AgentsRepositoriesPage {
                repositories: page.items,
                pagination: page.pagination,
                as_of: page.as_of,
                stream_cursor: page.stream_cursor,
            })
        }
        CliMode::Http(client) => http_or_cancel(client.agents_repositories(&args)).await,
    }
}

pub(crate) async fn fetch_agents_status(
    mode: &CliMode,
    _args: AgentsStatusArgs,
) -> Result<ObservatoryStatusResponse> {
    match mode {
        CliMode::Local(service) => {
            let config = service.observatory_config();
            let stream = StreamHub::new(&config.stream).status();
            Ok(service.observatory_status(config, stream).await?)
        }
        CliMode::Http(client) => http_or_cancel(client.agents_status()).await,
    }
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
