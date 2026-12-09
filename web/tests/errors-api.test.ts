import { afterEach, describe, expect, it, vi } from "vitest"

import {
  ackOrSnoozePattern,
  buildInvestigateLogsHref,
  changeAcknowledgement,
  groupErrorSignatures,
  listErrorSignatures,
} from "../src/lib/errors/api"

const stubFetch = (status: number, body: unknown) => {
  const fetch = vi.fn<(path: string, init: RequestInit) => Promise<Response>>(
    async () => new Response(JSON.stringify(body), { status }),
  )
  vi.stubGlobal("fetch", fetch)
  return fetch
}

afterEach(() => vi.unstubAllGlobals())

describe("errors api", () => {
  it("lists unacknowledged signatures with a bearer header only", async () => {
    const fetch = stubFetch(200, { signatures: [] })
    await listErrorSignatures("read", false)
    expect(fetch.mock.calls[0][0]).toBe("/api/errors/unaddressed?limit=200")
    expect(fetch.mock.calls[0][1].headers).toEqual({ Authorization: "Bearer read" })
  })

  it("asks for acknowledged signatures when requested", async () => {
    const fetch = stubFetch(200, { signatures: [] })
    await listErrorSignatures("read", true)
    expect(fetch.mock.calls[0][0]).toBe("/api/errors/unaddressed?limit=200&include_acknowledged=true")
  })

  it.each([
    ["ack", "notes"],
    ["unack", "reason"],
  ] as const)("sends %s with the admin token and %s", async (action, field) => {
    const fetch = stubFetch(200, {})
    await changeAcknowledgement("read", "admin", { signatureHash: "abc", action, note: " done " })
    const [path, init] = fetch.mock.calls[0]
    expect(path).toBe(`/api/errors/${action}`)
    expect(init.headers).toMatchObject({ "X-Cortex-Admin-Token": "admin" })
    expect(JSON.parse(init.body as string)).toEqual({ signature_hash: "abc", [field]: "done" })
  })

  it("omits a blank note", async () => {
    const fetch = stubFetch(200, {})
    await changeAcknowledgement("read", "admin", { signatureHash: "abc", action: "ack", note: "  " })
    expect(JSON.parse(fetch.mock.calls[0][1].body as string)).toEqual({ signature_hash: "abc" })
  })

  it("surfaces the status and server message", async () => {
    stubFetch(403, { error: "X-Cortex-Admin-Token required for admin API actions" })
    await expect(
      changeAcknowledgement("read", "bad", { signatureHash: "abc", action: "ack" }),
    ).rejects.toMatchObject({ status: 403, message: /X-Cortex-Admin-Token/ })
  })

  it("groups repeating errors across hosts and builds surrounding-logs links", () => {
    const groups = groupErrorSignatures([
      {
        signature_hash: "h1",
        template: "Connection reset by peer 10.0.0.1:443",
        sample_message: "Connection reset by peer 10.0.0.1:443",
        severity: "warning",
        sample_hostname: "zeus",
        sample_app_name: "nginx",
        first_seen_at: "2026-12-08T10:00:00Z",
        last_seen_at: "2026-12-08T11:00:00Z",
        total_count: 5,
        count_last_1h: 2,
        acknowledged_at: null,
      },
      {
        signature_hash: "h2",
        template: "Connection reset by peer 10.0.0.9:8443",
        sample_message: "Connection reset by peer 10.0.0.9:8443",
        severity: "err",
        sample_hostname: "archie",
        sample_app_name: "nginx",
        first_seen_at: "2026-12-08T09:00:00Z",
        last_seen_at: "2026-12-08T12:00:00Z",
        total_count: 8,
        count_last_1h: 4,
        acknowledged_at: null,
      },
    ])
    expect(groups).toHaveLength(1)
    expect(groups[0].totalCount).toBe(13)
    expect(groups[0].severity).toBe("err")
    expect(groups[0].hosts).toEqual(["zeus", "archie"])

    const href = buildInvestigateLogsHref(groups[0].signatures[1])
    expect(href).toContain("/investigate/?")
    expect(href).toContain("host=archie")
    expect(href).toContain("since=2026-12-08T11%3A45%3A00.000Z")
    expect(href).toContain("until=2026-12-08T12%3A15%3A00.000Z")
  })

  it("sends pattern snooze requests with admin token", async () => {
    const fetch = stubFetch(200, { matched_count: 2, matched_hashes: ["h1", "h2"], snoozed_until: "2026-12-09T00:00:00Z", acknowledged_at: null, actor: "api" })
    await ackOrSnoozePattern("read", "admin", { pattern: "connection reset", snoozeMinutes: 60 })
    const [path, init] = fetch.mock.calls[0]
    expect(path).toBe("/api/errors/ack-pattern")
    expect(init.headers).toMatchObject({ "X-Cortex-Admin-Token": "admin" })
    expect(JSON.parse(init.body as string)).toEqual({ pattern: "connection reset", snooze_minutes: 60 })
  })
})
