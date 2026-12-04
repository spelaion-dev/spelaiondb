<#
.SYNOPSIS
Runs the whole manual Windows smoke test (apps/desktop/e2e/smoke.mjs) for the checked-out
branch, and leaves the machine as it found it (SDB-620).

.DESCRIPTION
  scripts\full-smoke.ps1 [-NoBuild] [-KeepContainers] [-SkipH2WithoutJava17] [-BuildJobs N]
                         [-DryRun] [-RemoveKeptContainers] [smoke.mjs arguments...]

In order:
 1. Builds the frontend (npm run build), then the release e2e build of the app, the CLI and
    the plugin fetcher in one command (CONTRIBUTING.md), with CARGO_BUILD_JOBS=4 unless
    -BuildJobs or CARGO_BUILD_JOBS says otherwise, then fetches the pinned plugins into
    target/release. -NoBuild reuses what target/release has.
 2. Records every container, then starts testing/docker's default services and the profile
    services the smoke reaches (found from the host ports smoke.mjs names).
 3. Runs node e2e/smoke.mjs from apps/desktop with every argument this script does not know
    (--from, --only, --skip, --list, a screenshots folder), logging to target/full-smoke.
 4. Always, also after a failure or Ctrl+C: removes only the containers this run created, by
    service name, and the networks it created; stops again the containers it started that
    were stopped; removes only the %TEMP%\spelaion-e2e-* folders that appeared during the run.
    It never runs `docker compose down`.
 5. Prints a summary: build times, steps passed, the failing step and its error, the log, and
    what was removed.

-KeepContainers leaves the containers this run created up and records them in
target/full-smoke/kept.json, so several runs in a row start nothing again. The next run
without -KeepContainers removes them too; -RemoveKeptContainers removes them and does nothing
else.

-SkipH2WithoutJava17 adds --skip "H2 through the JDBC bridge" when `java -version` is missing
or older than 17 (the JDBC bridge needs Java 17).

-DryRun prints the plan (builds, services, removal rules, the smoke's command line and, through
smoke.mjs --list, the steps it would run) and changes nothing.

