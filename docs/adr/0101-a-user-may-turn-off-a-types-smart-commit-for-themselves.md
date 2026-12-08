# ADR-101: A user may turn off a connection type's smart commit for themselves

- **Status:** Accepted (implemented in SDB-593)
- **Date:** 2026-12-03 (Pablo asked for it, comparing with DBeaver's connection type options)
- **Supersedes:** ADR-031, point 6, "no layer can switch it off", for `smart_commit` in the
  personal layer only; ADR-029, point 5, "Safeguards only add up", for the same key; ADR-098,
  point 4, where it says a waiver never touches smart commit
- **Builds on:** ADR-029 (connection types), ADR-031 (transactions), ADR-098 (personal waivers),
  ADR-022 (repository trust), ADR-081 (idle transactions)
- **Decides:** SDB-592

## Context
The built-in Production type has smart commit on (ADR-031, point 6). Before the first statement
that is not a read, a session in auto-commit switches to manual, and that write waits for Commit
or Rollback. No layer can switch it off. A user who works on Production all day, and wants every
statement committed as it runs, cannot have that on any Production connection. Toggling
auto-commit in a tab does not help either, because smart commit belongs to the type and not to the tab.

DBeaver lets a user change both "Auto-commit by default" and "Smart commit mode" in a connection
type's settings, Production included. ADR-098 already accepted the same kind of exception for
the editor's two questions: a person may loosen, for themselves, what a built-in or personal type
asks of them, while a team type stays as the team set it. Smart commit is the one safeguard of
that kind left out of it.

## Decision
1. **A third personal waiver.** A type in the personal `connection-types.toml` may say
   `waive_smart_commit = true`. For this user, that type's sessions then stay in auto-commit
   when a write runs. It follows ADR-098's points 1 and 2 exactly:
   - It is a new key rather than `smart_commit = false`, so a file written before this ADR loosens nothing.
   - It applies to built-in types (Production included) and to types defined only in the
     personal layer.
   - It is ignored on a type that any trusted folder's `.spelaion/connection-types.toml`
     defines, and Settings says why.
   - In a team's file it is an error that names the file.
2. **Resolved by the core, where ADR-098's waivers are.** `Resolved::editor_safeguards(config)`
   applies it alongside the other two. The sessions that read smart commit today read it from
   there, and nothing else changes. The strict safeguards, which every other caller reads, keep
   `smart_commit` as the type set it.
3. **What it turns off:** only the switch to manual before a write. The user can still turn
   auto-commit off in a tab, and Commit, Rollback and the transaction badge work as before.
4. **What it never touches:**
   - `manual_commit`. No built-in type sets it, and a personal type that sets it is the user's own
     choice to undo, so it needs no waiver. A team type that sets it stays as set.
   - Idle transaction rollback (`close_idle_transaction_after`, ADR-081) and closing that asks while a
     transaction is open (ADR-031, point 7).
   - The questions: `confirm_data_changes` still asks unless it is waived too (ADR-098), and the
     destructive risks always ask.
   - Read-only connections, agents and `confirm_agent_writes`, table edits (their own
     transaction), saved tasks, imports, backups and session setup.
   - A trusted repository's pinned safeguards (ADR-022). They are read from repository files,
     never from the personal layer.
5. **Where it is set:** Settings › Connection types, in the type's editor, next to ADR-098's two
   switches, as "Don't make my writes wait for Commit". It is shown when the type has smart
   commit, with the same line saying it is for this user only. On a team type it is off and
   disabled, with the reason. The list of types says when it is off for this user, and the
   type's description no longer claims that writes wait for Commit.
6. **`spelaiondb check`** lists it with ADR-098's waivers: for this user, which Production types
   (any type with smart commit before the waiver) have it, printed after the findings and never
   changing the exit status.

## Alternatives
- **No change, and a personal type instead.** A personal type with `confirm_data_changes = true`
  and no smart commit already gives auto-commit with questions. But the user must re-type every
  connection, and a team cannot require Production's handling of it, which is what this
  ADR keeps.
- **Turn smart commit off for built-in Production by default.** It weakens the default for
  everyone to suit one way of working. A user who wants it off can now say so.
- **A per-tab "don't hold writes" switch.** It comes back with every tab, which is what the user
  asked to stop.
- **Letting a user loosen team types as well.** It would undo what a team agreed in its
  repository (ADR-029, point 5).

## Consequences
- ADR-031's smart commit stays on for built-in Production by default and for every team type.
  Only this user, on types no team defines, can turn it off.
- A user with the waiver commits every write as it runs on that type, as in any auto-commit
  session. The confirmation before data changes is what stands between a slip and the data, unless
  that is waived too.

## What would change this
- If teams want to forbid this waiver on built-in Production for their members, ADR-098's
  proposed team setting (`[types.prod] waivable = false`) would cover it as well.
- If users want it per connection, a personal per-connection override, never in a repository.
