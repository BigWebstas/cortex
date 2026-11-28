//! Parser for `cortex agents <list|show|events|repositories|status|watch>` (AO-064).

use std::str::FromStr;

use anyhow::{Result, anyhow, bail};
use cortex::app::{AgentEventKind, RunStatus};

use super::super::args::{
    AgentsCommand, AgentsEventsArgs, AgentsListArgs, AgentsRepositoriesArgs, AgentsShowArgs,
    AgentsStatusArgs, AgentsWatchArgs, CliCommand,
};
use super::super::{FlagCursor, norm_time, parse_i64_flag, suggest};

pub(crate) fn parse_agents(args: &[String]) -> Result<CliCommand> {
    let expected = cortex::surfaces::cli_children("agents");
    let (subcommand, rest) = args
        .split_first()
        .ok_or_else(|| anyhow!("agents requires a subcommand: {}", expected.join(", ")))?;
    match subcommand.as_str() {
        "list" => Ok(CliCommand::Agents(AgentsCommand::List(parse_list(rest)?))),
        "show" => Ok(CliCommand::Agents(AgentsCommand::Show(parse_show(rest)?))),
        "events" => Ok(CliCommand::Agents(AgentsCommand::Events(parse_events(
            rest,
        )?))),
        "repositories" => Ok(CliCommand::Agents(AgentsCommand::Repositories(
            parse_repositories(rest)?,
        ))),
        "status" => Ok(CliCommand::Agents(AgentsCommand::Status(parse_status(
            rest,
        )?))),
        "watch" => Ok(CliCommand::Agents(AgentsCommand::Watch(parse_watch(rest)?))),
        _ => bail!(
            "{}",
            suggest::unknown_command("agents subcommand", subcommand, expected)
        ),
    }
}

fn parse_positive_id(flag: &str, raw: String) -> Result<i64> {
    let id = parse_i64_flag(flag, raw)?;
    if id <= 0 {
        bail!("{flag} must be a positive integer");
    }
    Ok(id)
}

fn parse_positive_limit(raw: String, max_limit: usize) -> Result<usize> {
    let value: usize = raw
        .parse()
        .map_err(|_| anyhow!("--limit must be a positive integer, got '{raw}'"))?;
    if value == 0 || value > max_limit {
        bail!("--limit must be between 1 and {max_limit}, got {value}");
    }
    Ok(value)
}

fn parse_list(args: &[String]) -> Result<AgentsListArgs> {
    let mut parsed = AgentsListArgs::default();
    let mut flags = FlagCursor::new(args);
    while let Some(arg) = flags.next() {
        if arg == "--json" {
            parsed.json = true;
        } else if arg == "--active-only" {
            parsed.active_only = true;
        } else if let Some(v) = flags.match_value(&arg, "--repository-id")? {
            parsed.repository_id = Some(parse_positive_id("--repository-id", v)?);
        } else if let Some(v) = flags.match_value(&arg, "--worktree-id")? {
            parsed.worktree_id = Some(parse_positive_id("--worktree-id", v)?);
        } else if let Some(v) = flags.match_value(&arg, "--branch")? {
            parsed.branch = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--status")? {
            RunStatus::from_str(&v).map_err(|_| anyhow!("invalid --status value: '{v}'"))?;
            parsed.statuses.push(v);
        } else if let Some(v) = flags.match_value(&arg, "--tool")? {
            parsed.tools.push(v);
        } else if let Some(v) = flags.match_value(&arg, "--host")? {
            parsed.host = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--query")? {
            parsed.query = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--since")? {
            parsed.since = Some(norm_time(v)?);
        } else if let Some(v) = flags.match_value(&arg, "--until")? {
            parsed.until = Some(norm_time(v)?);
        } else if let Some(v) = flags.match_value(&arg, "--cursor")? {
            parsed.cursor = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--limit")? {
            parsed.limit = Some(parse_positive_limit(v, 200)?);
        } else {
            bail!("unknown agents list option: {arg}");
        }
    }
    Ok(parsed)
}

fn parse_show(args: &[String]) -> Result<AgentsShowArgs> {
    let mut run_key: Option<String> = None;
    let mut json = false;
    let mut flags = FlagCursor::new(args);
    while let Some(arg) = flags.next() {
        if arg == "--json" {
            json = true;
        } else if let Some(v) = flags.match_value(&arg, "--run-key")? {
            if run_key.replace(v).is_some() {
                bail!("duplicate RUN_KEY provided to agents show");
            }
        } else if arg.starts_with('-') {
            bail!("unknown agents show option: {arg}");
        } else if run_key.replace(arg).is_some() {
            bail!("agents show accepts only one RUN_KEY argument");
        }
    }
    let run_key = run_key
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("agents show requires RUN_KEY"))?;
    Ok(AgentsShowArgs { run_key, json })
}

