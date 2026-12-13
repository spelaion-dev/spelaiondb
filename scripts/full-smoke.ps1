<#
.SYNOPSIS
Runs the whole manual Windows smoke test (apps/desktop/e2e/smoke.mjs) for the checked-out
branch, and leaves the machine as it found it (SDB-620, SDB-622).

.DESCRIPTION
  scripts\full-smoke.ps1 [-NoBuild [-AllowStaleBuild]] [-ManualHalf] [-KeepContainers]
                         [-KeepArtifacts] [-SkipH2WithoutJava17] [-EachAlone] [-BuildJobs N] [-DryRun]
                         [-RemoveKeptContainers] [smoke.mjs arguments...]

In order:
 0. Takes the run lock (a named mutex, Global\spelaion-full-smoke): a second run while one is
    going stops at once, because both would start the same ports and remove each other's
    containers. If target/full-smoke/run.json is there and the run that wrote it is gone (it
    was killed, so it never cleaned up), finishes that run's cleanup first, by the same rules
    as below, and says so.
 1. Checks the smoke's step names (smoke.mjs --list), then builds the frontend (npm run build),
    the release e2e build of the app, the CLI and the plugin fetcher in one command
    (CONTRIBUTING.md), with CARGO_BUILD_JOBS=4 unless -BuildJobs or CARGO_BUILD_JOBS says
    otherwise, then fetches the pinned plugins into target/release (CARGO_TARGET_DIR\release
    when that is set, which smoke.mjs also reads). It records the commit and
    the state of the working tree it built in target/full-smoke/build.json.
    -NoBuild reuses what target/release has, and refuses when build.json says it was built from
    another commit or another working tree, unless -AllowStaleBuild (then the summary warns).
 2. Records every container, network and %TEMP%\spelaion-e2e-* folder in
    target/full-smoke/run.json, then starts testing/docker's default services and the profile
    services the smoke reaches (found from the host ports smoke.mjs names).
 3. Runs node e2e/smoke.mjs from apps/desktop with every argument this script does not know
    (--from, --only, --skip, --list, a screenshots folder), logging to target/full-smoke.
 4. Always, also after a failure or Ctrl+C: removes only the containers this run created, by
    service name, and the networks it created; stops again the containers it started that
    were stopped; removes only the %TEMP%\spelaion-e2e-* folders that appeared during the run
    and that no other checkout's smoke wrote (its e2e-checkout.txt names another folder),
    the screenshots the run wrote in apps\desktop\e2e\screenshots (failure.png stays when the
    smoke did not pass) and all but the last 10 build and smoke logs. It never runs
    `docker compose down`. Then it deletes run.json.
 5. Prints a summary, also written to target/full-smoke/last-summary.txt: build times, steps
    passed, the failing step and its error, the logs, and what was removed.

-ManualHalf adds --from "direct PostgreSQL": the steps the pull request's Windows CI smoke
does not run, for when that job is green. It cannot be combined with --from or --only.

