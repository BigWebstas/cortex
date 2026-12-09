import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { brotliCompressSync, gzipSync } from "node:zlib"

const scriptPath = fileURLToPath(import.meta.url)
const webRoot = resolve(dirname(scriptPath), "..")
const outDir = resolve(webRoot, "out")

const ROUTE_BUDGETS = [
  {
    route: "/app/",
    htmlFile: "index.html",
    maxInitialJsGzipKiB: 250,
    forbiddenInitialMarkers: [],
  },
  {
    route: "/app/investigate/",
    htmlFile: "investigate/index.html",
    maxInitialJsGzipKiB: 350,
    forbiddenInitialMarkers: [],
  },
  {
    route: "/app/errors/",
    htmlFile: "errors/index.html",
    maxInitialJsGzipKiB: 350,
    forbiddenInitialMarkers: [],
  },
  {
    route: "/app/usage/",
    htmlFile: "usage/index.html",
    maxInitialJsGzipKiB: 350,
    forbiddenInitialMarkers: [],
  },
  {
    route: "/app/health/",
    htmlFile: "health/index.html",
    maxInitialJsGzipKiB: 350,
    forbiddenInitialMarkers: [],
  },
  {
    route: "/app/agents/",
    htmlFile: "agents/index.html",
    maxInitialJsGzipKiB: 350,
    forbiddenInitialMarkers: [
      {
        name: "eager-run-telemetry",
        marker: "Metrics, from loaded points",
        reason: "RunTelemetry must be dynamically imported, not bundled into initial /app/agents/ JS",
      },
    ],
  },
]

function parseArgs(argv) {
  let reportPath = null
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "--report" && argv[i + 1]) {
      reportPath = argv[i + 1]
      i += 1
    }
  }
  return { reportPath }
}

function measureRoute(spec) {
  const htmlPath = resolve(outDir, spec.htmlFile)
  const html = readFileSync(htmlPath, "utf8")
  const scriptSrcs = [
    ...new Set([...html.matchAll(/<script[^>]+src="(\/app\/_next\/static\/[^"]+\.js)"/g)].map((m) => m[1])),
  ]

  const chunks = []
  let rawBytes = 0
  let gzipBytes = 0
  let brotliBytes = 0
  const markerViolations = []

  for (const src of scriptSrcs) {
    const rel = src.replace(/^\/app\//, "")
    const full = resolve(outDir, rel)
    const buf = readFileSync(full)
    const gz = gzipSync(buf, { level: 9 }).length
    const br = brotliCompressSync(buf).length
    rawBytes += buf.length
    gzipBytes += gz
    brotliBytes += br
    chunks.push({
      path: rel,
      rawBytes: buf.length,
      gzipBytes: gz,
      brotliBytes: br,
    })

    const text = buf.toString("utf8")
    for (const check of spec.forbiddenInitialMarkers) {
      if (text.includes(check.marker)) {
        markerViolations.push({
          rule: check.name,
          chunk: rel,
          reason: check.reason,
        })
      }
    }
  }

  const gzipKiB = Number((gzipBytes / 1024).toFixed(2))
  const brotliKiB = Number((brotliBytes / 1024).toFixed(2))
  const rawKiB = Number((rawBytes / 1024).toFixed(2))
  const withinBudget = gzipKiB <= spec.maxInitialJsGzipKiB

  return {
    route: spec.route,
    scriptCount: chunks.length,
    rawBytes,
    gzipBytes,
    brotliBytes,
    rawKiB,
    gzipKiB,
    brotliKiB,
    maxInitialJsGzipKiB: spec.maxInitialJsGzipKiB,
    withinBudget,
    markerViolations,
    chunks,
  }
}

function main() {
  const { reportPath } = parseArgs(process.argv.slice(2))
  const manifest = JSON.parse(readFileSync(resolve(outDir, "cortex-assets.json"), "utf8"))
  const sourceMaps = (manifest.files ?? [])
    .map((entry) => entry.path ?? entry.request_path ?? "")
    .filter((p) => p.endsWith(".map"))

  const routes = ROUTE_BUDGETS.map(measureRoute)
  const failures = []
  if (sourceMaps.length > 0) {
    failures.push(`Source maps present in embed manifest: ${sourceMaps.join(", ")}`)
  }
  for (const r of routes) {
    if (!r.withinBudget) {
      failures.push(
        `${r.route}: initial JS gzip ${r.gzipKiB} KiB exceeds budget ${r.maxInitialJsGzipKiB} KiB`,
      )
    }
    for (const v of r.markerViolations) {
      failures.push(`${r.route}: ${v.rule} in ${v.chunk} (${v.reason})`)
    }
  }

  const report = {
    schema: 1,
    nextVersion: manifest.next_version ?? null,
    sourceMapCount: sourceMaps.length,
    routes,
    failures,
    passed: failures.length === 0,
  }

  if (reportPath) {
    const absReport = resolve(process.cwd(), reportPath)
    mkdirSync(dirname(absReport), { recursive: true })
    writeFileSync(absReport, `${JSON.stringify(report, null, 2)}\n`, "utf8")
  }

  for (const r of routes) {
    const status = r.withinBudget && r.markerViolations.length === 0 ? "PASS" : "FAIL"
    console.log(
      `[${status}] ${r.route} initial JS: ${r.gzipKiB} KiB gzip / ${r.brotliKiB} KiB br (${r.scriptCount} chunks, budget <= ${r.maxInitialJsGzipKiB} KiB)`,
    )
  }

  if (failures.length > 0) {
    for (const f of failures) console.error(`ERROR: ${f}`)
    process.exit(1)
  }
}

main()
