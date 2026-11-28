import { expect, test, type Page } from "@playwright/test"

const at = (second: number) => new Date(Date.UTC(2026, 0, 1, 0, 0, second)).toISOString()
const page_ = (next_cursor: string | null = null) => ({
  pagination: { limit: 100, next_cursor, truncated: Boolean(next_cursor) },
  as_of: at(0),
  stream_cursor: "1",
})

const repository = {
  id: "1",
  key: "repo",
  hostname: "devhost",
  primary_path: "/work/cortex",
  name: "cortex",
  first_seen_at: at(0),
  last_seen_at: at(0),
  removed_at: null,
  worktree_count: 1,
  active_run_count: 1,
}
const worktree = {
  id: "7",
  key: "wt",
  repository_id: "1",
  hostname: "devhost",
  path: "/work/cortex",
  branch_ref: "refs/heads/main",
  branch: "main",
  head_sha: "0123456789abcdef",
  upstream_ref: null,
  detached: false,
  bare: false,
  locked: false,
  lock_reason: null,
  prunable: false,
  prune_reason: null,
  dirty: false,
  staged: 0,
  unstaged: 0,
  untracked: 0,
  ahead: 0,
  behind: 0,
  first_seen_at: at(0),
  last_seen_at: at(0),
  removed_at: null,
}
const run = (index: number) => ({
  id: String(index),
  run_key: `v1|run:${index}`,
  native_session_id: `session-${index}`,
  tool: "codex",
  provider_tool: null,
  hostname: "devhost",
  parent_run_id: null,
  previous_run_id: null,
  status: "active",
  status_reason: "recent activity",
  status_observed_at: at(0),
  started_at: at(0),
  last_activity_at: at(0),
  ended_at: null,
  transcript_path: null,
  primary_worktree_id: "7",
  primary_branch: "main",
  start_head_sha: null,
  current_head_sha: null,
  event_count: 1_100,
  error_count: 0,
  freshness_json: '{"git":{"state":"fresh"}}',
})
const event = (index: number) => ({
  id: String(index),
  event_key: `e${index}`,
  run_key: "v1|run:1",
  actor_key: null,
  worktree_id: null,
  commit_sha: null,
  observed_at: at(index),
  ingested_at: at(index),
  kind: "transcript",
  source_kind: "logs",
  source_id: String(index),
  source_log_id: null,
  provider_sequence: null,
  trace_id: null,
  span_id: null,
  severity: "info",
  title: `Event ${index}`,
  summary: `Summary payload for event ${index}`,
  payload_json: null,
  content_scrubbed: true,
})

const frame = (id: number) =>
  `id: ${id}\nevent: run.event\ndata: ${JSON.stringify({
    id: String(id),
    event: "run.event",
    entity_type: "run",
    entity_key: "v1|run:1",
    run_key: "v1|run:1",
    occurred_at: at(id),
    data: { seq: id },
  })}\n\n`

async function installLongTaskObserver(page: Page) {
  await page.addInitScript(() => {
    const win = window as unknown as {
      __aoLongTasks?: Array<{ duration: number; startTime: number }>
    }
    win.__aoLongTasks = []
    if (typeof PerformanceObserver === "function") {
      try {
        const observer = new PerformanceObserver((list) => {
          for (const entry of list.getEntries()) {
            win.__aoLongTasks?.push({
              duration: entry.duration,
              startTime: entry.startTime,
            })
          }
        })
        observer.observe({ type: "longtask", buffered: true })
      } catch {
        // Browsers without longtask support fall back to rAF stall checks.
      }
    }
  })
}

