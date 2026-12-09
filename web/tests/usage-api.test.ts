import { afterEach, describe, expect, it, vi } from "vitest"

import { formatCost, formatCount, formatOptionalCost, getUsage } from "../src/lib/usage/api"

const stubFetch = (status: number, body: unknown) => {
  const fetch = vi.fn<(path: string, init: RequestInit) => Promise<Response>>(
    async () => new Response(JSON.stringify(body), { status }),
  )
  vi.stubGlobal("fetch", fetch)
  return fetch
}

afterEach(() => vi.unstubAllGlobals())

describe("usage api", () => {
  it("asks for the range with a bearer header only", async () => {
    const fetch = stubFetch(200, { by_day: [] })
    await getUsage("read", 30)
    expect(fetch.mock.calls[0][0]).toBe("/api/usage?days=30")
    expect(fetch.mock.calls[0][1].headers).toEqual({ Authorization: "Bearer read" })
  })

  it("surfaces the status and server message", async () => {
    stubFetch(400, { error: "days must be between 1 and 30" })
    await expect(getUsage("read", 7)).rejects.toMatchObject({ status: 400, message: /between 1 and 30/ })
  })

  it("formats counts and never shows a real cost as zero", () => {
    expect(formatCount(1234567)).toBe("1,234,567")
    expect(formatCost(0)).toBe("$0.00")
    expect(formatCost(0.0027)).toBe("< $0.01")
    expect(formatCost(1234.5)).toBe("$1,234.50")
    expect(formatOptionalCost(null, "unknown")).toBe("Unknown")
    expect(formatOptionalCost(4.25, "estimated")).toBe("~$4.25")
    expect(formatOptionalCost(4.25, "partial_estimate")).toBe("~$4.25 (partial)")
  })
})