-KeepContainers leaves the containers this run created up and records them in
target/full-smoke/kept.json, so several runs in a row start nothing again. The next run
without -KeepContainers removes them too; -RemoveKeptContainers removes them and does nothing
else (besides finishing an interrupted run's cleanup).

-KeepArtifacts keeps the screenshots the run wrote and every log.

-EachAlone runs every step alone (smoke.mjs --each-alone, SDB-655): each in a run of its own
with only what it needs, so a step that passes in the whole run and fails alone is listed; it
is run once more first, to leave out flakes. Take only some with --only, --from, --skip,
--shard i/n or --changed-since <ref>. It starts the app once per step: a full pass takes hours.

-SkipH2WithoutJava17 adds --skip "H2 through the JDBC bridge" when `java -version` is missing
or older than 17 (the JDBC bridge needs Java 17).

-DryRun prints the plan (builds, services, removal rules, the smoke's command line and, through
smoke.mjs --list, the steps it would run) and changes nothing. It takes no lock.

.EXAMPLE
powershell -NoProfile -File scripts\full-smoke.ps1
.EXAMPLE
powershell -NoProfile -File scripts\full-smoke.ps1 -ManualHalf -SkipH2WithoutJava17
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
    [switch]$AllowStaleBuild,
    [switch]$ManualHalf,
    [switch]$KeepContainers,
    [switch]$KeepArtifacts,
    [switch]$SkipH2WithoutJava17,
    [switch]$EachAlone,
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
# smoke.mjs's default screenshots folder. One given as an argument is the tester's: left alone.
$screenshotsDir = Join-Path $desktop 'e2e\screenshots'
# Where cargo builds: CARGO_TARGET_DIR when set (several checkouts may share one), as smoke.mjs
# also reads it (SDB-80).
$release = if ($env:CARGO_TARGET_DIR) { Join-Path ([IO.Path]::GetFullPath([IO.Path]::Combine($root, $env:CARGO_TARGET_DIR))) 'release' } else { Join-Path $root 'target\release' }
$stateDir = Join-Path $root 'target\full-smoke'
$keptFile = Join-Path $stateDir 'kept.json'
$runFile = Join-Path $stateDir 'run.json'
$buildFile = Join-Path $stateDir 'build.json'
$summaryFile = Join-Path $stateDir 'last-summary.txt'
$logsKept = 10                     # of each kind (build-*.log, smoke-*.log)
$lockName = 'spelaion-full-smoke'
$h2Step = 'H2 through the JDBC bridge'
$manualHalfStep = 'direct PostgreSQL' # the first step CI's Windows smoke does not run
$stepMark = [string][char]0x00B7   # smoke.mjs prints each step as "<middle dot> <name>"

# What the run removed and what the summary should say. Defined before anything that may add
# to them (Invoke-Program does on Ctrl+C).
$removed = New-Object System.Collections.Generic.List[string]
$notes = New-Object System.Collections.Generic.List[string]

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

# --- what target/release was built from -------------------------------------------------------

# The commit and the working tree: every file that differs from HEAD or is untracked (and not
# ignored), with a hash of its content, so an edit after the build shows even when the list of
# changed files stays the same.
function Get-TreeState {
    $head = (Invoke-Checked -What 'git rev-parse' -File 'git' -Arguments @('-C', $root, 'rev-parse', 'HEAD') -Quiet).Output.Trim()
    $changed = (Invoke-Checked -What 'git diff' -File 'git' -Arguments @('-C', $root, '-c', 'core.safecrlf=false', 'diff', 'HEAD', '--name-only', '-z') -Quiet).Output
    $untracked = (Invoke-Checked -What 'git ls-files' -File 'git' -Arguments @('-C', $root, 'ls-files', '--others', '--exclude-standard', '-z') -Quiet).Output
    # The captured output holds stderr too: git's warnings (CRLF, safecrlf) are not file names.
    $files = @(("$changed`0$untracked") -split "`0" | ForEach-Object { $_ -split "`r?`n" } |
        Where-Object { $_ -and $_ -notmatch '^(warning|hint|error|fatal): ' } | Sort-Object -Unique)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $lines = @(foreach ($f in $files) {
            $path = Join-Path $root $f
            if (Test-Path -LiteralPath $path -PathType Leaf) {
                "$f $([BitConverter]::ToString($sha.ComputeHash([IO.File]::ReadAllBytes($path))))"
            } else {
                "$f absent"
            }
        })
        $digest = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(($lines -join "`n")))) -replace '-', ''
    } finally { $sha.Dispose() }
    return [pscustomobject]@{ Head = $head; Dirty = ($files.Count -gt 0); DirtyFiles = $files; DirtyHash = $digest }
}

function Format-TreeState($state) {
    $short = if ("$($state.Head)".Length -ge 10) { "$($state.Head)".Substring(0, 10) } else { "$($state.Head)" }
    if ($state.Dirty) { return "$short with $(@($state.DirtyFiles).Count) changed or untracked files" }
    return "$short, clean"
}

function Get-AppWriteTime {
    $exe = Join-Path $release 'spelaion-desktop.exe'
    if (Test-Path -LiteralPath $exe) { return (Get-Item -LiteralPath $exe).LastWriteTimeUtc.ToString('o') }
    return $null
}

# Whether target/release is the build of what is checked out now. Returns @{ State; Message }
# with State one of: same, stale, unknown.
function Test-BuildRecord {
    if (-not (Test-Path -LiteralPath $buildFile)) {
        return @{ State = 'unknown'; Message = "no record of what target\release was built from ($buildFile is missing: built by hand or before SDB-622)" }
    }
    $built = Get-Content -LiteralPath $buildFile -Raw | ConvertFrom-Json
    $now = Get-TreeState
    if ($built.Head -ne $now.Head -or $built.DirtyHash -ne $now.DirtyHash) {
        return @{ State = 'stale'; Message = "target\release was built from $(Format-TreeState $built), but the tree is now $(Format-TreeState $now)" }
    }
    if ("$($built.AppWriteTime)" -ne "$(Get-AppWriteTime)") {
        return @{ State = 'unknown'; Message = "spelaion-desktop.exe changed since this script built it (built again by hand?): build.json no longer says what it is" }
    }
    return @{ State = 'same'; Message = "target\release was built from $(Format-TreeState $now), as checked out now" }
}

# --- the run's own record (run.json) ----------------------------------------------------------

function Read-RunFile {
    if (-not (Test-Path -LiteralPath $runFile)) { return $null }
    try { return Get-Content -LiteralPath $runFile -Raw | ConvertFrom-Json }
    catch { throw "cannot read $runFile ($($_.Exception.Message)); look at it, clean up by hand what that run left, and delete it" }
}

