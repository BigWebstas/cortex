// The bearer token is held in this closure and in the tab's sessionStorage, so
// it survives reloads and page changes until the tab closes. It never goes in
// localStorage, cookies, the URL or anything React renders.

export type SessionStatus = "disconnected" | "connected" | "unauthorized"

export interface SessionSnapshot {
  status: SessionStatus
  /** Rises whenever the token changes, so late results can be recognised. */
  epoch: number
  /** Aborted when this epoch ends. */
  signal: AbortSignal
}

export interface Session {
  subscribe: (listener: () => void) => () => void
  getSnapshot: () => SessionSnapshot
  /** What the static export renders, before any saved token is known. */
  getServerSnapshot: () => SessionSnapshot
  getToken: () => string | null
  connect: (token: string) => void
  clear: () => void
  /** Reports a rejected token. Pass the epoch of the failed request. */
  unauthorized: (epoch?: number) => void
  /** Ends this page's requests but keeps the token for the next page. */
  release: () => void
}

export type TokenStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">

export const TOKEN_STORAGE_KEY = "cortex.api-token"

/** Null during the static export and where the browser blocks storage. */
function tabStorage(): TokenStorage | null {
  try {
    return typeof window === "undefined" ? null : window.sessionStorage
  } catch {
    return null
  }
}

export function createSession(storage: TokenStorage | null = tabStorage()): Session {
  // A storage failure leaves the token in memory only.
  const attempt = <T,>(operation: (target: TokenStorage) => T): T | null => {
    try {
      return storage ? operation(storage) : null
    } catch {
      return null
    }
  }
  let token = attempt((target) => target.getItem(TOKEN_STORAGE_KEY))
  let controller = new AbortController()
  const initial: SessionSnapshot = { status: "disconnected", epoch: 0, signal: controller.signal }
  let snapshot: SessionSnapshot = token ? { ...initial, status: "connected" } : initial
  const listeners = new Set<() => void>()

  const move = (status: SessionStatus, next: string | null) => {
    controller.abort()
    controller = new AbortController()
    token = next
    snapshot = { status, epoch: snapshot.epoch + 1, signal: controller.signal }
    for (const listener of listeners) listener()
  }

  const forget = (status: SessionStatus) => {
    attempt((target) => target.removeItem(TOKEN_STORAGE_KEY))
    move(status, null)
  }

  return {
    subscribe(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    getSnapshot: () => snapshot,
    getServerSnapshot: () => initial,
    getToken: () => token,
    connect(value) {
      const trimmed = value.trim()
      if (!trimmed) return
      attempt((target) => target.setItem(TOKEN_STORAGE_KEY, trimmed))
      move("connected", trimmed)
    },
    clear: () => forget("disconnected"),
    unauthorized(epoch) {
      if (epoch === undefined || epoch === snapshot.epoch) forget("unauthorized")
    },
    release: () => move(snapshot.status, token),
  }
}
