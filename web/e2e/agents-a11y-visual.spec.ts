import AxeBuilder from "@axe-core/playwright"
import { expect, test, type Page, type TestInfo } from "@playwright/test"
import { mkdirSync } from "node:fs"
import { join } from "node:path"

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
  dirty: true,
  staged: 1,
  unstaged: 0,
  untracked: 0,
  ahead: 2,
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
  event_count: 3,
  error_count: 0,
  freshness_json: '{"git":{"state":"fresh"}}',
})
const nano = (offset: bigint) => String(1_800_000_000_000_000_000n + offset)
const span = (span_id: string, parent_span_id: string | null, from: bigint, to: bigint) => ({
  id: span_id,
  trace_id: "t-a11y",
  span_id,
  parent_span_id,
  name: `span ${span_id}`,
  kind: 1,
  start_time_unix_nano: nano(from),
  end_time_unix_nano: nano(to),
  duration_nano: Number(to - from),
  status_code: 0,
  status_message: null,
  service_name: "agent",
  attributes_json: "{}",
})
const telemetry = [
  { items: [span("child", "root", 10_000_000n, 35_000_000n), span("root", null, 0n, 100_000_000n)], ...page_() },
  {
    items: [
      {
        id: "1",
        point_key: "p1",
        metric_name: "gen_ai.client.token.usage",
        description: "Token count",
        unit: "1",
        instrument_kind: "sum",
        start_time_unix_nano: null,
        time_unix_nano: nano(5_000_000n),
        value_json: '{"type":"int","value":128}',
        attributes_json: "{}",
      },
    ],
    ...page_(),
  },
]

async function mockObservatory(page: Page) {
  await page.route("**/api/**", async (route) => {
    const path = new URL(route.request().url()).pathname
    if (path === "/api/agent-runs/stream") {
      await route.fulfill({ contentType: "text/event-stream", body: "retry: 30000\n\n" })
      return
    }
    if (path === "/api/repositories") {
      await route.fulfill({ json: { repositories: [repository], ...page_() } })
      return
    }
    if (path === "/api/repositories/1") {
      await route.fulfill({ json: repository })
      return
    }
    if (path === "/api/repositories/1/runs") {
      await route.fulfill({ json: { runs: [run(1)], ...page_() } })
      return
    }
    if (path === "/api/repositories/1/worktrees") {
      await route.fulfill({ json: { worktrees: [worktree], ...page_() } })
      return
    }
    if (path === "/api/agent-runs") {
      await route.fulfill({ json: { runs: [run(1), run(2)], ...page_() } })
      return
    }
    if (path.endsWith("/telemetry")) {
      await route.fulfill({ json: telemetry })
      return
    }
    if (path.endsWith("/events")) {
      await route.fulfill({
        json: {
          run_key: "v1|run:1",
          events: [
            {
              id: "1",
              event_key: "e1",
              run_key: "v1|run:1",
              actor_key: null,
              worktree_id: null,
              commit_sha: null,
              observed_at: at(1),
              ingested_at: at(1),
              kind: "transcript",
              source_kind: "logs",
              source_id: "1",
              source_log_id: null,
              provider_sequence: null,
              trace_id: null,
              span_id: null,
              severity: "info",
              title: "Assistant turn",
              summary: "Completed accessibility verification pass",
              payload_json: null,
              content_scrubbed: true,
            },
          ],
          ...page_(),
        },
      })
      return
    }
    if (path.startsWith("/api/agent-runs/")) {
      await route.fulfill({
        json: {
          run: run(1),
          actors: [],
          worktree_evidence: [
            {
              kind: "cwd",
              source: "transcript",
              trust: "exact",
              confidence: 1.0,
              first_seen_at: at(0),
              last_seen_at: at(1),
              detail: "/work/cortex",
            },
          ],
          available_event_kinds: ["transcript"],
          commit_summary: null,
          latest_stream_cursor: "1",
        },
      })
      return
    }
    await route.fulfill({ status: 404, json: { error: "not_found" } })
  })
}

async function captureDeterministicScreenshot(page: Page, info: TestInfo, name: string) {
  const bytes = await page.screenshot({ animations: "disabled", fullPage: false })
  expect(bytes.byteLength).toBeGreaterThan(1_000)
  const dir = process.env.CORTEX_AO106_SCREENSHOT_DIR
  if (dir) {
    mkdirSync(dir, { recursive: true })
    await page.screenshot({
      path: join(dir, `${info.project.name}-${name}.png`),
      animations: "disabled",
      fullPage: false,
    })
  }
}

