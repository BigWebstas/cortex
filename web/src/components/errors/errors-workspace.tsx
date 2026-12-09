"use client"

import Link from "next/link"
import { type FormEvent, useCallback, useEffect, useMemo, useState } from "react"

import { Badge, type BadgeTone } from "@/components/ui/aurora/badge"
import { Banner } from "@/components/ui/aurora/banner"
import { Button } from "@/components/ui/aurora/button"
import { Card, CardContent } from "@/components/ui/aurora/card"
import { Input } from "@/components/ui/aurora/input"
import {
  ERROR_LIST_LIMIT,
  type ErrorSignature,
  type ErrorSignatureGroup,
  type ErrorSignatureList,
  ErrorsApiError,
  MAX_NOTES_CHARS,
  SNOOZE_PRESETS,
  ackOrSnoozePattern,
  buildInvestigateLogsHref,
  changeAcknowledgement,
  groupErrorSignatures,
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
  const [groupRepeats, setGroupRepeats] = useState(true)
  const [revision, setRevision] = useState(0)
  const [result, setResult] = useState<{ key: string; data?: ErrorSignatureList; error?: string } | null>(null)
  const [adminToken, setAdminToken] = useState("")
  const [patternText, setPatternText] = useState("")
  const [patternSnoozeMinutes, setPatternSnoozeMinutes] = useState<number | "ack">(1440)
  const [pending, setPending] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [actionNotice, setActionNotice] = useState<string | null>(null)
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
    setActionNotice(null)
    try {
      await changeAcknowledgement(
        token,
        adminToken.trim(),
        {
          signatureHash: signature.signature_hash,
          action: signature.acknowledged_at || signature.snoozed_until ? "unack" : "ack",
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

  const applyPatternAction = async (
    target: { pattern?: string; signatureHashes?: string[] },
    snoozeMinutes?: number,
    note?: string,
  ) => {
    const token = session.getToken()
    if (!token || !adminToken.trim()) return
    setPending("pattern")
    setActionError(null)
    setActionNotice(null)
    try {
      const outcome = await ackOrSnoozePattern(
        token,
        adminToken.trim(),
        {
          pattern: target.pattern,
          signatureHashes: target.signatureHashes,
          snoozeMinutes,
          note,
        },
        signal,
      )
      setActionNotice(
        outcome.snoozed_until
          ? `Snoozed ${outcome.matched_count} signature(s) until ${outcome.snoozed_until}.`
          : `Acknowledged ${outcome.matched_count} matching signature(s).`,
      )
      if (target.pattern) setPatternText("")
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
  const groups = useMemo(
    () => (data ? groupErrorSignatures(data.signatures) : []),
    [data],
  )
  const canMutate = adminToken.trim() !== "" && pending === null && !loading

  return (
    <>
      <Card>
        <CardContent className="p-5 grid gap-4">
          <div className="flex flex-wrap items-center gap-2">
            <Toggle pressed={includeAcked} onToggle={() => setIncludeAcked((value) => !value)}>
              Show acknowledged &amp; snoozed
            </Toggle>
            <Toggle pressed={groupRepeats} onToggle={() => setGroupRepeats((value) => !value)}>
              Group repeats
            </Toggle>
            <Button type="button" size="sm" onClick={refresh} disabled={loading}>
              Refresh
            </Button>
            <span className="text-[13px] text-[var(--aurora-text-muted)]" role="status">
              {loading
                ? "Loading…"
                : data
                  ? groupRepeats
                    ? `${groups.length} groups (${data.signatures.length} signatures)`
                    : `${data.signatures.length} shown`
                  : ""}
            </span>
          </div>

          <div className="grid gap-3 lg:grid-cols-2">
            <label className="grid gap-1 text-sm" htmlFor="errors-admin-token">
              Admin token (needed to acknowledge)
              <Input
                id="errors-admin-token"
                type="password"
                autoComplete="new-password"
                value={adminToken}
                onChange={(event) => setAdminToken(event.target.value)}
              />
            </label>

            <form
              className="grid gap-2"
              onSubmit={(event) => {
                event.preventDefault()
                if (!patternText.trim() || !canMutate) return
                void applyPatternAction(
                  { pattern: patternText.trim() },
                  patternSnoozeMinutes === "ack" ? undefined : patternSnoozeMinutes,
                )
              }}
            >
              <label className="grid gap-1 text-sm" htmlFor="errors-pattern-filter">
                Snooze or acknowledge by pattern (template substring)
                <Input
                  id="errors-pattern-filter"
                  placeholder="e.g. connection reset by peer"
                  value={patternText}
                  onChange={(event) => setPatternText(event.target.value)}
                />
              </label>
              <div className="flex flex-wrap items-center gap-1.5">
                <Toggle
                  pressed={patternSnoozeMinutes === "ack"}
                  onToggle={() => setPatternSnoozeMinutes("ack")}
                >
                  Permanent ack
                </Toggle>
                {SNOOZE_PRESETS.map((preset) => (
                  <Toggle
                    key={preset.minutes}
                    pressed={patternSnoozeMinutes === preset.minutes}
                    onToggle={() => setPatternSnoozeMinutes(preset.minutes)}
                  >
                    {preset.label}
                  </Toggle>
                ))}
                <Button
                  type="submit"
                  size="sm"
                  variant="aurora"
                  disabled={!canMutate || patternText.trim() === ""}
                >
                  Apply to pattern
                </Button>
              </div>
            </form>
          </div>
        </CardContent>
      </Card>

      {actionNotice && <Banner variant="success" description={actionNotice} />}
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

      {data && data.signatures.length > 0 && groupRepeats && (
        <ul className="m-0 p-0 list-none grid gap-3" aria-label="Error signatures">
          {groups.map((group) => (
            <li key={group.key}>
              {group.signatures.length === 1 ? (
                <SignatureCard
                  signature={group.signatures[0]}
                  canChange={canMutate}
                  onChange={change}
                  onSnooze={(sig, mins, note) =>
                    applyPatternAction({ signatureHashes: [sig.signature_hash] }, mins, note)
                  }
                />
              ) : (
                <GroupedSignatureCard
                  group={group}
                  canChange={canMutate}
                  onChangeSingle={change}
                  onApplyGroup={(hashes, mins, note) =>
                    applyPatternAction({ signatureHashes: hashes }, mins, note)
                  }
                />
              )}
            </li>
          ))}
        </ul>
      )}

      {data && data.signatures.length > 0 && !groupRepeats && (
        <ul className="m-0 p-0 list-none grid gap-3" aria-label="Error signatures">
          {data.signatures.map((signature) => (
            <li key={signature.signature_hash}>
              <SignatureCard
                signature={signature}
                canChange={canMutate}
                onChange={change}
                onSnooze={(sig, mins, note) =>
                  applyPatternAction({ signatureHashes: [sig.signature_hash] }, mins, note)
                }
              />
            </li>
          ))}
        </ul>
      )}
    </>
  )
}

function GroupedSignatureCard({
  group,
  canChange,
  onChangeSingle,
  onApplyGroup,
}: {
  group: ErrorSignatureGroup
  canChange: boolean
  onChangeSingle: (signature: ErrorSignature, note: string) => void
  onApplyGroup: (hashes: string[], snoozeMinutes?: number, note?: string) => void
}) {
  const [expanded, setExpanded] = useState(false)
  const [note, setNote] = useState("")
  const hashes = group.signatures.map((s) => s.signature_hash)
  const primary = group.signatures[0]

  return (
    <Card>
      <CardContent className="p-5 grid gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone={SEVERITY_TONES[group.severity] ?? "neutral"}>{group.severity}</Badge>
            <Badge tone="cyan">{group.signatures.length} grouped variants</Badge>
            <span className="aurora-mono text-xs">
              {group.hosts.join(", ")}
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Link
              href={buildInvestigateLogsHref(primary)}
              className="text-xs font-semibold underline text-[var(--aurora-accent-primary)]"
            >
              Surrounding logs
            </Link>
            <Button type="button" size="sm" variant="neutral" onClick={() => setExpanded((v) => !v)}>
              {expanded ? "Hide variants" : `Show ${group.signatures.length} variants`}
            </Button>
          </div>
        </div>

        <h2 className="m-0 text-sm font-bold break-words">{group.template}</h2>
        <p className="m-0 aurora-mono break-words text-[var(--aurora-text-muted)]">
          {primary.sample_message}
        </p>
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
          {group.totalCount} total across {group.hosts.length} host(s) · {group.countLast1h} in the
          last hour · first seen <When value={group.firstSeenAt} /> · last seen{" "}
          <When value={group.lastSeenAt} />
        </p>

        <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
          <label className="grid gap-1 text-sm sm:flex-1" htmlFor={`group-note-${primary.signature_hash}`}>
            Group note (optional)
            <Input
              id={`group-note-${primary.signature_hash}`}
              maxLength={MAX_NOTES_CHARS}
              value={note}
              onChange={(event) => setNote(event.target.value)}
            />
          </label>
          <div className="flex flex-wrap gap-1.5">
            <Button
              type="button"
              size="sm"
              variant="neutral"
              disabled={!canChange}
              onClick={() => onApplyGroup(hashes, 60, note)}
            >
              Snooze 1h
            </Button>
            <Button
              type="button"
              size="sm"
              variant="neutral"
              disabled={!canChange}
              onClick={() => onApplyGroup(hashes, 1440, note)}
            >
              Snooze 24h
            </Button>
            <Button
              type="button"
              variant="aurora"
              disabled={!canChange}
              onClick={() => onApplyGroup(hashes, undefined, note)}
            >
              Acknowledge all ({group.signatures.length})
            </Button>
          </div>
        </div>

        {expanded && (
          <div className="grid gap-2 pt-2 border-t border-[var(--aurora-border-default)]">
            {group.signatures.map((sig) => (
              <SignatureCard
                key={sig.signature_hash}
                signature={sig}
                canChange={canChange}
                onChange={onChangeSingle}
                onSnooze={(item, mins, n) => onApplyGroup([item.signature_hash], mins, n)}
              />
            ))}
          </div>
        )}
      </CardContent>
    </Card>
  )
}

function SignatureCard({
  signature,
  canChange,
  onChange,
  onSnooze,
}: {
  signature: ErrorSignature
  canChange: boolean
  onChange: (signature: ErrorSignature, note: string) => void
  onSnooze: (signature: ErrorSignature, minutes: number, note: string) => void
}) {
  const [note, setNote] = useState("")
  const acked = signature.acknowledged_at !== null
  const snoozed = Boolean(signature.snoozed_until)
  const noteId = `note-${signature.signature_hash}`

  return (
    <Card>
      <CardContent className="p-5 grid gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone={SEVERITY_TONES[signature.severity] ?? "neutral"}>{signature.severity}</Badge>
            {acked && <Badge tone="success">Acknowledged</Badge>}
            {snoozed && !acked && (
              <Badge tone="warn">
                Snoozed until <When value={signature.snoozed_until!} />
              </Badge>
            )}
            <span className="aurora-mono">
              {signature.sample_hostname}
              {signature.sample_app_name ? ` · ${signature.sample_app_name}` : ""}
            </span>
          </div>
          <Link
            href={buildInvestigateLogsHref(signature)}
            className="text-xs font-semibold underline text-[var(--aurora-accent-primary)]"
          >
            Surrounding logs
          </Link>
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
            {acked || snoozed ? "Reason (optional)" : "Note (optional)"}
            <Input
              id={noteId}
              maxLength={MAX_NOTES_CHARS}
              value={note}
              onChange={(event) => setNote(event.target.value)}
            />
          </label>
          <div className="flex flex-wrap gap-1.5">
            {!acked && (
              <Button
                type="button"
                size="sm"
                variant="neutral"
                disabled={!canChange}
                onClick={() => onSnooze(signature, 1440, note)}
              >
                Snooze 24h
              </Button>
            )}
            <Button
              type="button"
              variant={acked || snoozed ? "neutral" : "aurora"}
              disabled={!canChange}
              onClick={() => onChange(signature, note)}
            >
              {acked || snoozed ? "Unacknowledge" : "Acknowledge"}
            </Button>
          </div>
        </div>
      </CardContent>
    </Card>
  )
}
