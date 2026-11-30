import { describe, expect, it, vi } from "vitest"

import { TOKEN_STORAGE_KEY, type TokenStorage, createSession } from "../src/lib/observatory/session"

function memoryStorage(): TokenStorage & { values: Map<string, string> } {
  const values = new Map<string, string>()
  return {
    values,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => void values.set(key, value),
    removeItem: (key) => void values.delete(key),
  }
}

describe("observatory session", () => {
  it("keeps the token out of the observable snapshot", () => {
    const session = createSession()
    const listener = vi.fn()
    session.subscribe(listener)

    session.connect("  secret-token  ")

    expect(session.getToken()).toBe("secret-token")
    expect(session.getSnapshot().status).toBe("connected")
    expect(JSON.stringify(session.getSnapshot())).not.toContain("secret-token")
    expect(listener).toHaveBeenCalledTimes(1)
  })

  it("ignores a blank token", () => {
    const session = createSession()
    session.connect("   ")
    expect(session.getSnapshot().status).toBe("disconnected")
  })

  it.each([
    ["clear", "disconnected"],
    ["unauthorized", "unauthorized"],
  ] as const)("%s forgets the token and aborts requests", (action, status) => {
    const session = createSession()
    session.connect("secret-token")
    const { signal } = session.getSnapshot()

    session[action]()

    expect(session.getToken()).toBeNull()
    expect(session.getSnapshot().status).toBe(status)
    expect(signal.aborted).toBe(true)
  })

  it("starts a new epoch and aborts the old one when the token is replaced", () => {
    const session = createSession()
    session.connect("first")
    const first = session.getSnapshot()

    session.connect("second")

    expect(first.signal.aborted).toBe(true)
    expect(session.getSnapshot().signal.aborted).toBe(false)
    expect(session.getSnapshot().epoch).toBeGreaterThan(first.epoch)
  })

  it("ignores an unauthorized report from an earlier token", () => {
    const session = createSession()
    session.connect("first")
    const stale = session.getSnapshot().epoch
    session.connect("second")

    session.unauthorized(stale)

    expect(session.getToken()).toBe("second")
  })

  it("restores a saved token for the next page in the tab", () => {
    const storage = memoryStorage()
    createSession(storage).connect(" secret-token ")

    const next = createSession(storage)

    expect(next.getToken()).toBe("secret-token")
    expect(next.getSnapshot().status).toBe("connected")
    expect(next.getServerSnapshot().status).toBe("disconnected")
  })

  it("release aborts requests and keeps the saved token", () => {
    const storage = memoryStorage()
    const session = createSession(storage)
    session.connect("secret-token")
    const { signal } = session.getSnapshot()

    session.release()

    expect(signal.aborted).toBe(true)
    expect(storage.values.get(TOKEN_STORAGE_KEY)).toBe("secret-token")
  })

  it.each(["clear", "unauthorized"] as const)("%s deletes the saved token", (action) => {
    const storage = memoryStorage()
    const session = createSession(storage)
    session.connect("secret-token")

    session[action]()

    expect(storage.values.size).toBe(0)
  })

  it("keeps working when the browser blocks storage", () => {
    const blocked = () => {
      throw new Error("blocked")
    }
    const session = createSession({ getItem: blocked, setItem: blocked, removeItem: blocked })

    session.connect("secret-token")
    expect(session.getToken()).toBe("secret-token")
    session.clear()
    expect(session.getToken()).toBeNull()
  })
})