fn parse_events(args: &[String]) -> Result<AgentsEventsArgs> {
    let mut run_key: Option<String> = None;
    let mut kinds = Vec::new();
    let mut severity_min = None;
    let mut actor_key = None;
    let mut trace_id = None;
    let mut query = None;
    let mut since = None;
    let mut until = None;
    let mut include_payload = false;
    let mut asc = false;
    let mut cursor = None;
    let mut limit = None;
    let mut json = false;

    let mut flags = FlagCursor::new(args);
    while let Some(arg) = flags.next() {
        if arg == "--json" {
            json = true;
        } else if arg == "--include-payload" {
            include_payload = true;
        } else if let Some(v) = flags.match_value(&arg, "--run-key")? {
            if run_key.replace(v).is_some() {
                bail!("duplicate RUN_KEY provided to agents events");
            }
        } else if let Some(v) = flags.match_value(&arg, "--kind")? {
            AgentEventKind::from_str(&v).map_err(|_| anyhow!("invalid --kind value: '{v}'"))?;
            kinds.push(v);
        } else if let Some(v) = flags.match_value(&arg, "--severity-min")? {
            let sev = parse_i64_flag("--severity-min", v)?;
            if !(0..=7).contains(&sev) {
                bail!("--severity-min must be between 0 and 7, got {sev}");
            }
            severity_min = Some(sev);
        } else if let Some(v) = flags.match_value(&arg, "--actor-key")? {
            actor_key = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--trace-id")? {
            trace_id = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--query")? {
            query = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--since")? {
            since = Some(norm_time(v)?);
        } else if let Some(v) = flags.match_value(&arg, "--until")? {
            until = Some(norm_time(v)?);
        } else if let Some(v) = flags.match_value(&arg, "--include")? {
            if v != "payload" {
                bail!("invalid --include value: '{v}'; expected 'payload'");
            }
            include_payload = true;
        } else if let Some(v) = flags.match_value(&arg, "--order")? {
            asc = match v.as_str() {
                "asc" => true,
                "desc" => false,
                _ => bail!("invalid --order value: '{v}'; expected 'asc' or 'desc'"),
            };
        } else if let Some(v) = flags.match_value(&arg, "--cursor")? {
            cursor = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--limit")? {
            limit = Some(parse_positive_limit(v, 500)?);
        } else if arg.starts_with('-') {
            bail!("unknown agents events option: {arg}");
        } else if run_key.replace(arg).is_some() {
            bail!("agents events accepts only one RUN_KEY argument");
        }
    }
    let run_key = run_key
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("agents events requires RUN_KEY"))?;
    Ok(AgentsEventsArgs {
        run_key,
        kinds,
        severity_min,
        actor_key,
        trace_id,
        query,
        since,
        until,
        include_payload,
        asc,
        cursor,
        limit,
        json,
    })
}

fn parse_repositories(args: &[String]) -> Result<AgentsRepositoriesArgs> {
    let mut parsed = AgentsRepositoriesArgs::default();
    let mut flags = FlagCursor::new(args);
    while let Some(arg) = flags.next() {
        if arg == "--json" {
            parsed.json = true;
        } else if arg == "--active-runs-only" {
            parsed.active_runs_only = true;
        } else if arg == "--include-removed" {
            parsed.include_removed = true;
        } else if let Some(v) = flags.match_value(&arg, "--host")? {
            parsed.host = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--query")? {
            parsed.query = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--since")? {
            parsed.since = Some(norm_time(v)?);
        } else if let Some(v) = flags.match_value(&arg, "--until")? {
            parsed.until = Some(norm_time(v)?);
        } else if let Some(v) = flags.match_value(&arg, "--cursor")? {
            parsed.cursor = Some(v);
        } else if let Some(v) = flags.match_value(&arg, "--limit")? {
            parsed.limit = Some(parse_positive_limit(v, 200)?);
        } else {
            bail!("unknown agents repositories option: {arg}");
        }
    }
    Ok(parsed)
}

fn parse_status(args: &[String]) -> Result<AgentsStatusArgs> {
    let mut parsed = AgentsStatusArgs::default();
    let mut flags = FlagCursor::new(args);
    while let Some(arg) = flags.next() {
        if arg == "--json" {
            parsed.json = true;
        } else {
            bail!("unknown agents status option: {arg}");
        }
    }
    Ok(parsed)
}

fn parse_watch(args: &[String]) -> Result<AgentsWatchArgs> {
    let mut parsed = AgentsWatchArgs::default();
    let mut flags = FlagCursor::new(args);
    while let Some(arg) = flags.next() {
        if arg == "--json" {
            parsed.json = true;
        } else if let Some(v) = flags.match_value(&arg, "--after")? {
            let after = parse_i64_flag("--after", v)?;
            if after < 0 {
                bail!("--after must be a non-negative integer");
            }
            parsed.after = Some(after);
        } else if let Some(v) = flags.match_value(&arg, "--repository-id")? {
            parsed.repository_id = Some(parse_positive_id("--repository-id", v)?);
        } else if let Some(v) = flags.match_value(&arg, "--worktree-id")? {
            parsed.worktree_id = Some(parse_positive_id("--worktree-id", v)?);
        } else if let Some(v) = flags.match_value(&arg, "--run-key")? {
            if v.is_empty() {
                bail!("--run-key must not be empty");
            }
            parsed.run_key = Some(v);
        } else {
            bail!("unknown agents watch option: {arg}");
        }
    }
    Ok(parsed)
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
