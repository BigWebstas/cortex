import type { Metadata } from "next"

import { ErrorsWorkspace } from "../../src/components/errors/errors-workspace"
import { WorkspaceShell } from "../../src/components/workspace-shell"

export const metadata: Metadata = { title: "Errors" }

export default function ErrorsPage() {
  return (
    <WorkspaceShell activeRoute="errors">
      <header className="aurora-surface p-5 grid gap-2">
        <span className="aurora-meta-label">Triage</span>
        <h1 className="m-0 text-2xl font-extrabold">Unacknowledged errors</h1>
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)] max-w-2xl">
          Recurring error and warning signatures that nobody has acknowledged yet, most recently
          seen first.
        </p>
      </header>
      <ErrorsWorkspace />
    </WorkspaceShell>
  )
}