# Whether the run that wrote run.json still runs: its pid is a powershell started no later than
# the run (a pid Windows gave to a later process is not that run).
function Test-RunAlive($run) {
    $p = Get-Process -Id ([int]$run.Pid) -ErrorAction SilentlyContinue
    if (-not $p) { return $false }
    if (@('powershell', 'pwsh') -notcontains $p.ProcessName.ToLowerInvariant()) { return $false }
    try { return $p.StartTime -le ([datetime]$run.Start).AddSeconds(1) } catch { return $true }
}

# --- cleanup ----------------------------------------------------------------------------------

# Removes the containers and networks a run created. -Before and -BeforeNetworks are what
# existed before its compose up; -Keep records them in kept.json instead.
function Remove-RunContainers {
    param([object[]]$Before = @(), [object[]]$BeforeNetworks = @(), [bool]$Keep, [string]$Log)
    $kept = Read-Kept
    $keptIds = @($kept.Containers | ForEach-Object { $_.Id })
    $after = @(Get-Containers | Where-Object { $_.Project -eq $project })
    $existedIds = @($Before | Where-Object { $keptIds -notcontains $_.Id } | ForEach-Object { $_.Id })
    $existedServices = @($Before | Where-Object { $_.Project -eq $project -and $keptIds -notcontains $_.Id } | ForEach-Object { $_.Service })
    $ours = @($after | Where-Object { $existedIds -notcontains $_.Id })
    # compose up may recreate a container that existed (a changed configuration): the service
    # was the tester's before this run, so it stays.
    foreach ($c in @($ours | Where-Object { $existedServices -contains $_.Service })) {
        $notes.Add("left $($c.Service): it had a container before the run")
    }
    $ours = @($ours | Where-Object { $existedServices -notcontains $_.Service })
    $names = @($ours | ForEach-Object { $_.Service } | Where-Object { $_ } | Sort-Object -Unique)

    if ($Keep) {
        $networks = @(Get-ProjectNetworks $project | Where-Object { @($BeforeNetworks | ForEach-Object { $_.Id }) -notcontains $_.Id })
        $state = [pscustomobject]@{
            Containers = @($ours | ForEach-Object { [pscustomobject]@{ Id = $_.Id; Service = $_.Service } })
            Networks = @(@($kept.Networks) + @($networks | ForEach-Object { [pscustomobject]@{ Id = $_.Id; Name = $_.Name } }) | Sort-Object Id -Unique)
        }
        ConvertTo-Json $state -Depth 4 | Set-Content -LiteralPath $keptFile -Encoding UTF8
        $notes.Add("kept $($names.Count) containers for the next run (-KeepContainers): $($names -join ' ')")
    } elseif ($names.Count -eq 0) {
        # `rm` with no service names would remove every service of the project.
        $notes.Add('no containers of this run left to remove')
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
            $r = Invoke-Program -File 'docker' -Arguments ($composeBase + $profileArgs + @('rm', '-s', '-f', '-v') + $names) -Log $Log
            if ($r.Code -eq 0) { $removed.Add("containers: $($names -join ' ')") } else { $notes.Add("docker compose rm failed (exit code $($r.Code)) for: $($names -join ' ')") }
            if (Test-Path -LiteralPath $keptFile) { Remove-Item -LiteralPath $keptFile }
        }
        $beforeNetIds = @($BeforeNetworks | ForEach-Object { $_.Id })
        $keptNetIds = @($kept.Networks | ForEach-Object { $_.Id })
        foreach ($n in @(Get-ProjectNetworks $project | Where-Object { $beforeNetIds -notcontains $_.Id -or $keptNetIds -contains $_.Id })) {
            $r = Invoke-Program -File 'docker' -Arguments @('network', 'rm', $n.Id) -Quiet
            if ($r.Code -eq 0) { $removed.Add("network: $($n.Name)") } else { $notes.Add("network $($n.Name) left: still in use") }
        }
    }

    # Containers that were there but stopped, and that `up` started: stopped again, by id.
    $wereStopped = @($Before | Where-Object { $_.Project -eq $project -and $_.State -ne 'running' -and $keptIds -notcontains $_.Id } | ForEach-Object { $_.Id })
    $nowRunning = @($after | Where-Object { $wereStopped -contains $_.Id -and $_.State -eq 'running' })
    if ($nowRunning.Count) {
        $r = Invoke-Program -File 'docker' -Arguments (@('stop') + @($nowRunning | ForEach-Object { $_.Id })) -Quiet
        if ($r.Code -eq 0) { $notes.Add("stopped again (they were stopped before): $(($nowRunning | ForEach-Object { $_.Service }) -join ' ')") }
    }
}

