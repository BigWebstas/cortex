<#
.SYNOPSIS
Installs the Cortex host agent on Windows and points Claude Code telemetry at the same server.

.DESCRIPTION
Run it as the Windows user whose coding sessions should be collected. No administrator
rights are needed: everything is installed under that user's profile.

  1. Checks the server and the ingest token (CORTEX_TOKEN on the server).
  2. Gets cortex.exe from a GitHub release, or from a local package, and verifies its SHA-256.
  3. Installs the agent as the "CortexHeartbeatAgent" scheduled task, which starts at logon
     and sends host heartbeats and AI transcripts.
  4. Adds OpenTelemetry settings to Claude Code. Prompt and tool content stay off.

Docker, journal, shell history and agent command collection are not configured.

The Windows agent needs v3.18.19-web or a later build. Upstream 3.18.1 has no Windows
service support, and v3.18.18-web rejects Windows paths.

.PARAMETER Server
Cortex address, for example https://cortex.example.com

.PARAMETER TokenFile
File holding the ingest token. Without it, CORTEX_HEARTBEAT_TOKEN is used, or you are asked.

.PARAMETER Package
A downloaded cortex-windows-x86_64.zip, with its .sha256 file beside it. Nothing is downloaded.

.PARAMETER Version
Release tag to download from -Repo.

.PARAMETER Binary
An already installed cortex.exe to use instead of installing one.

.PARAMETER AllowHttp
Permit a plain http:// server. The token and transcripts then cross the network unencrypted.

.PARAMETER Force
Replace Claude Code telemetry settings that point somewhere else.

.PARAMETER Remove
Remove the agent task and the telemetry settings this script added.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File .\Deploy-CortexAgent.ps1 -Server https://cortex.example.com

.EXAMPLE
powershell -ExecutionPolicy Bypass -File .\Deploy-CortexAgent.ps1 -Server https://cortex.example.com -TokenFile C:\secure\cortex-token.txt
#>
[CmdletBinding()]
param(
    [string]$Server,
    [string]$TokenFile,
    [string]$Version = 'v3.18.19-web',
    [string]$Repo = 'BigWebstas/cortex',
    [string]$Package,
    [string]$Binary,
    [switch]$AllowHttp,
    [switch]$SkipTelemetry,
    [switch]$Force,
    [switch]$Remove,
    [switch]$DryRun
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$script:TelemetryKeys = @(
    'CLAUDE_CODE_ENABLE_TELEMETRY',
    'OTEL_METRICS_EXPORTER',
    'OTEL_LOGS_EXPORTER',
    'OTEL_EXPORTER_OTLP_PROTOCOL',
    'OTEL_EXPORTER_OTLP_ENDPOINT',
    'OTEL_METRICS_INCLUDE_ACCOUNT_UUID'
)

function Get-ProfileRoot {
    if ($env:USERPROFILE) { return $env:USERPROFILE }
    return $HOME
}

function Resolve-ServerUrl {
    param([string]$Url, [bool]$PermitHttp)
    if (-not $Url) { throw 'Pass -Server, for example -Server https://cortex.example.com' }
    $parsed = $null
    if (-not [Uri]::TryCreate($Url.TrimEnd('/'), [UriKind]::Absolute, [ref]$parsed) -or
        @('http', 'https') -notcontains $parsed.Scheme) {
        throw "-Server must be an http:// or https:// address: $Url"
    }
    if ($parsed.AbsolutePath -ne '/' -or $parsed.Query -or $parsed.UserInfo) {
        throw '-Server must be only a scheme, host and optional port'
    }
    if ($parsed.Scheme -eq 'http' -and -not $parsed.IsLoopback -and -not $PermitHttp) {
        throw 'Plain HTTP exposes the token and transcripts. Use https://, or add -AllowHttp on a network you trust.'
    }
    return $parsed.GetLeftPart([UriPartial]::Authority)
}

function Read-IngestToken {
    param([string]$Path)
    if ($Path) {
        $token = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $Path).ProviderPath)
    } elseif ($env:CORTEX_HEARTBEAT_TOKEN) {
        $token = $env:CORTEX_HEARTBEAT_TOKEN
    } else {
        $secure = Read-Host -Prompt 'Cortex ingest token (CORTEX_TOKEN)' -AsSecureString
        $pointer = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
        try { $token = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($pointer) }
        finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($pointer) }
    }
    $token = "$token".Trim()
    if (-not $token -or $token -match '\s') { throw 'The ingest token is empty or contains spaces or line breaks' }
    return $token
}

