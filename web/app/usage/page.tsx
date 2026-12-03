import type { Metadata } from "next"

import { UsageWorkspace } from "../../src/components/usage/usage-workspace"
import { WorkspaceShell } from "../../src/components/workspace-shell"

export const metadata: Metadata = { title: "Usage" }

export default function UsagePage() {
  return (
    <WorkspaceShell activeRoute="usage">
      <header className="aurora-surface p-5 grid gap-2">
        <span className="aurora-meta-label">Telemetry</span>
        <h1 className="m-0 text-2xl font-extrabold">Claude Code and Antigravity usage</h1>
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)] max-w-2xl">
          Claude Code tokens and cost come from the metrics it sends to Cortex; costs are its own
          estimates, not a bill, and subscription plan limits are not shown. Antigravity tokens come
          from its transcripts, forwarded by the Cortex agent. Antigravity reports no cost.
        </p>
      </header>
      <UsageWorkspace />
    </WorkspaceShell>
  )
}