# Removes the spelaion-e2e-* folders that are not in -TempBefore, and smoke.mjs's selection
# copy if the run made it.
function Remove-RunTempFolders {
    param([string[]]$TempBefore = @(), [bool]$SelectedCopyExisted)
    $new = @(Get-E2eTempFolders | Where-Object { $TempBefore -notcontains $_ })
    foreach ($dir in $new) {
        # A smoke run from another checkout at the same time (SDB-80) keeps its folder: smoke.mjs
        # writes which checkout it ran from into e2e-checkout.txt.
        $owner = Join-Path $dir 'e2e-checkout.txt'
        if ((Test-Path -LiteralPath $owner) -and ([IO.File]::ReadAllText($owner).Trim() -ne $root)) {
            $notes.Add("kept $dir (a smoke run from $([IO.File]::ReadAllText($owner).Trim()))")
            continue
        }
        # WebView2 lets go of its profile a moment after the app exits.
        for ($i = 0; $i -lt 20 -and (Test-Path -LiteralPath $dir); $i++) {
            try { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction Stop } catch { Start-Sleep -Milliseconds 500 }
        }
        if (Test-Path -LiteralPath $dir) { $notes.Add("could not remove $dir (still in use)") } else { $removed.Add("folder: $dir") }
    }
    if (-not $SelectedCopyExisted -and (Test-Path -LiteralPath $selectedCopy)) {
        Remove-Item -LiteralPath $selectedCopy -Force
        $removed.Add("file: $selectedCopy")
    }
}

# Removes the files in e2e\screenshots written since -Since; failure.png stays with -KeepFailure.
function Remove-RunScreenshots {
    param([datetime]$Since, [bool]$KeepFailure)
    if (-not (Test-Path -LiteralPath $screenshotsDir)) { return }
    $failure = Join-Path $screenshotsDir 'failure.png'
    $files = @(Get-ChildItem -LiteralPath $screenshotsDir -File -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -ge $Since -and -not ($KeepFailure -and $_.FullName -eq $failure) })
    $gone = 0
    foreach ($f in $files) {
        try { Remove-Item -LiteralPath $f.FullName -Force -ErrorAction Stop; $gone++ } catch { $notes.Add("could not remove $($f.FullName)") }
    }
    if ($gone) { $removed.Add("screenshots: $gone files the run wrote in $screenshotsDir$(if ($KeepFailure -and (Test-Path -LiteralPath $failure)) { ' (failure.png kept)' })") }
    # An empty folder is all that would be left: smoke.mjs makes it again when it runs.
    if (-not @(Get-ChildItem -LiteralPath $screenshotsDir -Force -ErrorAction SilentlyContinue).Count) {
        Remove-Item -LiteralPath $screenshotsDir -Force -ErrorAction SilentlyContinue
    }
}

# Keeps the newest $logsKept logs of each kind.
function Remove-OldLogs {
    foreach ($kind in 'build', 'smoke') {
        $old = @(Get-ChildItem -LiteralPath $stateDir -File -Filter "$kind-*.log" -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -Skip $logsKept)
        foreach ($f in $old) { Remove-Item -LiteralPath $f.FullName -Force -ErrorAction SilentlyContinue }
        if ($old.Count) { $removed.Add("logs: the $($old.Count) oldest $kind-*.log (the last $logsKept stay)") }
    }
}

# This build's app, started since -Since, still running: after Ctrl+C node exits without
# smoke.mjs's own cleanup, and the app may still hold its temporary folder. Only the one this
# checkout's smoke started (it opens this checkout's examples\demo): a run from another checkout
# may use the same build when they share CARGO_TARGET_DIR (SDB-80).
function Stop-LeftoverApp([datetime]$Since) {
    $exe = (Join-Path $release 'spelaion-desktop.exe').ToLowerInvariant()
    $demo = (Join-Path $root 'examples\demo').ToLowerInvariant()
    foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = 'spelaion-desktop.exe'")) {
        if ("$($p.ExecutablePath)".ToLowerInvariant() -eq $exe -and $p.CreationDate -ge $Since -and "$($p.CommandLine)".ToLowerInvariant().Contains($demo)) {
            Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
            $notes.Add("stopped the app the interrupted smoke left (pid $($p.ProcessId))")
        }
    }
}

# A killed run's children keep going (node and the app, a build, a compose up): each process
# whose parent was that run and that started after it, with what it started. Skipped when the
# pid now belongs to another process, whose children are not the run's.
function Stop-OrphanedProcesses([int]$ParentId, [datetime]$Since) {
    if (-not (Get-Process -Id $ParentId -ErrorAction SilentlyContinue)) {
        foreach ($p in @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $ParentId")) {
            if ($p.CreationDate -ge $Since) {
                & taskkill.exe /T /F /PID $p.ProcessId 2>&1 | Out-Null
                $notes.Add("stopped $($p.Name) (pid $($p.ProcessId)) and what it started: the interrupted run left it running")
            }
        }
    }
    Stop-LeftoverApp $Since
}

