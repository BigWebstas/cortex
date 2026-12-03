import AxeBuilder from "@axe-core/playwright"
import { expect, test } from "@playwright/test"

const totals = {
  cost_usd: 12.5,
  input_tokens: 120000,
  output_tokens: 34000,
  cache_read_tokens: 900000,
  cache_creation_tokens: 4500,
  sessions: 3,
}

const tokens = {
  input_tokens: 4200,
  output_tokens: 310,
  cache_read_tokens: 88000,
  requests: 17,
  sessions: 2,
}

test("shows usage totals and switches the time range", async ({ page }) => {
  const requested: string[] = []
  await page.route("**/api/usage?*", (route) => {
    const days = new URL(route.request().url()).searchParams.get("days") ?? ""
    requested.push(days)
    const empty = days === "1"
    return route.fulfill({
      json: {
        since: "2026-11-23T00:00:00.000Z",
        until: "2026-11-30T00:00:00.000Z",
        days: Number(days),
        totals,
        by_day: empty ? [] : [{ name: "2026-11-29", ...totals }],
        by_model: empty ? [] : [{ name: "claude-test", ...totals }],
        models_truncated: false,
        antigravity: {
          totals: tokens,
          by_day: empty ? [] : [{ name: "2026-11-28", ...tokens }],
          by_model: empty ? [] : [{ name: "gemini-test", ...tokens }],
          models_truncated: false,
        },
      },
    })
  })

  await page.goto("/app/usage/")
  await page.getByLabel("Bearer token").fill("read-token")
  await page.getByRole("button", { name: "Connect" }).click()
  await expect(page.getByRole("definition").filter({ hasText: "$12.50" })).toBeVisible()
  await expect(page.getByRole("cell", { name: "claude-test" })).toBeVisible()
  await expect(page.getByRole("cell", { name: "2026-11-29" })).toBeVisible()
  await expect(page.getByRole("heading", { name: "Antigravity", exact: true })).toBeVisible()
  await expect(page.getByRole("definition").filter({ hasText: "88,000" })).toBeVisible()
  await expect(page.getByRole("cell", { name: "gemini-test" })).toBeVisible()
  await expect(page.getByRole("cell", { name: "2026-11-28" })).toBeVisible()
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])

  await page.getByRole("button", { name: "24 hours" }).click()
  await expect(page.getByText("No Claude Code usage metrics in this range.")).toBeVisible()
  await expect(page.getByText("No Antigravity usage in this range.")).toBeVisible()
  expect(requested).toEqual(["7", "1"])
})

test("omits the Antigravity section when the server does not report it", async ({ page }) => {
  await page.route("**/api/usage?*", (route) =>
    route.fulfill({
      json: {
        since: "2026-11-23T00:00:00.000Z",
        until: "2026-11-30T00:00:00.000Z",
        days: 7,
        totals,
        by_day: [{ name: "2026-11-29", ...totals }],
        by_model: [{ name: "claude-test", ...totals }],
        models_truncated: false,
      },
    }),
  )
  await page.goto("/app/usage/")
  await page.getByLabel("Bearer token").fill("read-token")
  await page.getByRole("button", { name: "Connect" }).click()
  await expect(page.getByRole("cell", { name: "claude-test" })).toBeVisible()
  await expect(page.getByRole("heading", { name: "Antigravity", exact: true })).toHaveCount(0)
})
