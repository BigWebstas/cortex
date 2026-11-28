use url::Url;

use super::*;
use crate::cli::http_client::agents::{
    build_encoded_url, events_query_pairs, list_query_pairs, repositories_query_pairs,
    watch_query_pairs,
};

fn v(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn parses_all_six_agents_subcommands_and_filters() {
    let list = parse_agents(&v(&[
        "list",
        "--repository-id",
        "7",
        "--worktree-id",
        "12",
        "--branch",
        "feat/ao-064",
        "--status",
        "active",
        "--status",
        "waiting",
        "--tool",
        "claude",
        "--tool",
        "codex",
        "--host",
        "devhost",
        "--query",
        "hello world",
        "--since",
        "2026-08-21T10:00:00Z",
        "--until",
        "2026-08-21T12:00:00Z",
        "--active-only",
        "--cursor",
        "cur+1/2=",
        "--limit",
        "25",
        "--json",
    ]))
    .unwrap();
    let CliCommand::Agents(AgentsCommand::List(list)) = list else {
        panic!("expected AgentsCommand::List");
    };
    assert_eq!(list.repository_id, Some(7));
    assert_eq!(list.worktree_id, Some(12));
    assert_eq!(list.branch.as_deref(), Some("feat/ao-064"));
    assert_eq!(list.statuses, vec!["active", "waiting"]);
    assert_eq!(list.tools, vec!["claude", "codex"]);
    assert_eq!(list.host.as_deref(), Some("devhost"));
    assert_eq!(list.query.as_deref(), Some("hello world"));
    assert!(list.active_only);
    assert_eq!(list.limit, Some(25));
    assert!(list.json);

    let show = parse_agents(&v(&["show", "claude:devhost:sess/1", "--json"])).unwrap();
    assert_eq!(
        show,
        CliCommand::Agents(AgentsCommand::Show(AgentsShowArgs {
            run_key: "claude:devhost:sess/1".into(),
            json: true,
        }))
    );

    let events = parse_agents(&v(&[
        "events",
        "claude:devhost:sess/1",
        "--kind",
        "command",
        "--kind",
        "transcript",
        "--severity-min",
        "4",
        "--actor-key",
        "actor:1",
        "--trace-id",
        "0123456789abcdef0123456789abcdef",
        "--include-payload",
        "--order",
        "asc",
        "--limit",
        "100",
        "--json",
    ]))
    .unwrap();
    let CliCommand::Agents(AgentsCommand::Events(events)) = events else {
        panic!("expected AgentsCommand::Events");
    };
    assert_eq!(events.run_key, "claude:devhost:sess/1");
    assert_eq!(events.kinds, vec!["command", "transcript"]);
    assert_eq!(events.severity_min, Some(4));
    assert!(events.include_payload);
    assert!(events.asc);
    assert_eq!(events.limit, Some(100));
    assert!(events.json);

    let repos = parse_agents(&v(&[
        "repositories",
        "--host",
        "devhost",
        "--active-runs-only",
        "--include-removed",
        "--limit",
        "10",
        "--json",
    ]))
    .unwrap();
    let CliCommand::Agents(AgentsCommand::Repositories(repos)) = repos else {
        panic!("expected AgentsCommand::Repositories");
    };
    assert_eq!(repos.host.as_deref(), Some("devhost"));
    assert!(repos.active_runs_only);
    assert!(repos.include_removed);
    assert_eq!(repos.limit, Some(10));
    assert!(repos.json);

    let status = parse_agents(&v(&["status", "--json"])).unwrap();
    assert_eq!(
        status,
        CliCommand::Agents(AgentsCommand::Status(AgentsStatusArgs { json: true }))
    );

    let watch = parse_agents(&v(&[
        "watch",
        "--after",
        "42",
        "--repository-id",
        "7",
        "--worktree-id",
        "12",
        "--run-key",
        "claude:devhost:sess/1",
        "--json",
    ]))
    .unwrap();
    assert_eq!(
        watch,
        CliCommand::Agents(AgentsCommand::Watch(AgentsWatchArgs {
            after: Some(42),
            repository_id: Some(7),
            worktree_id: Some(12),
            run_key: Some("claude:devhost:sess/1".into()),
            json: true,
        }))
    );
}

#[test]
fn rejects_missing_unknown_and_invalid_agents_arguments() {
    for bad in [
        v(&[]),
        v(&["bogus"]),
        v(&["list", "--status", "not_a_status"]),
        v(&["list", "--limit", "0"]),
        v(&["list", "--limit", "201"]),
        v(&["list", "--repository-id", "0"]),
        v(&["list", "--unknown-flag"]),
        v(&["show"]),
        v(&["show", "rk-1", "rk-2"]),
        v(&["events"]),
        v(&["events", "rk-1", "--kind", "not_a_kind"]),
        v(&["events", "rk-1", "--order", "sideways"]),
        v(&["events", "rk-1", "--include", "all"]),
        v(&["events", "rk-1", "--severity-min", "8"]),
        v(&["events", "rk-1", "--limit", "501"]),
        v(&["repositories", "--limit", "0"]),
        v(&["status", "--bogus"]),
        v(&["watch", "--after", "-1"]),
        v(&["watch", "--repository-id", "-5"]),
        v(&["watch", "--run-key", ""]),
    ] {
        assert!(
            parse_agents(&bad).is_err(),
            "expected parse error for {:?}",
            bad
        );
    }
}

#[test]
fn url_encoding_escapes_run_keys_and_query_filters_safely() {
    let base = Url::parse("http://127.0.0.1:3100/").unwrap();
    let tricky_run_key = "claude:dev/host:sess 1%20✓";

    let show_url = build_encoded_url(&base, &["api", "agent-runs", tricky_run_key], &[]).unwrap();
    assert_eq!(
        show_url.as_str(),
        "http://127.0.0.1:3100/api/agent-runs/claude:dev%2Fhost:sess%201%2520%E2%9C%93"
    );

    let CliCommand::Agents(AgentsCommand::Events(ev_args)) = parse_agents(&v(&[
        "events",
        tricky_run_key,
        "--kind",
        "command",
        "--kind",
        "git_commit",
        "--query",
        "a&b=c",
        "--order",
        "asc",
        "--include-payload",
        "--limit",
        "20",
    ]))
    .unwrap() else {
        panic!("expected events");
    };
    let events_url = build_encoded_url(
        &base,
        &["api", "agent-runs", &ev_args.run_key, "events"],
        &events_query_pairs(&ev_args),
    )
    .unwrap();
    assert_eq!(
        events_url.path(),
        "/api/agent-runs/claude:dev%2Fhost:sess%201%2520%E2%9C%93/events"
    );
    assert_eq!(
        events_url.query(),
        Some("kind=command&kind=git_commit&query=a%26b%3Dc&include=payload&order=asc&limit=20")
    );

    let CliCommand::Agents(AgentsCommand::List(list_args)) = parse_agents(&v(&[
        "list",
        "--branch",
        "feat/a+b",
        "--status",
        "active",
        "--status",
        "idle",
        "--active-only",
    ]))
    .unwrap() else {
        panic!("expected list");
    };
    let list_url =
        build_encoded_url(&base, &["api", "agent-runs"], &list_query_pairs(&list_args)).unwrap();
    assert_eq!(
        list_url.query(),
        Some("branch=feat%2Fa%2Bb&status=active&status=idle&active_only=true")
    );

    let CliCommand::Agents(AgentsCommand::Repositories(repo_args)) = parse_agents(&v(&[
        "repositories",
        "--query",
        "my repo",
        "--active-runs-only",
    ]))
    .unwrap() else {
        panic!("expected repositories");
    };
    let repo_url = build_encoded_url(
        &base,
        &["api", "repositories"],
        &repositories_query_pairs(&repo_args),
    )
    .unwrap();
    assert_eq!(
        repo_url.query(),
        Some("query=my+repo&active_runs_only=true")
    );

    let CliCommand::Agents(AgentsCommand::Watch(watch_args)) =
        parse_agents(&v(&["watch", "--run-key", tricky_run_key])).unwrap()
    else {
        panic!("expected watch");
    };
    let watch_url = build_encoded_url(
        &base,
        &["api", "agent-runs", "stream"],
        &watch_query_pairs(&watch_args),
    )
    .unwrap();
    assert_eq!(
        watch_url.query(),
        Some("run_key=claude%3Adev%2Fhost%3Asess+1%2520%E2%9C%93")
    );
}