.EXAMPLE
powershell -NoProfile -File scripts\full-smoke.ps1
.EXAMPLE
powershell -NoProfile -File scripts\full-smoke.ps1 -NoBuild -KeepContainers --from "direct PostgreSQL"
.EXAMPLE
powershell -NoProfile -File scripts\full-smoke.ps1 -SkipH2WithoutJava17 -DryRun
#>
# Pure ASCII on purpose: Windows PowerShell 5.1 reads a UTF-8 file without a BOM as the ANSI
# code page. Arguments are not affected: they arrive as UTF-16 and go to node through
# CreateProcessW, so a step name with a non-ASCII character reaches smoke.mjs intact.
[CmdletBinding()]
param(
    [switch]$NoBuild,
    [switch]$KeepContainers,
    [switch]$SkipH2WithoutJava17,
    [switch]$DryRun,
    [switch]$RemoveKeptContainers,
    [int]$BuildJobs = $(if ($env:CARGO_BUILD_JOBS) { [int]$env:CARGO_BUILD_JOBS } else { 4 }),
    # Everything else goes to smoke.mjs as it is. PowerShell does not take `--from` for one of
    # this script's parameters, so the smoke's flags can be written as in CONTRIBUTING.md.
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$SmokeArgs = @()
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$desktop = Join-Path $root 'apps\desktop'
$composeFile = Join-Path $root 'testing\docker\compose.yaml'
$smokeFile = Join-Path $desktop 'e2e\smoke.mjs'
$selectedCopy = Join-Path $desktop 'e2e\smoke.selected.mjs'
$release = Join-Path $root 'target\release'
$stateDir = Join-Path $root 'target\full-smoke'
$keptFile = Join-Path $stateDir 'kept.json'
$h2Step = 'H2 through the JDBC bridge'
$stepMark = [string][char]0x00B7   # smoke.mjs prints each step as "<middle dot> <name>"

# Runs a program with its output to the console and a log, or captured. Done in C# because
# PowerShell 5.1 turns a native program's stderr into error records (and, with 2>&1, stops a
# script whose ErrorActionPreference is Stop), mangles UTF-8 output, and quotes arguments with
# embedded double quotes wrongly. Here both streams are read as UTF-8, written line by line as
# they come, and every argument is quoted by the rules CommandLineToArgvW reads.
Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Text;

public sealed class FullSmokeProcess : IDisposable {
    private readonly Process process = new Process();
    private readonly object gate = new object();
    private readonly StreamWriter log;
    private readonly bool echo;
    private readonly StringBuilder captured = new StringBuilder();

    public static string Quote(string arg) {
        if (arg.Length > 0 && arg.IndexOfAny(new[] { ' ', '\t', '\n', '\v', '"' }) < 0) return arg;
        var sb = new StringBuilder("\"");
        int slashes = 0;
        foreach (char c in arg) {
            if (c == '\\') { slashes++; continue; }
            if (c == '"') sb.Append('\\', slashes * 2 + 1);
            else sb.Append('\\', slashes);
            slashes = 0;
            sb.Append(c);
        }
        sb.Append('\\', slashes * 2).Append('"');
        return sb.ToString();
    }

    public static string CommandLine(string file, string[] args) {
        var parts = new string[args.Length + 1];
        parts[0] = Quote(file);
        for (int i = 0; i < args.Length; i++) parts[i + 1] = Quote(args[i]);
        return string.Join(" ", parts);
    }

    public FullSmokeProcess(string file, string[] args, string workDir, string logPath, bool echo) {
        this.echo = echo;
        if (!string.IsNullOrEmpty(logPath)) log = new StreamWriter(logPath, true, new UTF8Encoding(false)) { AutoFlush = true };
        var info = process.StartInfo;
        info.FileName = file;
        var quoted = new string[args.Length];
        for (int i = 0; i < args.Length; i++) quoted[i] = Quote(args[i]);
        info.Arguments = string.Join(" ", quoted);
        info.WorkingDirectory = workDir;
        info.UseShellExecute = false;
        info.RedirectStandardOutput = true;
        info.RedirectStandardError = true;
        info.StandardOutputEncoding = Encoding.UTF8;
        info.StandardErrorEncoding = Encoding.UTF8;
        process.OutputDataReceived += (s, e) => Line(e.Data);
        process.ErrorDataReceived += (s, e) => Line(e.Data);
    }

    private void Line(string line) {
        if (line == null) return;
        lock (gate) {
            captured.AppendLine(line);
            if (log != null) log.WriteLine(line);
            if (echo) Console.WriteLine(line);
        }
    }

    public void Start() {
        process.Start();
        process.BeginOutputReadLine();
        process.BeginErrorReadLine();
    }

    public int Id { get { return process.Id; } }
    public bool HasExited { get { return process.HasExited; } }

    // Short waits, so that PowerShell can act on Ctrl+C between them.
    public bool Wait(int milliseconds) {
        if (!process.WaitForExit(milliseconds)) return false;
        process.WaitForExit(); // lets the output events finish
        return true;
    }

    public int ExitCode { get { return process.ExitCode; } }
    public string Output { get { lock (gate) return captured.ToString(); } }

    public void Dispose() {
        process.Dispose();
        if (log != null) log.Dispose();
    }
}
'@

function Write-Phase([string]$text) { Write-Host ''; Write-Host "== $text" -ForegroundColor Cyan }

# Runs a program to the end. -Log appends its output there and shows it; -Quiet only captures
# it. Returns @{ Code; Output; Seconds }.
function Invoke-Program {
    param([string]$File, [string[]]$Arguments = @(), [string]$WorkDir = $root, [string]$Log, [switch]$Quiet)
    if ($Log) { Add-Content -LiteralPath $Log -Encoding UTF8 -Value "`r`n> $([FullSmokeProcess]::CommandLine($File, $Arguments))" }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    # PowerShell passes $null to a string parameter as "": the class treats both as no log.
    $p = [FullSmokeProcess]::new($File, [string[]]$Arguments, $WorkDir, $Log, (-not $Quiet))
    try {
        $p.Start()
        while (-not $p.Wait(250)) { }
        return @{ Code = $p.ExitCode; Output = $p.Output; Seconds = $watch.Elapsed.TotalSeconds }
    } finally {
        # Reached with the program still running only on Ctrl+C. The console sent it Ctrl+C
        # too: give it a moment to end on its own (smoke.mjs's step selection removes its copy),
        # then end it and what it started.
        if (-not $p.HasExited -and -not $p.Wait(10000)) {
            & taskkill.exe /T /F /PID $p.Id 2>&1 | Out-Null
            $notes.Add("interrupted: stopped $File and what it started")
        }
        $p.Dispose()
    }
}

function Invoke-Checked {
    param([string]$What, [string]$File, [string[]]$Arguments = @(), [string]$WorkDir = $root, [string]$Log, [switch]$Quiet)
    $r = Invoke-Program -File $File -Arguments $Arguments -WorkDir $WorkDir -Log $Log -Quiet:$Quiet
    if ($r.Code -ne 0) { throw "$What failed (exit code $($r.Code))$(if ($Quiet) { ":`n$($r.Output)" })" }
    return $r
}

function Format-Duration([double]$seconds) {
    $t = [TimeSpan]::FromSeconds([math]::Round($seconds))
    if ($t.TotalHours -ge 1) { return '{0}h {1:D2}m {2:D2}s' -f [int][math]::Floor($t.TotalHours), $t.Minutes, $t.Seconds }
    return '{0}m {1:D2}s' -f $t.Minutes, $t.Seconds
}

# --- testing/docker ---------------------------------------------------------------------------

# The services of compose.yaml with their profiles and published host ports. A line-based read
# of the file's own layout (two-space service keys, "127.0.0.1:<host>:<container>" ports) is
# enough here and needs neither Docker nor a YAML module, so -DryRun works without them.
function Get-ComposeServices {
    $services = @()
    $current = $null
    $inServices = $false
    foreach ($line in [IO.File]::ReadAllLines($composeFile)) {
        if ($line -match '^\s*#') { continue }
        if ($line -match '^(\S[^:]*):') {
            $inServices = ($Matches[1] -eq 'services')
            $current = $null
            continue
        }
        if (-not $inServices) { continue }
        if ($line -match '^  ([A-Za-z0-9_.-]+):\s*$') {
            $current = [pscustomobject]@{ Name = $Matches[1]; Profiles = @(); Ports = @() }
            $services += $current
            continue
        }
        if ($null -eq $current) { continue }
        if ($line -match '^\s+profiles:\s*\[([^\]]*)\]') {
            $current.Profiles = @($Matches[1] -split ',' | ForEach-Object { $_.Trim(" '`"") } | Where-Object { $_ })
        }
        foreach ($m in [regex]::Matches($line, '127\.0\.0\.1:(\d+):\d+')) { $current.Ports += $m.Groups[1].Value }
    }
    return $services
}

