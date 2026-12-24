<!-- Generated from the clap definition in apps/cli by `spelaion_cli::reference`. Do not edit by hand: see docs/reference/README.md. -->

# Command-line reference

`spelaiondb` is the command-line program that ships with the app. Every command takes the global options below, before or after its name.

## Global options

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--user-dir <USER_DIR>` |  | `SPELAION_USER_DIR` | Personal configuration directory (defaults to the system one) |

## `spelaiondb plan`

Opens a saved PostgreSQL, MySQL, MariaDB, SQL Server, SQLite, DuckDB or ClickHouse execution plan locally, without connecting or executing SQL

```
spelaiondb plan [OPTIONS] <PATH>
```

Arguments:

| Argument | Description |
| --- | --- |
| `PATH` (required) | The saved execution plan file |

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--csv <CSV>` |  |  | Export the complete normalized table as formula-safe CSV instead of JSON |
| `--offset <OFFSET>` | `0` |  | Node offset of the bounded JSON page |
| `--limit <LIMIT>` | `100` |  | Number of nodes in the JSON page |

## `spelaiondb mcp`

Read-only MCP server over stdio, for AI agents

```
spelaiondb mcp [OPTIONS]
```

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--workspace <WORKSPACE>` |  |  | Directory from which to search for `.spelaion/` (defaults to the current one) |
| `--timeout <TIMEOUT>` | `30` |  | Maximum time per query, in seconds |
| `--read-only` |  |  | Every connection read-only for this server, whatever each one allows (ADR-033) |

## `spelaiondb connections`

Lists the visible connections and whether they are exposed to the MCP

```
spelaiondb connections [OPTIONS]
```

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--workspace <WORKSPACE>` |  |  | Directory from which to search for `.spelaion/` (defaults to the current one) |

## `spelaiondb trust`

Trusts a repository: allows resolving the secrets and commands of its `.spelaion/`

```
spelaiondb trust [OPTIONS] [PATH]
```

Arguments:

| Argument | Description |
| --- | --- |
| `PATH` | Repository directory (defaults to the one containing the current directory) |

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--revoke` |  |  | Revokes trust instead of granting it |

## `spelaiondb check`

Checks a repository's `.spelaion/` for a team's CI or pre-commit hook: files that do not load, passwords written in commands, private keys in the repository… Exits with 1 when it finds an error (or a warning, with --strict). It reads nothing personal for its findings; it then notes, from your own connection-types.toml, each Production-like type on which you turned a question off (ADR-098), which never fails it

```
spelaiondb check [OPTIONS] [PATH]
```

Arguments:

| Argument | Description |
| --- | --- |
| `PATH` | Repository directory (defaults to the one containing the current directory) |

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--strict` |  |  | Fail on warnings too |

## `spelaiondb audit`

Shows the latest entries of the MCP audit log

```
spelaiondb audit [OPTIONS]
```

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--limit <LIMIT>` | `20` |  | Number of entries to show |

## `spelaiondb task`

Tasks saved in the app: list them, run one now, or show its runs (ADR-089). Nothing runs on its own: to repeat a task, call `spelaiondb task run NAME` from cron or the Windows Task Scheduler

```
spelaiondb task <COMMAND>
```

### `spelaiondb task list`

Lists the tasks saved in the app, by folder, with their last run

```
spelaiondb task list
```

### `spelaiondb task run`

Runs a saved task now, as the app's Run does. A task that the run by hand would ask about (an import that replaces a table, a restore, a file run, any run on a connection whose type confirms execution) runs only with --yes. Exits with 1 unless it succeeded

```
spelaiondb task run [OPTIONS] <NAME>
```

Arguments:

| Argument | Description |
| --- | --- |
| `NAME` (required) | The task's name (case does not matter) |

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--yes` |  |  | Confirms a task that asks before it runs |

### `spelaiondb task history`

Shows a task's latest runs, from the app and from the command line

```
spelaiondb task history [OPTIONS] <NAME>
```

Arguments:

| Argument | Description |
| --- | --- |
| `NAME` (required) | The task's name (case does not matter) |

Options:

| Option | Default | Environment variable | Description |
| --- | --- | --- | --- |
| `--limit <LIMIT>` | `20` |  | Number of runs to show |
| `--log` |  |  | Prints each run's log under it |

