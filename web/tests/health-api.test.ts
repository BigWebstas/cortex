import { afterEach, describe, expect, it, vi } from "vitest"

import {
  formatBytes,
  formatDurationSeconds,
  formatInteger,
  formatPercent,
  getSystemHealth,
} from "../src/lib/health/api"

const stubFetch = (status: number, body: unknown) => {
  const fetch = vi.fn<(path: string, init: RequestInit) => Promise<Response>>(
    async () => new Response(JSON.stringify(body), { status }),
  )
  vi.stubGlobal("fetch", fetch)
  return fetch
}

afterEach(() => vi.unstubAllGlobals())

describe("health api", () => {
  it("requests /api/system-health with bearer auth only", async () => {
    const fetch = stubFetch(200, { fleet: [] })
    await getSystemHealth("read-token")
    expect(fetch.mock.calls[0][0]).toBe("/api/system-health")
    expect(fetch.mock.calls[0][1].headers).toEqual({ Authorization: "Bearer read-token" })
  })

  it("never coerces unknown values to zero", () => {
    expect(formatInteger(null)).toBe("Unknown")
    expect(formatInteger(undefined)).toBe("Unknown")
    expect(formatInteger(0)).toBe("0")
    expect(formatBytes(null)).toBe("Unknown")
    expect(formatBytes(1024 * 1024)).toBe("1.00 MiB")
    expect(formatPercent(null)).toBe("Unknown")
    expect(formatPercent(92.4)).toBe("92.4%")
    expect(formatDurationSeconds(7200)).toBe("2.0h")
  })
})
