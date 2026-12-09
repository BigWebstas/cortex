"use client"

import { Badge } from "@/components/ui/aurora/badge"
import { Button } from "@/components/ui/aurora/button"
import { Card, CardContent } from "@/components/ui/aurora/card"
import type { SavedInvestigation } from "../../lib/investigation-api"

export interface SavedInvestigationsBarProps {
  items: SavedInvestigation[]
  busy: boolean
  onOpen: (item: SavedInvestigation) => void
  onCopyLink: (item: SavedInvestigation) => void
  onDelete: (id: string) => void
}

export function SavedInvestigationsBar({
  items,
  busy,
  onOpen,
  onCopyLink,
  onDelete,
}: SavedInvestigationsBarProps) {
  if (items.length === 0) return null

  return (
    <Card elevated={false}>
      <CardContent className="p-3.5 grid gap-2" aria-label="Pinned investigations">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="aurora-meta-label">Pinned investigations ({items.length})</span>
        </div>
        <ul className="m-0 p-0 list-none grid gap-2">
          {items.map((item) => (
            <li
              key={item.id}
              className="flex flex-wrap items-center justify-between gap-2 rounded border border-[var(--aurora-border-default)] px-3 py-2"
            >
              <div className="grid gap-0.5 min-w-0">
                <strong className="text-sm truncate">{item.title}</strong>
                <div className="flex flex-wrap items-center gap-1.5 text-xs text-[var(--aurora-text-muted)]">
                  {item.host && <Badge tone="neutral">{item.host}</Badge>}
                  {item.since && (
                    <span className="aurora-mono">
                      since {item.since}
                      {item.until ? ` → ${item.until}` : ""}
                    </span>
                  )}
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                <Button type="button" size="sm" variant="aurora" disabled={busy} onClick={() => onOpen(item)}>
                  Open
                </Button>
                <Button type="button" size="sm" variant="neutral" onClick={() => onCopyLink(item)}>
                  Copy link
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="neutral"
                  disabled={busy}
                  onClick={() => onDelete(item.id)}
                >
                  Unpin
                </Button>
              </div>
            </li>
          ))}
        </ul>
      </CardContent>
    </Card>
  )
}