# Finishes the cleanup of a run that was killed before its own (run.json is still there).
function Complete-InterruptedRun {
    $run = Read-RunFile
    if ($null -eq $run) { return }
    if (Test-RunAlive $run) {
        throw "$runFile belongs to a run that is still going (powershell pid $($run.Pid)) without the run lock. If no such run is going, delete that file."
    }
    $since = [datetime]$run.Start
    Write-Phase "Finishing the cleanup of an interrupted run (started $($since.ToString('yyyy-MM-dd HH:mm:ss')), pid $($run.Pid))"
    $notes.Add("an earlier run (started $($since.ToString('yyyy-MM-dd HH:mm:ss')), pid $($run.Pid)) was killed before its cleanup: its cleanup was finished first")
    Stop-OrphanedProcesses ([int]$run.Pid) $since
    if ($run.Started) {
        Remove-RunContainers -Before @($run.Containers | Where-Object { $_ }) -BeforeNetworks @($run.Networks | Where-Object { $_ }) -Keep ([bool]$run.KeepContainers) -Log $smokeLog
    }
    Remove-RunTempFolders -TempBefore @($run.TempFolders | Where-Object { $_ }) -SelectedCopyExisted ([bool]$run.SelectedCopyExisted)
    # Its verdict is unknown: a failure.png it wrote stays.
    if (-not $KeepArtifacts) { Remove-RunScreenshots -Since $since -KeepFailure $true }
    Remove-Item -LiteralPath $runFile -Force
}

# The run lock: a named mutex, held until the end of the cleanup. Windows releases it when the
# process ends, also when it is killed. Global\ covers every session of this machine; Local\
# is the fallback where Global\ is refused.
function Enter-RunLock {
    foreach ($name in "Global\$lockName", "Local\$lockName") {
        try { $m = New-Object System.Threading.Mutex($false, $name) } catch [System.UnauthorizedAccessException] { continue }
        try {
            if ($m.WaitOne(0)) { return $m }
        } catch [System.Threading.AbandonedMutexException] {
            # Ours now; its last owner ended without releasing it (killed).
            $notes.Add('the run lock was abandoned: an earlier run ended without its cleanup')
            return $m
        }
        $m.Dispose()
        return $null
    }
    throw "could not create the run lock ($lockName)"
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
        Ok = [bool]($lines | Where-Object { $_ -match '^OK\.' -or $_ -match '^Passed with a step selection' -or $_ -match '^All \d+ steps pass alone\.' })
        # -EachAlone: the steps that failed alone twice, and the ones that passed on the second run.
        Alone = @($lines | Where-Object { $_ -match 'fail alone twice' -or $_ -match '^  #\d+ ' -or $_ -match '^Passed only on the second run alone' })
    }
}

# --- the plan ---------------------------------------------------------------------------------

$services = Get-ComposeServices
$project = Get-ComposeProject
$defaultServices = @($services | Where-Object { $_.Profiles.Count -eq 0 } | ForEach-Object { $_.Name })
$profileServices = @(Get-SmokeProfileServices $services)
$composeBase = @('compose', '-f', $composeFile)

