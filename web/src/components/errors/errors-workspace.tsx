"use client"

import { type FormEvent, useCallback, useEffect, useState } from "react"

import { Badge, type BadgeTone } from "@/components/ui/aurora/badge"
import { Banner } from "@/components/ui/aurora/banner"
import { Button } from "@/components/ui/aurora/button"
import { Card, CardContent } from "@/components/ui/aurora/card"
import { Input } from "@/components/ui/aurora/input"
import {
  ERROR_LIST_LIMIT,
  type ErrorSignature,
  type ErrorSignatureList,
  ErrorsApiError,
  MAX_NOTES_CHARS,
  changeAcknowledgement,
  listErrorSignatures,
} from "../../lib/errors/api"
import { AuthProvider, useAuth } from "../../lib/observatory/auth-context"
import { LoadError, Toggle, When } from "../observatory/shared"
import { TokenUsername } from "../token-username"

const SEVERITY_TONES: Record<string, BadgeTone> = {
  emerg: "error",
  alert: "error",
  crit: "error",
  err: "error",
  warning: "warn",
}

export function ErrorsWorkspace() {
  return (
    <AuthProvider>
      <ErrorsSession />
    </AuthProvider>
  )
}

function ErrorsSession() {
  const { session, snapshot } = useAuth()
  const connected = snapshot.status === "connected"

  const handleConnect = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const form = event.currentTarget
    const token = new FormData(form).get("token")
    // Empty the field so the token does not stay in the page.
    form.reset()
    session.connect(typeof token === "string" ? token : "")
  }

  return (
    <>
      {snapshot.status === "unauthorized" && (
        <Banner
          variant="error"
          description="Token rejected. The token was cleared. Enter a valid CORTEX_API_TOKEN to reconnect."
        />
      )}
      <Card>
        <CardContent className="p-5">
          {connected ? (
            <Button type="button" onClick={() => session.clear()}>
              Clear token
            </Button>
          ) : (
            <form className="flex flex-col gap-2 sm:flex-row sm:items-end" onSubmit={handleConnect}>
              <TokenUsername />
              <label className="grid gap-1 text-sm" htmlFor="errors-token">
                Bearer token
                <Input id="errors-token" name="token" type="password" autoComplete="current-password" />
              </label>
              <Button type="submit" variant="aurora">
                Connect
              </Button>
            </form>
          )}
        </CardContent>
      </Card>
      {/* Remounting per epoch drops loaded rows and the admin token with the session. */}
      {connected && <SignatureList key={snapshot.epoch} />}
    </>
  )
}

