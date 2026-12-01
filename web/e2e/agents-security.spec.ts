import { expect, test } from "@playwright/test"
import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const TOKEN = "ao107-secret-canary-token-9f8e7d6c"
const webRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..")

test("AO-107: zero CSP violations, zero external requests, zero source maps, header-only auth, no unsafe script-src", async ({
  page,
  baseURL,
}) => {
  // 1. Static export manifest must contain zero source maps.
  const manifest = JSON.parse(readFileSync(resolve(webRoot, "out/cortex-assets.json"), "utf8"))
  const sourceMaps = (manifest.files ?? [])
    .map((entry: { path?: string; request_path?: string }) => entry.path ?? entry.request_path ?? "")
    .filter((entry: string) => entry.endsWith(".map"))
  expect(sourceMaps).toEqual([])

  const cspViolations: string[] = []
  const consoleErrors: string[] = []
  const pageErrors: string[] = []
  const allRequests: Array<{ url: string; authHeader: string | undefined }> = []

  await page.addInitScript(() => {
    const win = window as unknown as { __cspViolations?: string[] }
    win.__cspViolations = []
    document.addEventListener("securitypolicyviolation", (event) => {
      win.__cspViolations?.push(`${event.violatedDirective}:${event.blockedURI}`)
    })
  })

  page.on("console", (message) => {
    const text = message.text()
    expect(text).not.toContain(TOKEN)
    if (message.type() === "error") consoleErrors.push(text)
  })
  page.on("pageerror", (error) => pageErrors.push(error.message))
  page.on("request", (request) => {
    const url = request.url()
    allRequests.push({ url, authHeader: request.headers().authorization })
    expect(url).not.toContain(TOKEN)
    expect(url.startsWith(baseURL!), `External runtime request forbidden: ${url}`).toBe(true)
  })

  await page.route("**/api/**", async (route) => {
    const req = route.request()
    const url = new URL(req.url())
    // Every API and stream call must carry auth strictly in the Authorization header, never query string.
    expect(req.headers().authorization).toBe(`Bearer ${TOKEN}`)
    expect(url.search).not.toContain(TOKEN)
    if (url.pathname === "/api/agent-runs/stream") {
      await route.fulfill({ contentType: "text/event-stream", body: "retry: 30000\n\n" })
      return
    }
    if (url.pathname === "/api/repositories") {
      await route.fulfill({
        json: {
          repositories: [],
          pagination: { limit: 100, next_cursor: null, truncated: false },
          as_of: "2026-01-01T00:00:00Z",
          stream_cursor: "0",
        },
      })
      return
    }
    if (url.pathname === "/api/agent-runs") {
      await route.fulfill({
        json: {
          runs: [],
          pagination: { limit: 100, next_cursor: null, truncated: false },
          as_of: "2026-01-01T00:00:00Z",
          stream_cursor: "0",
        },
      })
      return
    }
    await route.fulfill({ status: 404, json: { error: "not_found" } })
  })

  for (const route of ["/app/", "/app/investigate/", "/app/errors/", "/app/usage/", "/app/agents/"]) {
    const response = await page.goto(route, { waitUntil: "networkidle" })
    expect(response?.status()).toBe(200)
    const csp = response?.headers()["content-security-policy"] ?? ""
    const scriptSrc = csp
      .split(";")
      .map((part) => part.trim())
      .find((part) => part.startsWith("script-src"))
    expect(scriptSrc, `Missing script-src on ${route}`).toBeTruthy()
    expect(scriptSrc).not.toContain("unsafe-inline")
    expect(scriptSrc).not.toContain("unsafe-eval")
  }

  await page.getByLabel("Bearer token").fill(TOKEN)
  await page.getByRole("button", { name: "Connect", exact: true }).click()
  await expect(page.locator("[data-connection-state]")).toHaveText("Connected")

  const recordedCsp = await page.evaluate(() => {
    const win = window as unknown as { __cspViolations?: string[] }
    return win.__cspViolations ?? []
  })
  cspViolations.push(...recordedCsp)

  expect(cspViolations).toEqual([])
  expect(consoleErrors).toEqual([])
  expect(pageErrors).toEqual([])

  // Confirm at least one authenticated API and SSE stream request occurred, all header-authenticated.
  const apiCalls = allRequests.filter((r) => new URL(r.url).pathname.startsWith("/api/"))
  expect(apiCalls.length).toBeGreaterThan(0)
  expect(apiCalls.some((r) => new URL(r.url).pathname === "/api/agent-runs/stream")).toBe(true)
  for (const call of apiCalls) {
    expect(call.authHeader).toBe(`Bearer ${TOKEN}`)
  }

  // The token stays in tab storage only: never localStorage, cookies, URL, or DOM.
  expect(page.url()).not.toContain(TOKEN)
  expect(await page.content()).not.toContain(TOKEN)
  expect(
    await page.evaluate(() => ({
      local: window.localStorage.length,
      session: Object.values(window.sessionStorage),
      cookies: document.cookie,
    })),
  ).toEqual({ local: 0, session: [TOKEN], cookies: "" })
})

test("AO-107 RED detector proof: injected inline script triggers CSP violation and is blocked", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const win = window as unknown as { __cspViolations?: string[] }
    win.__cspViolations = []
    document.addEventListener("securitypolicyviolation", (event) => {
      win.__cspViolations?.push(`${event.violatedDirective}:${event.blockedURI}`)
    })
  })
  await page.goto("/app/agents/", { waitUntil: "networkidle" })

  await page.evaluate(() => {
    const script = document.createElement("script")
    script.textContent = "window.__cspCanaryExecuted = true;"
    document.head.appendChild(script)
  })

  await expect
    .poll(() =>
      page.evaluate(() => {
        const win = window as unknown as { __cspViolations?: string[] }
        return (win.__cspViolations ?? []).length
      }),
    )
    .toBeGreaterThan(0)

  const executed = await page.evaluate(
    () => (window as unknown as { __cspCanaryExecuted?: boolean }).__cspCanaryExecuted ?? false,
  )
  expect(executed).toBe(false)
})

test("AO-107: offline / API-unavailable static shell loads safely and shows explicit error without crashing or leaking token", async ({
  page,
}) => {
  const pageErrors: string[] = []
  page.on("pageerror", (error) => pageErrors.push(error.message))

  // Static shell loads cleanly with zero network dependencies outside the Rust router.
  const response = await page.goto("/app/agents/", { waitUntil: "networkidle" })
  expect(response?.status()).toBe(200)

  // Simulate API server unreachable / offline network failure.
  await page.route("**/api/**", (route) => route.abort("failed"))

  await page.getByLabel("Bearer token").fill(TOKEN)
  await page.getByRole("button", { name: "Connect", exact: true }).click()

  // UI must never claim Connected, must surface the explicit unavailable banner,
  // never crash, never leak the token, and let the operator clear cleanly.
  await expect(page.getByText(/Cortex is unavailable\. The server did not answer\./)).toBeVisible()
  await expect(page.locator("[data-connection-state]")).not.toHaveText("Connected")
  expect(await page.content()).not.toContain(TOKEN)
  await page.getByRole("button", { name: "Clear token" }).click()
  await expect(page.locator("[data-connection-state]")).toHaveText("Disconnected")
  expect(pageErrors).toEqual([])
})