test("AO-106: keyboard-only workflow, axe zero-violations, chart text alternatives, and focus restoration", async ({
  page,
}, info) => {
  await mockObservatory(page)
  await page.emulateMedia({ reducedMotion: "reduce" })
  await page.goto("/app/agents/", { waitUntil: "networkidle" })

  // Disconnected state passes axe with zero violations.
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])

  // Connect strictly via keyboard (focus input, type, submit with Enter).
  const tokenInput = page.getByLabel("Bearer token")
  await tokenInput.focus()
  await page.keyboard.type("ao106-a11y-token")
  await page.keyboard.press("Enter")
  await expect(page.locator("[data-connection-state]")).toHaveText("Connected")

  // Keyboard-only navigation: repository -> worktree -> run -> telemetry tab -> evidence dialog.
  if (info.project.name.includes("mobile")) {
    const repoSheetBtn = page.getByRole("button", { name: "Repositories" })
    await repoSheetBtn.focus()
    await page.keyboard.press("Enter")
  }
  const repoBtn = page.getByRole("button", { name: /cortex 1 active/ })
  await repoBtn.focus()
  await page.keyboard.press("Enter")
  await page.keyboard.press("ArrowDown")
  const wtBtn = page.getByRole("button", { name: /main 0123456/ })
  await expect(wtBtn).toBeFocused()
  await page.keyboard.press("Enter")
  if (info.project.name.includes("mobile")) {
    await page.keyboard.press("Escape")
  }

  const runBtn = page.getByRole("button", { name: /codex · session-1/ })
  await runBtn.focus()
  await page.keyboard.press("Enter")
  await expect(page.getByText("Completed accessibility verification pass")).toBeVisible()
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])
  await captureDeterministicScreenshot(page, info, "timeline")

  // Switch to Telemetry tab using keyboard focus + Enter and verify chart/bar text alternatives.
  const telemetryTab = page.getByRole("tab", { name: "Telemetry" })
  await telemetryTab.focus()
  await page.keyboard.press("Enter")
  await expect(page.getByRole("heading", { name: "Trace spans" })).toBeVisible()
  const spanRows = page.locator("[data-span-row]")
  await expect(spanRows).toHaveCount(2)
  await expect(spanRows.first()).toContainText("span root")
  await expect(spanRows.first()).toContainText("100.0 ms")
  await expect(spanRows.first().locator('[aria-hidden="true"]')).toHaveCount(1)
  await expect(page.getByRole("cell", { name: "gen_ai.client.token.usage" })).toBeVisible()
  await expect(page.getByRole("cell", { name: "128" })).toBeVisible()
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])
  await captureDeterministicScreenshot(page, info, "telemetry")

  // Open Worktree evidence dialog via keyboard, verify axe inside dialog, Escape restores focus.
  const evidenceBtn = page.getByRole("button", { name: "Worktree evidence (1)" })
  await evidenceBtn.focus()
  await page.keyboard.press("Enter")
  await expect(page.getByRole("dialog")).toBeVisible()
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])
  await page.keyboard.press("Escape")
  await expect(evidenceBtn).toBeFocused()

  // Clear token via keyboard.
  const clearBtn = page.getByRole("button", { name: "Clear token" })
  await clearBtn.focus()
  await page.keyboard.press("Enter")
  await expect(page.locator("[data-connection-state]")).toHaveText("Disconnected")
})

test("AO-106: 200% zoom reflow and reduced-motion preserve layout without horizontal overflow or axe issues", async ({
  page,
}, info) => {
  // 200% zoom on a 1280x960 desktop viewport corresponds to 640x480 CSS pixels.
  if (!info.project.name.includes("mobile")) {
    await page.setViewportSize({ width: 640, height: 480 })
  }
  await page.emulateMedia({ reducedMotion: "reduce" })
  await mockObservatory(page)
  await page.goto("/app/agents/?run=v1%7Crun%3A1", { waitUntil: "networkidle" })
  await page.getByLabel("Bearer token").fill("ao106-zoom-token")
  await page.getByRole("button", { name: "Connect", exact: true }).click()
  await expect(page.locator("[data-connection-state]")).toHaveText("Connected")
  await expect(page.getByText("Completed accessibility verification pass")).toBeVisible()

  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  )
  expect(overflow).toBeLessThanOrEqual(0)
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])
  await captureDeterministicScreenshot(page, info, "zoom-200")
})
