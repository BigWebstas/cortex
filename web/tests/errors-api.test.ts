import { afterEach, describe, expect, it, vi } from "vitest"

import { changeAcknowledgement, listErrorSignatures } from "../src/lib/errors/api"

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
})
