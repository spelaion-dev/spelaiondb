#!/usr/bin/env bash
# Frees the disk that builds take (SDB-168): deletes cargo target folders nothing is using.
#
#   scripts/clean-target.sh [--now] [--dry-run] [TARGET...]
#
# TARGET defaults to $CARGO_TARGET_DIR, else ./target. Several can be given, for example every
# worktree's: scripts/clean-target.sh .claude/worktrees/*/target
#
# Without --now a folder goes only when nothing in it changed for a day: a session that stopped
# without cleaning up leaves nothing behind for long. With --now it goes at once: run it so when
# a card is done (AGENTS.md).
#
# This script and whatever called it name the folder too (it is their argument): their command
# lines do not count.
#
# It never deletes a folder in use: one a running process was started from (a test executable,
# the app), one a running command names (rustc --out-dir, the linker, cargo with it as its
# target dir), or one whose cargo lock is held (a build running in it). Such a folder is kept
# and said so; the script ends with status 1 if it kept any.

set -u

now=false
dry=false
targets=()
for arg in "$@"; do
  case "$arg" in
    --now) now=true ;;
    --dry-run) dry=true ;;
    -h|--help) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) echo "unknown option: $arg" >&2; exit 2 ;;
    *) targets+=("$arg") ;;
  esac
done
[ ${#targets[@]} -eq 0 ] && targets=("${CARGO_TARGET_DIR:-target}")

windows=false
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) windows=true ;; esac

# The folder as an absolute path, in the forms a command line may write it.
absolute() { (cd "$1" 2>/dev/null && pwd -P); }

# This shell and its parents, as this system numbers them: one "pid" per line.
ancestors() {
  local pid=$$ parent
  while [ -n "$pid" ] && [ "$pid" -gt 1 ]; do
    echo "$pid"
    parent="$(sed 's/.*) //' "/proc/$pid/stat" 2>/dev/null | cut -d' ' -f2)"
    pid="$parent"
  done
}

# Whether a running process uses the folder (see the header).
in_use() {
  local dir="$1"
  if $windows; then
    local win pid own=""
    win="$(cygpath -w "$dir")"
    # The Windows ids of this shell and its MSYS parents, whose chain Windows may not keep.
    for pid in $(ancestors); do
      own+="$(cat "/proc/$pid/winpid" 2>/dev/null) "
    done
    # Paths in command lines come with either slash; compare both, ignoring case.
    DIR_BACK="$win" DIR_FWD="${win//\\//}" OWN_PIDS="$own" powershell.exe -NoProfile -NonInteractive -Command '
      $back = $env:DIR_BACK.ToLower(); $fwd = $env:DIR_FWD.ToLower()
      $all = @(Get-CimInstance Win32_Process)
      $byId = @{}
      foreach ($p in $all) { $byId[[int]$p.ProcessId] = $p }
      # This PowerShell, the script that started it and their parents. A parent younger than its
      # child is another process that took the id of one that ended.
      $own = @{}
      foreach ($start in @($PID) + @("$env:OWN_PIDS" -split " " | Where-Object { $_ })) {
        $p = $byId[[int]$start]
        while ($p -and -not $own.ContainsKey([int]$p.ProcessId)) {
          $own[[int]$p.ProcessId] = $true
          $parent = $byId[[int]$p.ParentProcessId]
          if ($parent -and $parent.CreationDate -gt $p.CreationDate) { break }
          $p = $parent
        }
      }
      $busy = $all | Where-Object {
        $exe = "$($_.ExecutablePath)".ToLower(); $cmd = "$($_.CommandLine)".ToLower()
        $exe.StartsWith($back) -or (-not $own.ContainsKey([int]$_.ProcessId) -and ($cmd.Contains($back) -or $cmd.Contains($fwd)))
      }
      $lock = Join-Path $env:DIR_BACK "debug\.cargo-lock"
      $locked = $false
      if (Test-Path $lock) {
        try { $f = [System.IO.File]::Open($lock, "Open", "ReadWrite", "None"); $f.Close() } catch { $locked = $true }
      }
      if ($busy -or $locked) { exit 0 } else { exit 1 }
    ' >/dev/null 2>&1
    return $?
  fi
  local pid own
  own=" $(ancestors | tr '\n' ' ')"
  for pid in /proc/[0-9]*; do
    if readlink "$pid/exe" 2>/dev/null | grep -qF "$dir/"; then return 0; fi
    [[ "$own" == *" ${pid#/proc/} "* ]] && continue
    if tr '\0' ' ' < "$pid/cmdline" 2>/dev/null | grep -qF "$dir"; then return 0; fi
  done
  local lock="$dir/debug/.cargo-lock"
  if [ -e "$lock" ] && command -v flock >/dev/null && ! flock -n "$lock" true 2>/dev/null; then return 0; fi
  return 1
}

# Whether anything in the folder changed in the last day.
recent() { [ -n "$(find "$1" -newermt '-1 day' -print -quit 2>/dev/null)" ]; }

kept=0
for target in "${targets[@]}"; do
  dir="$(absolute "$target")" || { echo "$target: no such folder"; continue; }
  if [ ! -e "$dir/CACHEDIR.TAG" ] && [ ! -d "$dir/debug" ] && [ ! -d "$dir/release" ]; then
    echo "$dir: not a cargo target folder, left alone"
    kept=1
    continue
  fi
  if in_use "$dir"; then
    echo "$dir: in use by a running build or program, kept"
    kept=1
    continue
  fi
  if ! $now && recent "$dir"; then
    echo "$dir: used in the last day, kept (--now deletes it anyway)"
    continue
  fi
  size="$(du -sh "$dir" 2>/dev/null | cut -f1)"
  if $dry; then
    echo "$dir: would delete $size"
  else
    rm -rf "$dir" && echo "$dir: deleted $size" || { echo "$dir: could not delete everything"; kept=1; }
  fi
done
exit $kept