$smokeArguments = @($SmokeArgs | Where-Object { $null -ne $_ })
if ($ManualHalf) {
    $clash = @($smokeArguments | Where-Object { $_ -eq '--from' -or $_ -eq '--only' })
    if ($clash.Count) {
        Write-Host "ERROR: -ManualHalf already selects --from `"$manualHalfStep`": it cannot be combined with $($clash[0])." -ForegroundColor Red
        exit 2
    }
    $smokeArguments += @('--from', $manualHalfStep)
}
if ($EachAlone) { $smokeArguments += '--each-alone' }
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

$runStart = Get-Date
$runStamp = $runStart.ToString('yyyyMMdd-HHmmss')
$buildLog = Join-Path $stateDir "build-$runStamp.log"
$smokeLog = Join-Path $stateDir "smoke-$runStamp.log"

# smoke.mjs prints UTF-8 (step marks, arrows); the console shows it only in this code page.
$oldEncoding = [Console]::OutputEncoding
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)

if ($DryRun) {
    $branch = (Invoke-Program -File 'git' -Arguments @('-C', $root, 'rev-parse', '--abbrev-ref', 'HEAD') -Quiet).Output.Trim()
    $commit = (Invoke-Program -File 'git' -Arguments @('-C', $root, 'rev-parse', '--short', 'HEAD') -Quiet).Output.Trim()
    Write-Host "Dry run: nothing is built, started, run or removed, and no run lock is taken."
    Write-Host "Repository: $root ($branch at $commit)"
    Write-Phase 'Before anything'
    Write-Host "  takes the run lock (mutex Global\$lockName): if another run holds it, stops at once."
    $earlier = Read-RunFile
    if ($null -eq $earlier) {
        Write-Host "  no $runFile`: no interrupted run to clean up."
    } elseif (Test-RunAlive $earlier) {
        Write-Host "  $runFile belongs to a run still going (pid $($earlier.Pid)): a real run now would stop."
    } else {
        Write-Host "  $runFile is from a run that was killed (pid $($earlier.Pid), started $($earlier.Start)):"
        Write-Host "    its cleanup is finished first: its leftover processes, the containers and networks it created"
        Write-Host "    (by the rules below, from its own record), its spelaion-e2e-* folders and screenshots."
    }
    Write-Phase 'Builds'
    if ($listOnly) {
        Write-Host "  none: --list only prints the steps"
    } elseif ($NoBuild) {
        Write-Host "  -NoBuild: reuse $release (spelaion-desktop.exe, spelaiondb.exe and the plugins already there)"
        $b = Test-BuildRecord
        switch ($b.State) {
            'same' { Write-Host "  $($b.Message)" }
            'stale' {
                if ($AllowStaleBuild) { Write-Host "  STALE: $($b.Message); -AllowStaleBuild: runs anyway and the summary warns" -ForegroundColor Yellow }
                else { Write-Host "  STALE: $($b.Message); a real run refuses (build again, or -AllowStaleBuild)" -ForegroundColor Red }
            }
            'unknown' { Write-Host "  WARNING: $($b.Message); a real run goes on and the summary warns" -ForegroundColor Yellow }
        }
    } else {
        Write-Host "  in apps\desktop: npm run build"
        Write-Host "  in apps\desktop, CARGO_BUILD_JOBS=$($BuildJobs): npx tauri build --no-bundle -- -p spelaion-desktop -p spelaion-cli -p spelaion-plugin-fetch --features spelaion-desktop/e2e"
        Write-Host "  in the repository: target\release\spelaion-fetch-plugins.exe --into target/release"
        Write-Host "  records the commit and the working tree it built in $buildFile (now: $(Format-TreeState (Get-TreeState)))"
        Write-Host "  log: $buildLog"
    }
    if (-not $listOnly) {
        Write-Phase "Services (compose project '$project')"
        Write-Host "  records what exists now in $runFile, so a killed run can be cleaned up by the next one"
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
        Write-Host "  temporary folders: only $tempRoot\spelaion-e2e-* folders that appear during the run, and that no other checkout's smoke wrote, are removed."
        if ($KeepArtifacts) {
            Write-Host "  -KeepArtifacts: screenshots and logs stay."
        } else {
            Write-Host "  screenshots: files in $screenshotsDir written during the run are removed (failure.png stays if the smoke does not pass)."
            Write-Host "  logs: only the last $logsKept build-*.log and smoke-*.log in $stateDir stay."
        }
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
    if ($ManualHalf) { Write-Host "  -ManualHalf: --from `"$manualHalfStep`" (the steps CI's Windows smoke does not run)" }
    if ($h2Note) { Write-Host "  $h2Note" }
    Write-Host "  in apps\desktop: $([FullSmokeProcess]::CommandLine('node', @('e2e/smoke.mjs') + $smokeArguments))"
    Write-Host "  log: $smokeLog; summary: $summaryFile"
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
$lock = Enter-RunLock
if ($null -eq $lock) {
    Write-Host "ERROR: another full-smoke run is going on this machine (it holds the lock Global\$lockName)." -ForegroundColor Red
    Write-Host "Two runs would start the same ports and remove each other's containers. Wait for it to end, then run again." -ForegroundColor Red
    [Console]::OutputEncoding = $oldEncoding
    exit 3
}

$times = [ordered]@{}
$summary = New-Object System.Collections.Generic.List[string]
$smokeResult = $null
$exitCode = 1
$started = $false            # whether this run may have created or started containers
$recordWritten = $false      # whether run.json is this run's
$before = @()
$beforeNetworks = @()
$tempBefore = @(Get-E2eTempFolders)
$selectedCopyExisted = Test-Path -LiteralPath $selectedCopy
$smokeStart = $null
$oldJobs = $env:CARGO_BUILD_JOBS

# run.json: what existed before this run, so that the next run can finish this one's cleanup
# if this one is killed (a killed process never reaches `finally`).
function Save-RunFile {
    $state = [pscustomobject]@{
        Pid = $PID
        Start = $runStart.ToString('o')
        KeepContainers = [bool]$KeepContainers
        Started = $started
        Containers = @($before)
        Networks = @($beforeNetworks)
        TempFolders = @($tempBefore)
        SelectedCopyExisted = $selectedCopyExisted
    }
    ConvertTo-Json $state -Depth 4 | Set-Content -LiteralPath $runFile -Encoding UTF8
    $script:recordWritten = $true
}

function Write-Summary([string]$text, [string]$color = 'Gray') {
    $summary.Add($text)
    Write-Host $text -ForegroundColor $color
}

try {
    # A killed run's leftovers first, or this run would count its containers as existing.
    Complete-InterruptedRun

    if ($RemoveKeptContainers) {
        # Everything there now counts as existing before, except what kept.json lists.
        Write-Phase 'Removing the containers earlier -KeepContainers runs left'
        Remove-RunContainers -Before @(Get-Containers) -BeforeNetworks @(Get-ProjectNetworks $project) -Keep $false -Log $smokeLog
        $exitCode = 0
        return
    }

    # Everything a run needs, checked before anything is built or started.
    $missing = @('node', 'docker', 'python' | Where-Object { -not (Get-Command $_ -ErrorAction SilentlyContinue) })
    if (-not $NoBuild) { $missing += @('npm', 'cargo' | Where-Object { -not (Get-Command $_ -ErrorAction SilentlyContinue) }) }
    if ($missing.Count) { throw "not on the PATH: $($missing -join ', ')" }

    # Step names are checked before the build: a typo should not cost one. --list starts nothing.
    if (-not $listOnly -and $smokeArguments.Count) {
        $check = Invoke-Program -File 'node' -Arguments (@('e2e/smoke.mjs', '--list') + $smokeArguments) -WorkDir $desktop -Quiet
        if ($check.Code -ne 0) {
            Write-Host $check.Output
            $exitCode = $check.Code
            throw "smoke.mjs --list rejected the arguments (exit code $($check.Code))"
        }
    }

    if ($NoBuild -and -not $listOnly) {
        foreach ($f in 'spelaion-desktop.exe', 'spelaiondb.exe') {
            if (-not (Test-Path -LiteralPath (Join-Path $release $f))) { throw "-NoBuild, but $release has no $f" }
        }
        $b = Test-BuildRecord
        switch ($b.State) {
            'same' { Add-Content -LiteralPath $smokeLog -Encoding UTF8 -Value $b.Message }
            'stale' {
                if (-not $AllowStaleBuild) { throw "-NoBuild, but $($b.Message). Build again (without -NoBuild), or add -AllowStaleBuild to test that build anyway" }
                $notes.Add("WARNING, STALE BUILD (-AllowStaleBuild): $($b.Message)")
            }
            'unknown' { $notes.Add("WARNING: $($b.Message)") }
        }
    }

    if (-not $listOnly) { Save-RunFile }

    if (-not $NoBuild -and -not $listOnly) {
        # A build that fails or is stopped leaves target/release in between: no record.
        if (Test-Path -LiteralPath $buildFile) { Remove-Item -LiteralPath $buildFile -Force }
        $treeBefore = Get-TreeState
        Write-Phase 'Frontend: npm run build'
        $times['frontend (npm run build)'] = (Invoke-Checked -What 'npm run build' -File (Get-Command npm.cmd).Source -Arguments @('run', 'build') -WorkDir $desktop -Log $buildLog).Seconds
        Write-Phase "Release e2e build (CARGO_BUILD_JOBS=$BuildJobs)"
        # The jobs cap keeps Windows' paging file from running out while other sessions build
        # (SDB-168). tauri runs npm run build again first; the separate run above fails fast.
        $env:CARGO_BUILD_JOBS = "$BuildJobs"
        $times['app, CLI and fetcher (tauri build)'] = (Invoke-Checked -What 'tauri build' -File (Get-Command npx.cmd).Source -WorkDir $desktop -Log $buildLog -Arguments @(
            'tauri', 'build', '--no-bundle', '--', '-p', 'spelaion-desktop', '-p', 'spelaion-cli', '-p', 'spelaion-plugin-fetch', '--features', 'spelaion-desktop/e2e')).Seconds
        Write-Phase 'Plugins: spelaion-fetch-plugins --into target/release'
        $times['plugins (fetch)'] = (Invoke-Checked -What 'spelaion-fetch-plugins' -File (Join-Path $release 'spelaion-fetch-plugins.exe') -Arguments @('--into', $release) -Log $buildLog).Seconds
        $treeAfter = Get-TreeState
        if ($treeAfter.Head -ne $treeBefore.Head -or $treeAfter.DirtyHash -ne $treeBefore.DirtyHash) {
            $notes.Add("WARNING: the working tree changed during the build (from $(Format-TreeState $treeBefore) to $(Format-TreeState $treeAfter)); build.json records the second")
        }
        $record = [pscustomobject]@{
            Head = $treeAfter.Head
            Dirty = $treeAfter.Dirty
            DirtyFiles = @($treeAfter.DirtyFiles)
            DirtyHash = $treeAfter.DirtyHash
            AppWriteTime = Get-AppWriteTime
            Built = (Get-Date).ToString('o')
        }
        ConvertTo-Json $record -Depth 3 | Set-Content -LiteralPath $buildFile -Encoding UTF8
    }

    if (-not $listOnly) {
        Write-Phase "Services (compose project '$project')"
        if ((Invoke-Program -File 'docker' -Arguments @('info', '--format', '{{.ServerVersion}}') -Quiet).Code -ne 0) { throw 'Docker is not running' }
        $before = @(Get-Containers)
        $beforeNetworks = @(Get-ProjectNetworks $project)
        Add-Content -LiteralPath $smokeLog -Encoding UTF8 -Value (@('Containers before the run:') + @($before | ForEach-Object { "  $($_.Id.Substring(0, 12)) $($_.Name) $($_.State) $($_.Project)/$($_.Service)" }))
        $started = $true
        # Recorded before `up`, so that a run killed during it is cleaned up by the next one.
        Save-RunFile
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
    if ($null -eq $smokeResult -and $smokeStart) { Stop-LeftoverApp $smokeStart }
    # Ctrl+C leaves Invoke-Program without a result: say so, or the summary reads like a stop for
    # another reason.
    if ($null -eq $smokeResult -and $smokeStart) { $notes.Add('interrupted during the smoke (Ctrl+C): no verdict') }
    $containersClean = $true
    if ($started) {
        try { Remove-RunContainers -Before $before -BeforeNetworks $beforeNetworks -Keep ([bool]$KeepContainers) -Log $smokeLog }
        catch { $containersClean = $false; $notes.Add("container cleanup failed: $($_.Exception.Message)") }
    }
    if (-not $RemoveKeptContainers) { Remove-RunTempFolders -TempBefore $tempBefore -SelectedCopyExisted $selectedCopyExisted }
    $passed = $false
    $s = $null
    if ($smokeResult) {
        $s = Get-SmokeSummary $smokeResult.Output
        $passed = [bool]($s.Ok -and $smokeResult.Code -eq 0 -and -not $s.FailedAt)
    }
    if (-not $KeepArtifacts -and -not $RemoveKeptContainers) {
        Remove-RunScreenshots -Since $runStart -KeepFailure (-not $passed)
        Remove-OldLogs
    }
    # The record goes only once the containers are dealt with: if their cleanup failed, the next
    # run tries again from it.
    if ($recordWritten) {
        if ($containersClean) { Remove-Item -LiteralPath $runFile -Force -ErrorAction SilentlyContinue }
        else { $notes.Add("kept $runFile`: the next run finishes this cleanup (start Docker first)") }
    }

    Write-Phase 'Summary'
    foreach ($k in $times.Keys) { Write-Summary ('  {0,-36} {1}' -f $k, (Format-Duration $times[$k])) }
    if ($s) {
        if ($s.FailedAt) {
            Write-Summary "  FAILED: $($s.Passed) step lines passed, then `"$($s.FailedAt)`" failed" 'Red'
            if ($s.Error) { Write-Summary "    $($s.Error)" }
            if ($s.Where) { Write-Summary "    $($s.Where)" }
            Write-Summary "    screenshot: $(Join-Path $screenshotsDir 'failure.png')"
        } elseif ($s.Alone.Count) {
            Write-Summary '  EACH STEP ALONE:' $(if ($passed) { 'Yellow' } else { 'Red' })
            foreach ($a in $s.Alone) { Write-Summary "    $($a.Trim())" }
        } elseif ($passed) {
            # Counted from the step lines printed: nested steps print a line of their own, so this can
            # differ from smoke.mjs --list.
            Write-Summary "  PASSED: $($s.Passed) step lines" 'Green'
        } else {
            Write-Summary "  smoke.mjs ended with exit code $($smokeResult.Code) after $($s.Started) steps" $(if ($smokeResult.Code) { 'Red' } else { 'Gray' })
        }
    }
    if (Test-Path -LiteralPath $buildLog) { Write-Summary "  build log: $buildLog" }
    if (Test-Path -LiteralPath $smokeLog) { Write-Summary "  smoke log: $smokeLog" }
    if ($removed.Count) { Write-Summary '  removed:'; foreach ($r in $removed) { Write-Summary "    $r" } } else { Write-Summary '  removed: nothing' }
    foreach ($n in $notes) { Write-Summary "  $n" $(if ($n -like 'WARNING*' -or $n -like 'REFUSED*') { 'Yellow' } else { 'Gray' }) }
    try {
        $head = @("full-smoke.ps1 run of $($runStart.ToString('yyyy-MM-dd HH:mm:ss')), exit code $exitCode",
            "arguments: $(@($PSBoundParameters.Keys | Where-Object { $_ -ne 'SmokeArgs' } | ForEach-Object { "-$_" }) -join ' ') $([FullSmokeProcess]::CommandLine('smoke.mjs', $smokeArguments))", '')
        [IO.File]::WriteAllLines($summaryFile, [string[]]($head + $summary), (New-Object System.Text.UTF8Encoding($false)))
        Write-Host "  (this summary is also in $summaryFile)"
    } catch { Write-Host "  could not write $summaryFile`: $($_.Exception.Message)" }
    [Console]::OutputEncoding = $oldEncoding
    $lock.ReleaseMutex()
    $lock.Dispose()
}
exit $exitCode
