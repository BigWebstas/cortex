import AxeBuilder from "@axe-core/playwright"
import { expect, test } from "@playwright/test"

const signature = {
  signature_hash: "abc123",
  template: "Out of memory: Killed process <n>",
  sample_message: "Out of memory: Killed process 4212 (nginx)",
  severity: "err",
  sample_hostname: "edgehost",
  sample_app_name: "kernel",
  first_seen_at: "2026-11-24T10:00:00Z",
  last_seen_at: "2026-11-24T18:00:00Z",
  total_count: 12,
  count_last_1h: 3,
  acknowledged_at: null,
}

test("lists unacknowledged errors and acknowledges one", async ({ page }) => {
  let acked = false
  let ackHeaders: Record<string, string> = {}
  await page.route("**/api/errors/unaddressed?*", (route) =>
    route.fulfill({
      json: {
        signatures: acked ? [] : [signature],
        filtered_count: 0,
        candidate_rows: 1,
        candidate_cap: 5000,
        candidate_window_truncated: false,
      },
    }),
  )
  await page.route("**/api/errors/ack", (route) => {
    acked = true
    ackHeaders = route.request().headers()
    return route.fulfill({ json: {} })
  })

  await page.goto("/app/errors/")
  await page.getByLabel("Bearer token").fill("read-token")
  await page.getByRole("button", { name: "Connect" }).click()
  await expect(page.getByRole("heading", { name: signature.template })).toBeVisible()
  const acknowledge = page.getByRole("button", { name: "Acknowledge", exact: true })
  await expect(acknowledge).toBeDisabled()
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])

  await page.getByLabel("Admin token (needed to acknowledge)").fill("admin-token")
  await acknowledge.click()
  await expect(page.getByText("No unacknowledged error signatures found.")).toBeVisible()
  expect(ackHeaders["x-cortex-admin-token"]).toBe("admin-token")
  // Only the API token is saved. The admin token is gone after a reload.
  expect(await page.evaluate(() => Object.values(sessionStorage))).toEqual(["read-token"])
  expect(await page.evaluate(() => localStorage.length)).toBe(0)
  await page.reload()
  await expect(page.getByRole("button", { name: "Clear token" })).toBeVisible()
  await expect(page.getByLabel("Admin token (needed to acknowledge)")).toHaveValue("")
})