function Test-CortexServer {
    param([string]$Url, [string]$Token)
    try { $null = Invoke-WebRequest -Uri "$Url/health" -UseBasicParsing -TimeoutSec 20 }
    catch { throw "Cannot reach $Url/health: $($_.Exception.Message)" }
    # An empty OTLP export stores nothing and succeeds only with a valid ingest token.
    try {
        $null = Invoke-WebRequest -Uri "$Url/v1/metrics" -Method Post -UseBasicParsing -TimeoutSec 20 `
            -ContentType 'application/x-protobuf' -Body ([byte[]]@()) `
            -Headers @{ Authorization = "Bearer $Token" }
    } catch { throw "The server refused the ingest token: $($_.Exception.Message)" }
}

function Expand-CortexPackage {
    param([string]$Zip, [string]$Destination, [string]$Work)
    if (-not (Test-Path -LiteralPath "$Zip.sha256")) { throw "Checksum file not found: $Zip.sha256" }
    $expected = (([IO.File]::ReadAllText("$Zip.sha256")).Trim() -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -LiteralPath $Zip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($expected -notmatch '^[a-f0-9]{64}$' -or $expected -ne $actual) { throw 'Checksum verification failed' }
    Expand-Archive -LiteralPath $Zip -DestinationPath $Work -Force
    $exe = Join-Path $Work 'cortex.exe'
    if (-not (Test-Path -LiteralPath $exe)) { throw 'The package has no cortex.exe' }
    $null = New-Item -ItemType Directory -Path (Split-Path -Parent $Destination) -Force
    Copy-Item -LiteralPath $exe -Destination $Destination -Force
}

function Install-CortexBinary {
    param([string]$Destination, [string]$Repository, [string]$Tag, [string]$LocalPackage)
    $work = Join-Path ([IO.Path]::GetTempPath()) ("cortex-agent-" + [Guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $work
    try {
        if ($LocalPackage) {
            $zip = (Resolve-Path -LiteralPath $LocalPackage).ProviderPath
        } else {
            $base = "https://github.com/$Repository/releases/download/$Tag/cortex-windows-x86_64.zip"
            $zip = Join-Path $work 'cortex.zip'
            Write-Host "Downloading $base"
            # The progress bar makes large downloads very slow in Windows PowerShell 5.1.
            $ProgressPreference = 'SilentlyContinue'
            try {
                Invoke-WebRequest -Uri $base -OutFile $zip -UseBasicParsing
                Invoke-WebRequest -Uri "$base.sha256" -OutFile "$zip.sha256" -UseBasicParsing
            } catch {
                throw "Cannot download ${base}: $($_.Exception.Message) Download the package yourself and pass -Package."
            }
        }
        Expand-CortexPackage -Zip $zip -Destination $Destination -Work $work
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Invoke-AgentSetup {
    param([string]$Exe, [string]$Action, [hashtable]$Settings)
    # The settings, including the token, exist only in this process while setup runs.
    $previous = @{}
    foreach ($name in $Settings.Keys) {
        $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
        [Environment]::SetEnvironmentVariable($name, $Settings[$name], 'Process')
    }
    try {
        & $Exe setup heartbeatagent $Action
        if ($LASTEXITCODE -ne 0) { throw "cortex setup heartbeatagent $Action failed with exit code $LASTEXITCODE" }
    } finally {
        foreach ($name in $previous.Keys) {
            [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process')
        }
    }
}

function Write-Utf8File {
    param([string]$Path, [string]$Content)
    $null = New-Item -ItemType Directory -Path (Split-Path -Parent $Path) -Force
    [IO.File]::WriteAllText($Path, $Content, (New-Object Text.UTF8Encoding($false)))
}

function Write-HeadersHelper {
    param([string]$Path)
    # Reads the agent's own token at run time, so Claude Code settings hold no secret.
    $content = @'
# Prints the OTLP authorization header for Claude Code, using the Cortex agent's token.
$ErrorActionPreference = 'Stop'
$envFile = Join-Path $PSScriptRoot 'heartbeat-agent.env'
$line = Get-Content -LiteralPath $envFile | Where-Object { $_ -like 'CORTEX_HEARTBEAT_TOKEN=*' } | Select-Object -First 1
if (-not $line) { [Console]::Error.WriteLine('no Cortex token found'); exit 1 }
$token = $line.Substring($line.IndexOf('=') + 1).Trim().Trim('"', "'")
@{ Authorization = "Bearer $token" } | ConvertTo-Json -Compress
'@
    Write-Utf8File -Path $Path -Content $content
}

function Read-ClaudeSettings {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return New-Object PSObject }
    $text = [IO.File]::ReadAllText($Path)
    if (-not $text.Trim()) { return New-Object PSObject }
    # The parser's message can quote the file, which may hold secrets, so it is not shown.
    try { $parsed = $text | ConvertFrom-Json }
    catch { throw "$Path is not valid JSON. Fix it, or rerun with -SkipTelemetry." }
    if ($parsed -isnot [Management.Automation.PSCustomObject]) { throw "$Path must contain a JSON object" }
    return $parsed
}

function Get-Property {
    param($Object, [string]$Name)
    $property = $Object.PSObject.Properties[$Name]
    if ($property) { return $property.Value }
    return $null
}

function Set-Property {
    param($Object, [string]$Name, $Value)
    $Object | Add-Member -NotePropertyName $Name -NotePropertyValue $Value -Force
}

function Save-ClaudeSettings {
    param([string]$Path, $Settings)
    if (Test-Path -LiteralPath $Path) {
        $stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
        Copy-Item -LiteralPath $Path -Destination "$Path.bak-$stamp" -Force
        Write-Host "Backed up Claude Code settings to $Path.bak-$stamp"
    }
    Write-Utf8File -Path $Path -Content (($Settings | ConvertTo-Json -Depth 100) + "`n")
}

function Get-HelperCommand {
    param([string]$HelperPath)
    return "powershell -NoProfile -ExecutionPolicy Bypass -File `"$HelperPath`""
}

function Assert-TelemetryIsFree {
    param($Settings, [string]$Url, [string]$HelperPath, [bool]$Replace)
    if ($Replace) { return }
    $environment = Get-Property $Settings 'env'
    if ($environment) {
        $endpoint = Get-Property $environment 'OTEL_EXPORTER_OTLP_ENDPOINT'
        if ($endpoint -and $endpoint -ne $Url) {
            throw "Claude Code already sends telemetry to $endpoint. Rerun with -Force to replace it, or -SkipTelemetry."
        }
    }
    $helper = Get-Property $Settings 'otelHeadersHelper'
    if ($helper -and $helper -ne (Get-HelperCommand $HelperPath)) {
        throw 'Claude Code already has an otelHeadersHelper. Rerun with -Force to replace it, or -SkipTelemetry.'
    }
}

function Set-ClaudeTelemetry {
    param([string]$SettingsPath, [string]$HelperPath, [string]$Url, [bool]$Replace)
    $settings = Read-ClaudeSettings $SettingsPath
    Assert-TelemetryIsFree $settings $Url $HelperPath $Replace
    $environment = Get-Property $settings 'env'
    if (-not $environment) { $environment = New-Object PSObject }
    $values = @{
        CLAUDE_CODE_ENABLE_TELEMETRY      = '1'
        OTEL_METRICS_EXPORTER             = 'otlp'
        OTEL_LOGS_EXPORTER                = 'otlp'
        OTEL_EXPORTER_OTLP_PROTOCOL       = 'http/protobuf'
        OTEL_EXPORTER_OTLP_ENDPOINT       = $Url
        OTEL_METRICS_INCLUDE_ACCOUNT_UUID = 'false'
    }
    foreach ($name in $script:TelemetryKeys) { Set-Property $environment $name $values[$name] }
    Set-Property $settings 'env' $environment
    Set-Property $settings 'otelHeadersHelper' (Get-HelperCommand $HelperPath)
    Write-HeadersHelper $HelperPath
    Save-ClaudeSettings $SettingsPath $settings
}

function Remove-ClaudeTelemetry {
    param([string]$SettingsPath, [string]$HelperPath)
    if (Test-Path -LiteralPath $SettingsPath) {
        $settings = Read-ClaudeSettings $SettingsPath
        # Only undo what points at this script's helper; leave anyone else's setup alone.
        if ((Get-Property $settings 'otelHeadersHelper') -eq (Get-HelperCommand $HelperPath)) {
            $settings.PSObject.Properties.Remove('otelHeadersHelper')
            $environment = Get-Property $settings 'env'
            if ($environment) {
                foreach ($name in $script:TelemetryKeys) { $environment.PSObject.Properties.Remove($name) }
            }
            Save-ClaudeSettings $SettingsPath $settings
        }
    }
    Remove-Item -LiteralPath $HelperPath -Force -ErrorAction SilentlyContinue
}

function Invoke-Deployment {
    $root = Get-ProfileRoot
    $exe = if ($Binary) { $Binary } else { Join-Path $root '.local\bin\cortex.exe' }
    $helper = Join-Path (Join-Path $root '.cortex') 'otel-headers.ps1'
    $claudeDir = if ($env:CLAUDE_CONFIG_DIR) { $env:CLAUDE_CONFIG_DIR } else { Join-Path $root '.claude' }
    $settingsPath = Join-Path $claudeDir 'settings.json'

    if ($env:OS -ne 'Windows_NT') { throw 'This script is for Windows' }
    if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { throw 'Only 64-bit x86 Windows is supported' }
    # Windows PowerShell 5.1 does not offer TLS 1.2 by default on older systems.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    # The scheduled task runs with HOME set to the profile; setup must agree.
    $env:HOME = $root

    if ($Remove) {
        if ($DryRun) { Write-Host "Would remove the agent task and telemetry settings for $root"; return }
        if (Test-Path -LiteralPath $exe) { Invoke-AgentSetup -Exe $exe -Action remove -Settings @{} }
        else { Write-Warning "$exe not found; the agent task was not removed" }
        Remove-ClaudeTelemetry -SettingsPath $settingsPath -HelperPath $helper
        Write-Host 'Removed. The token and checkpoints remain in the .cortex folder; delete it to forget them.'
        return
    }

    $url = Resolve-ServerUrl -Url $Server -PermitHttp $AllowHttp.IsPresent
    if ($Package -and $Binary) { throw 'Use either -Package or -Binary' }
    if ($Package -and -not (Test-Path -LiteralPath $Package)) { throw "-Package not found: $Package" }
    # Setup looks for a file with this name beside itself, then on PATH.
    if ($Binary -and (Split-Path -Leaf $Binary) -ne 'cortex.exe') { throw '-Binary must name a file called cortex.exe' }
    # Fail on a settings conflict before anything is changed.
    if (-not $SkipTelemetry) {
        Assert-TelemetryIsFree (Read-ClaudeSettings $settingsPath) $url $helper $Force.IsPresent
    }
    if ($DryRun) {
        $source = if ($Binary) { 'the existing binary' } elseif ($Package) { $Package } else { "release $Version of $Repo" }
        Write-Host "Would install the agent for $url as $exe from $source"
        if (-not $SkipTelemetry) { Write-Host "Would add Claude Code telemetry to $settingsPath" }
        return
    }

    $token = Read-IngestToken -Path $TokenFile
    Write-Host "Checking $url"
    Test-CortexServer -Url $url -Token $token

    if ($Binary) {
        if (-not (Test-Path -LiteralPath $exe)) { throw "-Binary not found: $exe" }
    } else {
        Install-CortexBinary -Destination $exe -Repository $Repo -Tag $Version -LocalPackage $Package
    }

    $plainHttp = if ($url.StartsWith('http://')) { 'true' } else { 'false' }
    Write-Host 'Installing the agent task'
    Invoke-AgentSetup -Exe $exe -Action install -Settings @{
        CORTEX_HEARTBEAT_TARGET                 = $url
        CORTEX_HEARTBEAT_TOKEN                  = $token
        CORTEX_AGENT_AI_TRANSCRIPT_FORWARD      = 'true'
        CORTEX_AGENT_ALLOW_TRUSTED_OVERLAY_HTTP = $plainHttp
    }

    if (-not $SkipTelemetry) {
        Set-ClaudeTelemetry -SettingsPath $settingsPath -HelperPath $helper -Url $url -Replace $Force.IsPresent
        Write-Host 'Claude Code telemetry configured. Restart open Claude Code sessions.'
    }
    Write-Host "Done. Check later with: & '$exe' setup heartbeatagent check"
}

# Dot-sourcing loads the functions without deploying, for testing.
if ($MyInvocation.InvocationName -ne '.') { Invoke-Deployment }
