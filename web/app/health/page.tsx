import type { Metadata } from "next"

import { HealthWorkspace } from "../../src/components/health/health-workspace"
import { WorkspaceShell } from "../../src/components/workspace-shell"

export const metadata: Metadata = { title: "System Health" }

export default function HealthPage() {
  return (
    <WorkspaceShell activeRoute="health">
      <header className="aurora-surface p-5 grid gap-2">
        <span className="aurora-meta-label">Operations</span>
        <h1 className="m-0 text-2xl font-extrabold">System health</h1>
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)] max-w-3xl">
          Database capacity, WAL checkpoint state, write-block history, host free disk space,
          agent fleet &amp; spool health, explicit ingest gaps, provider coverage, and Docker host
          endpoints.
        </p>
      </header>
      <HealthWorkspace />
    </WorkspaceShell>
  )
}