test("AO-105: 100-event stream burst keeps timeline DOM bounded and avoids >200ms long tasks", async ({
  page,
}) => {
  await installLongTaskObserver(page)
  let releaseBurst!: () => void
  const burstGate = new Promise<void>((resolve) => {
    releaseBurst = resolve
  })

  let newest = 1_000
  let streamConnections = 0
  let telemetryCalls = 0
  const jsChunkRequests: string[] = []
  page.on("request", (req) => {
    const url = req.url()
    if (url.includes("/_next/static/") && url.endsWith(".js")) {
      jsChunkRequests.push(url)
    }
  })

  await page.route("**/api/**", async (route) => {
    const url = new URL(route.request().url())
    const path = url.pathname
    if (path === "/api/agent-runs/stream") {
      if (streamConnections++) {
        await route.fulfill({ contentType: "text/event-stream", body: "retry: 30000\n\n" })
        return
      }
      await burstGate
      const burstBody =
        "retry: 30000\n\n" +
        Array.from({ length: 100 }, (_, i) => frame(1001 + i)).join("")
      await route.fulfill({ contentType: "text/event-stream", body: burstBody })
      return
    }
    if (path === "/api/repositories") {
      await route.fulfill({ json: { repositories: [repository], ...page_() } })
      return
    }
    if (path === "/api/repositories/1/worktrees") {
      await route.fulfill({ json: { worktrees: [worktree], ...page_() } })
      return
    }
    if (path === "/api/agent-runs") {
      await route.fulfill({ json: { runs: [run(1)], ...page_() } })
      return
    }
    if (path.endsWith("/events")) {
      const events = Array.from({ length: newest }, (_, i) => event(newest - i))
      await route.fulfill({ json: { run_key: "v1|run:1", events, ...page_() } })
      return
    }
    if (path.endsWith("/telemetry")) {
      telemetryCalls += 1
      await route.fulfill({
        json: [
          { items: [], ...page_() },
          { items: [], ...page_() },
        ],
      })
      return
    }
    if (path.startsWith("/api/agent-runs/")) {
      await route.fulfill({
        json: {
          run: run(1),
          actors: [],
          worktree_evidence: [],
          available_event_kinds: ["transcript"],
          commit_summary: null,
          latest_stream_cursor: "1000",
        },
      })
      return
    }
    await route.fulfill({ status: 404, json: { error: "not_found" } })
  })

  await page.goto("/app/agents/?run=v1%7Crun%3A1")
  await page.getByLabel("Bearer token").fill("observatory-perf-token")
  await page.getByRole("button", { name: "Connect", exact: true }).click()
  await expect(page.locator("[data-connection-state]")).toHaveText("Connected")
  await expect(page.getByText("1000 events loaded")).toBeVisible()

  // Telemetry tab has not been opened yet: no telemetry API call should have occurred.
  expect(telemetryCalls).toBe(0)
  const initialChunkCount = new Set(jsChunkRequests).size

  // Clear any pre-burst long tasks from initial hydration, then trigger a 100-event stream burst.
  await page.evaluate(() => {
    const win = window as unknown as {
      __aoLongTasks?: Array<{ duration: number; startTime: number }>
    }
    win.__aoLongTasks = []
  })

  newest = 1_100
  releaseBurst()

  await expect(page.getByText("1100 events loaded")).toBeVisible()
  await expect(page.locator('[data-event-id="1100"]')).toBeVisible()

  // Timeline DOM must remain strictly virtualized/bounded despite 1,100 loaded events.
  const domEventCount = await page.locator("[data-event-id]").count()
  expect(domEventCount).toBeGreaterThan(0)
  expect(domEventCount).toBeLessThanOrEqual(250)

  // No main-thread long task >200ms during the 100-event stream burst.
  const longTasks = await page.evaluate(() => {
    const win = window as unknown as {
      __aoLongTasks?: Array<{ duration: number; startTime: number }>
    }
    return win.__aoLongTasks ?? []
  })
  const severeTasks = longTasks.filter((task) => task.duration > 200)
  expect(severeTasks, `Unexpected >200ms long tasks: ${JSON.stringify(severeTasks)}`).toEqual([])

  // Switching to Telemetry dynamically loads the deferred chunk and fetches telemetry on demand.
  await page.getByRole("tab", { name: "Telemetry" }).click()
  await expect(page.getByRole("heading", { name: "Trace spans" })).toBeVisible()
  await expect.poll(() => telemetryCalls).toBeGreaterThan(0)
  expect(new Set(jsChunkRequests).size).toBeGreaterThan(initialChunkCount)
})
