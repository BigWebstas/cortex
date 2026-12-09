"use client"

import { type FormEvent, useCallback, useEffect, useState } from "react"

import { Banner } from "@/components/ui/aurora/banner"
import { Button } from "@/components/ui/aurora/button"
import { Card, CardContent } from "@/components/ui/aurora/card"
import { Input } from "@/components/ui/aurora/input"
import {
  HealthApiError,
  type SystemHealthResponse,
  getSystemHealth,
} from "../../lib/health/api"
import { AuthProvider, useAuth } from "../../lib/observatory/auth-context"
import { LoadError, When } from "../observatory/shared"
import { TokenUsername } from "../token-username"
import { DatabaseHealthCard } from "./database-health-card"
import { DockerHostsPanel } from "./docker-hosts-panel"
import { FleetDiskPanel } from "./fleet-disk-panel"
import { GapsAndLossesPanel, SourceCoveragePanel } from "./gaps-and-coverage-panel"

export function HealthWorkspace() {
  return (
    <AuthProvider>
      <HealthSession />
    </AuthProvider>
  )
}

function HealthSession() {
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
              <label className="grid gap-1 text-sm" htmlFor="health-token">
                Bearer token
                <Input id="health-token" name="token" type="password" autoComplete="current-password" />
              </label>
              <Button type="submit" variant="aurora">
                Connect
              </Button>
            </form>
          )}
        </CardContent>
      </Card>
      {connected && <HealthDashboard key={snapshot.epoch} />}
    </>
  )
}

function HealthDashboard() {
  const { session, snapshot } = useAuth()
  const { epoch, signal } = snapshot
  const [revision, setRevision] = useState(0)
  const [result, setResult] = useState<{
    revision: number
    data?: SystemHealthResponse
    error?: string
  } | null>(null)

  useEffect(() => {
    const token = session.getToken()
    if (!token) return
    const controller = new AbortController()
    const abort = () => controller.abort()
    signal.addEventListener("abort", abort)
    getSystemHealth(token, controller.signal)
      .then((data) => {
        if (!controller.signal.aborted) setResult({ revision, data })
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return
        if (error instanceof HealthApiError && (error.status === 401 || error.status === 403)) {
          session.unauthorized(epoch)
        } else {
          setResult({
            revision,
            error: error instanceof Error ? error.message : "Request failed",
          })
        }
      })
    return () => {
      signal.removeEventListener("abort", abort)
      controller.abort()
    }
  }, [session, epoch, signal, revision])

  const refresh = useCallback(() => setRevision((v) => v + 1), [])
  const loading = result?.revision !== revision
  const data = result?.data

  return (
    <div className="grid gap-5">
      <div className="flex flex-wrap items-center gap-3">
        <Button type="button" size="sm" onClick={refresh} disabled={loading}>
          Refresh
        </Button>
        <span className="text-[13px] text-[var(--aurora-text-muted)]" role="status">
          {loading ? (
            "Loading system health…"
          ) : data ? (
            <>
              Snapshot from <When value={data.generated_at} />
            </>
          ) : (
            ""
          )}
        </span>
      </div>

      {!loading && result?.error && <LoadError message={result.error} onRetry={refresh} />}

      {data && (
        <>
          <DatabaseHealthCard database={data.database} />
          <FleetDiskPanel fleet={data.fleet} />
          <GapsAndLossesPanel summary={data.gaps_and_losses} />
          <SourceCoveragePanel matrix={data.source_coverage} />
          <DockerHostsPanel summary={data.docker_hosts} />
        </>
      )}
    </div>
  )
}