function SignatureList() {
  const { session, snapshot } = useAuth()
  const { epoch, signal } = snapshot
  const [includeAcked, setIncludeAcked] = useState(false)
  const [revision, setRevision] = useState(0)
  const [result, setResult] = useState<{ key: string; data?: ErrorSignatureList; error?: string } | null>(null)
  const [adminToken, setAdminToken] = useState("")
  const [pending, setPending] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const key = `${includeAcked}:${revision}`

  useEffect(() => {
    const token = session.getToken()
    if (!token) return
    const controller = new AbortController()
    const abort = () => controller.abort()
    signal.addEventListener("abort", abort)
    listErrorSignatures(token, includeAcked, controller.signal)
      .then((data) => {
        if (!controller.signal.aborted) setResult({ key, data })
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return
        if (error instanceof ErrorsApiError && (error.status === 401 || error.status === 403)) {
          session.unauthorized(epoch)
        } else {
          setResult({ key, error: error instanceof Error ? error.message : "Request failed" })
        }
      })
    return () => {
      signal.removeEventListener("abort", abort)
      controller.abort()
    }
  }, [session, epoch, signal, includeAcked, key])

  const refresh = useCallback(() => setRevision((value) => value + 1), [])

  const change = async (signature: ErrorSignature, note: string) => {
    const token = session.getToken()
    if (!token || !adminToken.trim()) return
    setPending(signature.signature_hash)
    setActionError(null)
    try {
      await changeAcknowledgement(
        token,
        adminToken.trim(),
        {
          signatureHash: signature.signature_hash,
          action: signature.acknowledged_at ? "unack" : "ack",
          note,
        },
        signal,
      )
      refresh()
    } catch (error) {
      if (signal.aborted) return
      if (error instanceof ErrorsApiError && error.status === 401) {
        session.unauthorized(epoch)
        return
      }
      setActionError(error instanceof Error ? error.message : "Request failed")
    } finally {
      setPending(null)
    }
  }

  const loading = result?.key !== key
  const data = result?.data

  return (
    <>
      <Card>
        <CardContent className="p-5 grid gap-3">
          <div className="flex flex-wrap items-center gap-2">
            <Toggle pressed={includeAcked} onToggle={() => setIncludeAcked((value) => !value)}>
              Show acknowledged
            </Toggle>
            <Button type="button" size="sm" onClick={refresh} disabled={loading}>
              Refresh
            </Button>
            <span className="text-[13px] text-[var(--aurora-text-muted)]" role="status">
              {loading ? "Loading…" : data ? `${data.signatures.length} shown` : ""}
            </span>
          </div>
          <label className="grid gap-1 text-sm max-w-sm" htmlFor="errors-admin-token">
            Admin token (needed to acknowledge)
            <Input
              id="errors-admin-token"
              type="password"
              autoComplete="new-password"
              value={adminToken}
              onChange={(event) => setAdminToken(event.target.value)}
            />
          </label>
        </CardContent>
      </Card>

      {actionError && <Banner variant="error" description={`Could not update. ${actionError}`} />}
      {!loading && result?.error && <LoadError message={result.error} onRetry={refresh} />}
      {data && (data.candidate_window_truncated || data.signatures.length >= ERROR_LIST_LIMIT) && (
        <Banner
          variant="warn"
          description="This list is partial. More signatures may exist than are shown."
        />
      )}
      {data && data.filtered_count > 0 && (
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
          {data.filtered_count} routine warnings hidden by the server noise filter.
        </p>
      )}
      {!loading && data && data.signatures.length === 0 && (
        <Card>
          <CardContent className="p-5">
            {includeAcked ? "No error signatures found." : "No unacknowledged error signatures found."}
          </CardContent>
        </Card>
      )}
      {data && data.signatures.length > 0 && (
        <ul className="m-0 p-0 list-none grid gap-3" aria-label="Error signatures">
          {data.signatures.map((signature) => (
            <li key={signature.signature_hash}>
              <SignatureCard
                signature={signature}
                canChange={adminToken.trim() !== "" && pending === null && !loading}
                onChange={change}
              />
            </li>
          ))}
        </ul>
      )}
    </>
  )
}

function SignatureCard({
  signature,
  canChange,
  onChange,
}: {
  signature: ErrorSignature
  canChange: boolean
  onChange: (signature: ErrorSignature, note: string) => void
}) {
  const [note, setNote] = useState("")
  const acked = signature.acknowledged_at !== null
  const noteId = `note-${signature.signature_hash}`

  return (
    <Card>
      <CardContent className="p-5 grid gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <Badge tone={SEVERITY_TONES[signature.severity] ?? "neutral"}>{signature.severity}</Badge>
          {acked && <Badge tone="success">Acknowledged</Badge>}
          <span className="aurora-mono">
            {signature.sample_hostname}
            {signature.sample_app_name ? ` · ${signature.sample_app_name}` : ""}
          </span>
        </div>
        <h2 className="m-0 text-sm font-bold break-words">{signature.template}</h2>
        <p className="m-0 aurora-mono break-words text-[var(--aurora-text-muted)]">
          {signature.sample_message}
        </p>
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
          {signature.total_count} total · {signature.count_last_1h} in the last hour · first seen{" "}
          <When value={signature.first_seen_at} /> · last seen <When value={signature.last_seen_at} />
        </p>
        <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
          <label className="grid gap-1 text-sm sm:flex-1" htmlFor={noteId}>
            {acked ? "Reason (optional)" : "Note (optional)"}
            <Input
              id={noteId}
              maxLength={MAX_NOTES_CHARS}
              value={note}
              onChange={(event) => setNote(event.target.value)}
            />
          </label>
          <Button
            type="button"
            variant={acked ? "neutral" : "aurora"}
            disabled={!canChange}
            onClick={() => onChange(signature, note)}
          >
            {acked ? "Unacknowledge" : "Acknowledge"}
          </Button>
        </div>
      </CardContent>
    </Card>
  )
}