function Get-ComposeProject {
    # Compose reads COMPOSE_PROJECT_NAME before the file's name:.
    if ($env:COMPOSE_PROJECT_NAME) { return $env:COMPOSE_PROJECT_NAME }
    foreach ($line in [IO.File]::ReadAllLines($composeFile)) {
        if ($line -match '^name:\s*(\S+)') { return $Matches[1].Trim("'`"") }
    }
    throw "compose.yaml names no project (name:); the removal rules need it"
}

# The profile services a smoke run reaches: those whose published host port smoke.mjs names.
# Deriving them keeps this list right when a step for a new profile service is added.
function Get-SmokeProfileServices([object[]]$services) {
    $smoke = [IO.File]::ReadAllText($smokeFile)
    foreach ($s in $services) {
        if ($s.Profiles.Count -eq 0) { continue }
        $hit = @($s.Ports | Where-Object { $smoke -match "\b$_\b" })
        if ($hit.Count) { [pscustomobject]@{ Name = $s.Name; Profiles = $s.Profiles; Port = $hit[0] } }
    }
}

# Every container on this machine, with the compose labels the removal rules read.
function Get-Containers {
    $format = '{{.ID}}|{{.Names}}|{{.State}}|{{.Label "com.docker.compose.project"}}|{{.Label "com.docker.compose.service"}}'
    $r = Invoke-Checked -What 'docker ps' -File 'docker' -Arguments @('ps', '-a', '--no-trunc', '--format', $format) -Quiet
    foreach ($line in ($r.Output -split "`r?`n")) {
        if (-not $line) { continue }
        $f = $line.Split('|')
        [pscustomobject]@{ Id = $f[0]; Name = $f[1]; State = $f[2]; Project = $f[3]; Service = $f[4] }
    }
}

function Get-ProjectNetworks([string]$project) {
    $r = Invoke-Checked -What 'docker network ls' -File 'docker' -Arguments @('network', 'ls', '--no-trunc', '--filter', "label=com.docker.compose.project=$project", '--format', '{{.ID}}|{{.Name}}') -Quiet
    foreach ($line in ($r.Output -split "`r?`n")) {
        if (-not $line) { continue }
        $f = $line.Split('|')
        [pscustomobject]@{ Id = $f[0]; Name = $f[1] }
    }
}

function Read-Kept {
    if (-not (Test-Path -LiteralPath $keptFile)) { return [pscustomobject]@{ Containers = @(); Networks = @() } }
    $k = Get-Content -LiteralPath $keptFile -Raw | ConvertFrom-Json
    return [pscustomobject]@{ Containers = @($k.Containers | Where-Object { $_ }); Networks = @($k.Networks | Where-Object { $_ }) }
}

# --- temporary folders ------------------------------------------------------------------------

# node's os.tmpdir() reads TEMP first, as here, so these are the folders smoke.mjs makes.
$tempRoot = if ($env:TEMP) { $env:TEMP } else { [IO.Path]::GetTempPath() }
function Get-E2eTempFolders {
    @(Get-ChildItem -LiteralPath $tempRoot -Directory -Filter 'spelaion-e2e-*' -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
}

# --- the plan ---------------------------------------------------------------------------------

$services = Get-ComposeServices
$project = Get-ComposeProject
$defaultServices = @($services | Where-Object { $_.Profiles.Count -eq 0 } | ForEach-Object { $_.Name })
$profileServices = @(Get-SmokeProfileServices $services)
$composeBase = @('compose', '-f', $composeFile)

$smokeArguments = @($SmokeArgs | Where-Object { $null -ne $_ })
$h2Note = $null
if ($SkipH2WithoutJava17) {
    $java = Get-Command java -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $major = 0
    if ($java) {
        $v = Invoke-Program -File $java.Source -Arguments @('-version') -Quiet
        # `java version "1.8.0_402"` is Java 8; `openjdk version "21.0.2"` is 21.
        if ($v.Output -match 'version "(\d+)(?:\.(\d+))?') { $major = if ($Matches[1] -eq '1' -and $Matches[2]) { [int]$Matches[2] } else { [int]$Matches[1] } }
    }
    if ($major -lt 17) {
        $smokeArguments += @('--skip', $h2Step)
        $h2Note = if ($java) { "Java $major found (H2 needs 17 or later): skipping `"$h2Step`"" } else { "no java on the PATH: skipping `"$h2Step`"" }
    } else {
        $h2Note = "Java $major found: H2 runs"
    }
}
$listOnly = $smokeArguments -contains '--list'

$runStamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$buildLog = Join-Path $stateDir "build-$runStamp.log"
$smokeLog = Join-Path $stateDir "smoke-$runStamp.log"

# smoke.mjs prints UTF-8 (step marks, arrows); the console shows it only in this code page.
$oldEncoding = [Console]::OutputEncoding
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)

if ($DryRun) {
    $branch = (Invoke-Program -File 'git' -Arguments @('-C', $root, 'rev-parse', '--abbrev-ref', 'HEAD') -Quiet).Output.Trim()
    $commit = (Invoke-Program -File 'git' -Arguments @('-C', $root, 'rev-parse', '--short', 'HEAD') -Quiet).Output.Trim()
    Write-Host "Dry run: nothing is built, started, run or removed."
    Write-Host "Repository: $root ($branch at $commit)"
    Write-Phase 'Builds'
    if ($listOnly) {
        Write-Host "  none: --list only prints the steps"
    } elseif ($NoBuild) {
        Write-Host "  -NoBuild: reuse $release (spelaion-desktop.exe, spelaiondb.exe and the plugins already there)"
    } else {
        Write-Host "  in apps\desktop: npm run build"
        Write-Host "  in apps\desktop, CARGO_BUILD_JOBS=$($BuildJobs): npx tauri build --no-bundle -- -p spelaion-desktop -p spelaion-cli -p spelaion-plugin-fetch --features spelaion-desktop/e2e"
        Write-Host "  in the repository: target\release\spelaion-fetch-plugins.exe --into target/release"
        Write-Host "  log: $buildLog"
    }
    if (-not $listOnly) {
        Write-Phase "Services (compose project '$project')"
        Write-Host "  docker compose -f testing/docker/compose.yaml up -d --wait"
        Write-Host "    default services ($($defaultServices.Count)): $($defaultServices -join ' ')"
        Write-Host "  docker compose -f testing/docker/compose.yaml up -d --wait $(($profileServices | ForEach-Object { $_.Name }) -join ' ')"
        foreach ($s in $profileServices) { Write-Host "    $($s.Name) (profile $($s.Profiles -join ', ')): smoke.mjs names its port $($s.Port)" }
        Write-Phase 'Cleanup rules (always, also after a failure or Ctrl+C)'
        if ($KeepContainers) {
            Write-Host "  -KeepContainers: containers and networks this run creates stay, recorded in $keptFile"
        } else {
            Write-Host "  containers: every container is recorded before the start (docker ps -a). Afterwards only"
            Write-Host "    project '$project' containers that did not exist then (or that $keptFile lists"
            Write-Host "    with the same id) are removed, by service name: docker compose ... rm -s -f -v <names>."
            Write-Host "    A service that had a container before is never named. Nothing is removed when the list is"
            Write-Host "    empty, and the removal is refused if a named service has any container not created by"
            Write-Host "    this script. Never 'docker compose down'."
            Write-Host "  containers that existed stopped and that the run started are stopped again (docker stop <id>)."
            Write-Host "  networks: project networks that did not exist before are removed (docker refuses one in use)."
        }
        Write-Host "  temporary folders: only $tempRoot\spelaion-e2e-* folders that appear during the run are removed."
        $ours = @((Read-Kept).Containers)
        if ($ours.Count) { Write-Host "  kept by an earlier -KeepContainers run: $(($ours | ForEach-Object { $_.Service }) -join ' ')" }
        $dockerUp = (Get-Command docker -ErrorAction SilentlyContinue) -and ((Invoke-Program -File 'docker' -Arguments @('info', '--format', '{{.ServerVersion}}') -Quiet).Code -eq 0)
        if ($dockerUp) {
            $now = @(Get-Containers)
            $mine = @($now | Where-Object { $_.Project -eq $project })
            Write-Host "  now: $($now.Count) containers on this machine, $($mine.Count) of them in '$project' (these would be kept)."
        } else {
            Write-Host "  Docker is not reachable now: a real run stops before starting anything."
        }
        Write-Host "  now: $(@(Get-E2eTempFolders).Count) spelaion-e2e-* folders in $tempRoot (these would be kept)."
    }
    Write-Phase 'Smoke'
    if ($h2Note) { Write-Host "  $h2Note" }
    Write-Host "  in apps\desktop: $([FullSmokeProcess]::CommandLine('node', @('e2e/smoke.mjs') + $smokeArguments))"
    Write-Host "  log: $smokeLog"
    # smoke.mjs --list starts nothing: it checks the step names and prints what would run.
    $selection = @($smokeArguments | Where-Object { $_ -ne '--list' })
    $list = Invoke-Program -File 'node' -Arguments (@('e2e/smoke.mjs', '--list') + $selection) -WorkDir $desktop -Quiet
    if ($list.Code -ne 0) {
        Write-Host "  smoke.mjs --list failed (exit code $($list.Code)):" -ForegroundColor Red
        Write-Host $list.Output
        [Console]::OutputEncoding = $oldEncoding
        exit 2
    }
    if ($selection.Count) {
        Write-Host '  smoke.mjs --list with these arguments:'
        foreach ($line in ($list.Output.TrimEnd() -split "`r?`n")) { Write-Host "    $line" }
    } else {
        $count = @($list.Output -split "`r?`n" | Where-Object { $_ -match '^\s*\d+\s{2}' }).Count
        Write-Host "  all $count steps (node e2e/smoke.mjs --list prints them)"
    }
    [Console]::OutputEncoding = $oldEncoding
    exit 0
}

# --- the run ----------------------------------------------------------------------------------

New-Item -ItemType Directory -Force -Path $stateDir | Out-Null
$times = [ordered]@{}
$removed = New-Object System.Collections.Generic.List[string]
$notes = New-Object System.Collections.Generic.List[string]
$smokeResult = $null
$exitCode = 1
$started = $false            # whether this run may have created or started containers
$before = @()
$beforeNetworks = @()
$tempBefore = @(Get-E2eTempFolders)
$selectedCopyExisted = Test-Path -LiteralPath $selectedCopy
$smokeStart = $null
$oldJobs = $env:CARGO_BUILD_JOBS

function Remove-RunContainers {
    $kept = Read-Kept
    $keptIds = @($kept.Containers | ForEach-Object { $_.Id })
    $after = @(Get-Containers | Where-Object { $_.Project -eq $project })
    $existedIds = @($before | Where-Object { $keptIds -notcontains $_.Id } | ForEach-Object { $_.Id })
    $existedServices = @($before | Where-Object { $_.Project -eq $project -and $keptIds -notcontains $_.Id } | ForEach-Object { $_.Service })
    $ours = @($after | Where-Object { $existedIds -notcontains $_.Id })
    # compose up may recreate a container that existed (a changed configuration): the service
    # was the tester's before this run, so it stays.
    foreach ($c in @($ours | Where-Object { $existedServices -contains $_.Service })) {
        $notes.Add("left $($c.Service): it had a container before the run")
    }
    $ours = @($ours | Where-Object { $existedServices -notcontains $_.Service })
    $names = @($ours | ForEach-Object { $_.Service } | Where-Object { $_ } | Sort-Object -Unique)

    if ($KeepContainers) {
        $networks = @(Get-ProjectNetworks $project | Where-Object { @($beforeNetworks | ForEach-Object { $_.Id }) -notcontains $_.Id })
        $state = [pscustomobject]@{
            Containers = @($ours | ForEach-Object { [pscustomobject]@{ Id = $_.Id; Service = $_.Service } })
            Networks = @(@($kept.Networks) + @($networks | ForEach-Object { [pscustomobject]@{ Id = $_.Id; Name = $_.Name } }) | Sort-Object Id -Unique)
        }
        ConvertTo-Json $state -Depth 4 | Set-Content -LiteralPath $keptFile -Encoding UTF8
        $notes.Add("kept $($names.Count) containers for the next run (-KeepContainers): $($names -join ' ')")
    } elseif ($names.Count -eq 0) {
        # `rm` with no service names would remove every service of the project.
        $notes.Add('no containers to remove: every one existed before the run')
        if (Test-Path -LiteralPath $keptFile) { Remove-Item -LiteralPath $keptFile }
    } else {
        $ourIds = @($ours | ForEach-Object { $_.Id })
        $foreign = @($after | Where-Object { $names -contains $_.Service -and $ourIds -notcontains $_.Id })
        $preexisting = @($ours | Where-Object { $existedIds -contains $_.Id })
        if ($foreign.Count -or $preexisting.Count) {
            $notes.Add("REFUSED to remove containers: services $(($foreign + $preexisting | ForEach-Object { $_.Service }) -join ' ') have containers this run did not create. Remove by hand what is yours: docker compose -f testing/docker/compose.yaml rm -s -f -v <service>")
        } else {
            $profiles = @($services | Where-Object { $names -contains $_.Name } | ForEach-Object { $_.Profiles } | Sort-Object -Unique)
            $profileArgs = @($profiles | ForEach-Object { '--profile', $_ })
            # -v removes the anonymous volumes of these containers only, which they created.
            $r = Invoke-Program -File 'docker' -Arguments ($composeBase + $profileArgs + @('rm', '-s', '-f', '-v') + $names) -Log $smokeLog
            if ($r.Code -eq 0) { $removed.Add("containers: $($names -join ' ')") } else { $notes.Add("docker compose rm failed (exit code $($r.Code)) for: $($names -join ' ')") }
            if (Test-Path -LiteralPath $keptFile) { Remove-Item -LiteralPath $keptFile }
        }
        $beforeNetIds = @($beforeNetworks | ForEach-Object { $_.Id })
        $keptNetIds = @($kept.Networks | ForEach-Object { $_.Id })
        foreach ($n in @(Get-ProjectNetworks $project | Where-Object { $beforeNetIds -notcontains $_.Id -or $keptNetIds -contains $_.Id })) {
            $r = Invoke-Program -File 'docker' -Arguments @('network', 'rm', $n.Id) -Quiet
            if ($r.Code -eq 0) { $removed.Add("network: $($n.Name)") } else { $notes.Add("network $($n.Name) left: still in use") }
        }
    }

    # Containers that were there but stopped, and that `up` started: stopped again, by id.
    $wereStopped = @($before | Where-Object { $_.Project -eq $project -and $_.State -ne 'running' -and $keptIds -notcontains $_.Id } | ForEach-Object { $_.Id })
    $nowRunning = @($after | Where-Object { $wereStopped -contains $_.Id -and $_.State -eq 'running' })
    if ($nowRunning.Count) {
        $r = Invoke-Program -File 'docker' -Arguments (@('stop') + @($nowRunning | ForEach-Object { $_.Id })) -Quiet
        if ($r.Code -eq 0) { $notes.Add("stopped again (they were stopped before): $(($nowRunning | ForEach-Object { $_.Service }) -join ' ')") }
    }
}

function Remove-RunTempFolders {
    $new = @(Get-E2eTempFolders | Where-Object { $tempBefore -notcontains $_ })
    foreach ($dir in $new) {
        # WebView2 lets go of its profile a moment after the app exits.
        for ($i = 0; $i -lt 20 -and (Test-Path -LiteralPath $dir); $i++) {
            try { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction Stop } catch { Start-Sleep -Milliseconds 500 }
        }
        if (Test-Path -LiteralPath $dir) { $notes.Add("could not remove $dir (still in use)") } else { $removed.Add("folder: $dir") }
    }
    if (-not $selectedCopyExisted -and (Test-Path -LiteralPath $selectedCopy)) {
        Remove-Item -LiteralPath $selectedCopy -Force
        $removed.Add("file: $selectedCopy")
    }
}

# After Ctrl+C node exits without smoke.mjs's own cleanup, so the app it started may still run
# and hold its temporary folder. Only this build's app started after the smoke began is stopped.
function Stop-LeftoverApp {
    if ($null -eq $smokeStart) { return }
    $exe = (Join-Path $release 'spelaion-desktop.exe').ToLowerInvariant()
    foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = 'spelaion-desktop.exe'")) {
        if ("$($p.ExecutablePath)".ToLowerInvariant() -eq $exe -and $p.CreationDate -ge $smokeStart) {
            Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
            $notes.Add("stopped the app the interrupted smoke left (pid $($p.ProcessId))")
        }
    }
}

function Get-SmokeSummary([string]$output) {
    $lines = @($output -split "`r?`n")
    $steps = @($lines | Where-Object { $_.StartsWith("$stepMark ") })
    $failedAt = $null; $errorLine = $null; $where = $null
    for ($i = 0; $i -lt $lines.Count - 1; $i++) {
        if ($lines[$i] -match '^FAILED at step "(.*)":') {
            $failedAt = $Matches[1]
            $errorLine = @($lines[($i + 1)..($lines.Count - 1)] | Where-Object { $_.Trim() } | Select-Object -First 1)
            $where = @($lines[($i + 1)..($lines.Count - 1)] | Where-Object { $_ -match 'smoke(\.selected)?\.mjs:\d+' } | Select-Object -First 1)
            break
        }
    }
    [pscustomobject]@{
        Started = $steps.Count
        Passed = $(if ($failedAt) { $steps.Count - 1 } else { $steps.Count })
        FailedAt = $failedAt
        Error = $(if ($errorLine) { $errorLine[0].Trim() })
        Where = $(if ($where) { $where[0].Trim() })
        # A full run ends with "OK."; one with a step selection prints its plan again instead.
        Ok = [bool]($lines | Where-Object { $_ -match '^OK\.' -or $_ -match '^Passed with a step selection' })
    }
}

try {
    if ($RemoveKeptContainers) {
        # Everything there now counts as existing before, except what kept.json lists.
        $before = @(Get-Containers)
        $beforeNetworks = @(Get-ProjectNetworks $project)
        $KeepContainers = $false
        Write-Phase 'Removing the containers earlier -KeepContainers runs left'
        Remove-RunContainers
        $exitCode = 0
        return
    }

    # Everything a run needs, checked before anything is built or started.
    $missing = @('node', 'docker', 'python' | Where-Object { -not (Get-Command $_ -ErrorAction SilentlyContinue) })
    if (-not $NoBuild) { $missing += @('npm', 'cargo' | Where-Object { -not (Get-Command $_ -ErrorAction SilentlyContinue) }) }
    if ($missing.Count) { throw "not on the PATH: $($missing -join ', ')" }
    if ($NoBuild -and -not $listOnly) {
        foreach ($f in 'spelaion-desktop.exe', 'spelaiondb.exe') {
            if (-not (Test-Path -LiteralPath (Join-Path $release $f))) { throw "-NoBuild, but $release has no $f" }
        }
    }

    if (-not $NoBuild -and -not $listOnly) {
        Write-Phase 'Frontend: npm run build'
        $times['frontend (npm run build)'] = (Invoke-Checked -What 'npm run build' -File (Get-Command npm.cmd).Source -Arguments @('run', 'build') -WorkDir $desktop -Log $buildLog).Seconds
        Write-Phase "Release e2e build (CARGO_BUILD_JOBS=$BuildJobs)"
        # The jobs cap keeps Windows' paging file from running out while other sessions build
        # (SDB-168). tauri runs npm run build again first; the separate run above fails fast.
        $env:CARGO_BUILD_JOBS = "$BuildJobs"
        $times['app, CLI and fetcher (tauri build)'] = (Invoke-Checked -What 'tauri build' -File (Get-Command npx.cmd).Source -WorkDir $desktop -Log $buildLog -Arguments @(
            'tauri', 'build', '--no-bundle', '--', '-p', 'spelaion-desktop', '-p', 'spelaion-cli', '-p', 'spelaion-plugin-fetch', '--features', 'spelaion-desktop/e2e')).Seconds
        Write-Phase 'Plugins: spelaion-fetch-plugins --into target/release'
        $times['plugins (fetch)'] = (Invoke-Checked -What 'spelaion-fetch-plugins' -File (Join-Path $release 'spelaion-fetch-plugins.exe') -Arguments @('--into', 'target/release') -Log $buildLog).Seconds
    }

    # Step names are checked before anything starts: --list starts nothing.
    if (-not $listOnly -and $smokeArguments.Count) {
        $check = Invoke-Program -File 'node' -Arguments (@('e2e/smoke.mjs', '--list') + $smokeArguments) -WorkDir $desktop -Quiet
        if ($check.Code -ne 0) {
            Write-Host $check.Output
            $exitCode = $check.Code
            throw "smoke.mjs --list rejected the arguments (exit code $($check.Code))"
        }
    }

    if (-not $listOnly) {
        Write-Phase "Services (compose project '$project')"
        if ((Invoke-Program -File 'docker' -Arguments @('info', '--format', '{{.ServerVersion}}') -Quiet).Code -ne 0) { throw 'Docker is not running' }
        $before = @(Get-Containers)
        $beforeNetworks = @(Get-ProjectNetworks $project)
        Add-Content -LiteralPath $smokeLog -Encoding UTF8 -Value (@('Containers before the run:') + @($before | ForEach-Object { "  $($_.Id.Substring(0, 12)) $($_.Name) $($_.State) $($_.Project)/$($_.Service)" }))
        $started = $true
        $watch = [Diagnostics.Stopwatch]::StartNew()
        Invoke-Checked -What 'docker compose up' -File 'docker' -Arguments ($composeBase + @('up', '-d', '--wait')) -Log $smokeLog | Out-Null
        if ($profileServices.Count) {
            # Named services are started whatever their profile.
            Invoke-Checked -What 'docker compose up (profile services)' -File 'docker' -Log $smokeLog -Arguments ($composeBase + @('up', '-d', '--wait') + @($profileServices | ForEach-Object { $_.Name })) | Out-Null
        }
        $times['services (compose up)'] = $watch.Elapsed.TotalSeconds
    }

    $shown = @($smokeArguments | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
    Write-Phase "Smoke: node e2e/smoke.mjs $shown"
    if ($h2Note) { Write-Host $h2Note; Add-Content -LiteralPath $smokeLog -Encoding UTF8 -Value $h2Note }
    $smokeStart = Get-Date
    $smokeResult = Invoke-Program -File 'node' -Arguments (@('e2e/smoke.mjs') + $smokeArguments) -WorkDir $desktop -Log $smokeLog
    $times['smoke'] = $smokeResult.Seconds
    $exitCode = $smokeResult.Code
} catch {
    Write-Host ''
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    $notes.Add("stopped early: $($_.Exception.Message)")
} finally {
    # Also reached on Ctrl+C. A second Ctrl+C here would stop the cleanup itself.
    Write-Phase 'Cleaning up (do not press Ctrl+C)'
    $env:CARGO_BUILD_JOBS = $oldJobs
    if ($null -eq $smokeResult) { Stop-LeftoverApp }
    # Ctrl+C leaves Invoke-Program without a result: say so, or the summary reads like a stop for
    # another reason.
    if ($null -eq $smokeResult -and $smokeStart) { $notes.Add('interrupted during the smoke (Ctrl+C): no verdict') }
    if ($started) {
        try { Remove-RunContainers } catch { $notes.Add("container cleanup failed: $($_.Exception.Message)") }
    }
    if (-not $RemoveKeptContainers) { Remove-RunTempFolders }

    Write-Phase 'Summary'
    foreach ($k in $times.Keys) { Write-Host ('  {0,-36} {1}' -f $k, (Format-Duration $times[$k])) }
    if ($smokeResult) {
        $s = Get-SmokeSummary $smokeResult.Output
        if ($s.FailedAt) {
            Write-Host "  FAILED: $($s.Passed) step lines passed, then `"$($s.FailedAt)`" failed" -ForegroundColor Red
            if ($s.Error) { Write-Host "    $($s.Error)" }
            if ($s.Where) { Write-Host "    $($s.Where)" }
            Write-Host "    screenshot: $(Join-Path $desktop 'e2e\screenshots\failure.png')"
        } elseif ($s.Ok -and $smokeResult.Code -eq 0) {
            # Counted from the step lines printed: nested steps print a line of their own, so this can
            # differ from smoke.mjs --list.
            Write-Host "  PASSED: $($s.Passed) step lines" -ForegroundColor Green
        } else {
            Write-Host "  smoke.mjs ended with exit code $($smokeResult.Code) after $($s.Started) steps" -ForegroundColor $(if ($smokeResult.Code) { 'Red' } else { 'Gray' })
        }
    }
    if (Test-Path -LiteralPath $buildLog) { Write-Host "  build log: $buildLog" }
    if (Test-Path -LiteralPath $smokeLog) { Write-Host "  smoke log: $smokeLog" }
    if ($removed.Count) { Write-Host '  removed:'; foreach ($r in $removed) { Write-Host "    $r" } } else { Write-Host '  removed: nothing' }
    foreach ($n in $notes) { Write-Host "  $n" }
    [Console]::OutputEncoding = $oldEncoding
}
exit $exitCode
