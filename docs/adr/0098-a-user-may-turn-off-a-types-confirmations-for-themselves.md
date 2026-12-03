# ADR-098: A user may turn off a connection type's data change and execution confirmations for themselves

- **Status:** Accepted (implemented in SDB-563; extended by ADR-101: a third waiver,
  `waive_smart_commit`, so point 4's "smart commit" no longer holds)
- **Date:** 2026-12-02 (recommended option, under Pablo's standing yes for v0.20)
- **Supersedes:** ADR-029, point 5, "Safeguards only add up", for `confirm_data_changes` and
  `confirm_execution` in the personal layer only
- **Builds on:** ADR-029 (connection types), ADR-022 (repository trust), ADR-037 (session
  setup), ADR-053 (read-only connections), ADR-071 (`confirm_agent_writes`)
- **Decides:** SDB-563

## Context
On a Production connection the editor asks before every statement that is not a read: "Run
these statements? … Changes data where the connection's type asks first". ADR-029 made a
type's safeguards only add up across layers, so no file can switch one off: a user who works on
Production all day, and knows it, is asked before every `INSERT`. Pablo asked for a way to turn
that question off and, given the choice, picked "Allow turning off".

What ADR-029 protects matters more than the question itself:
- the destructive risks (`DROP`, `TRUNCATE`, `DELETE` or `UPDATE` of every row, what a server
  may read otherwise) ask on every type, whatever it says (`guard.rs`'s `destructive`);
- a team agrees, through its trusted `.spelaion/connection-types.toml`, on what its types ask;
- Production's session setup may run only reads and session settings (ADR-037), because it runs
  by itself on every new session;
- read-only connections and agents have barriers of their own (ADR-053, ADR-071).

## Decision
1. **Two personal waivers.** A type in the personal `connection-types.toml` may say
   `waive_confirm_data_changes = true` and `waive_confirm_execution = true`. Each turns off that
   question in the editor, for this user only. The keys are new rather than a `false` for the
   old ones, because a personal file written before this ADR may already say
   `confirm_data_changes = false` without having meant to turn anything off.
2. **Only on types the team does not define.** A waiver applies to a built-in type (Production
   included) and to a type defined only in the personal layer. A type that any trusted folder's
   `.spelaion/connection-types.toml` defines stays as strict as the team set it: the waiver is
   ignored there, and Settings says why. A waiver in a team's file is an error that names the
   file, like any key a team file may not have, so a repository can never loosen anyone.
3. **What a waiver turns off:** the editor's questions for that risk (`Risk::DataChange`,
   `Risk::Execution`) before a run (`check_run`, `run_risks`), and the confirmation before
   applying table edits on a type that confirms data changes. The core resolves it: the
   resolver gives each connection its strict safeguards, as before, and its editor safeguards,
   with the waivers applied; only the editor's run and table edits read the latter.
4. **What a waiver never touches:**
   - the destructive risks, which still ask on every type;
   - session setup, which still allows only reads and settings where the type confirms data
     changes (ADR-037): it runs by itself, so a waiver for the questions a person answers does not
     apply to it;
   - read-only connections, agents' barriers and `confirm_agent_writes`;
   - saved tasks, imports, backups, table copies and plans, which keep their own confirmations;
   - smart commit and manual commit, and the badge.
5. **Where it is set:** Settings › Connection types, in the type's editor, under "Questions for
   you": "Don't ask me before data changes" and "Don't ask me before every run", shown when the
   type asks them, with a line saying it is for this user only and that dropping, truncating and
   changing every row still ask. On a team type they are off and disabled, with the reason. The
   list of types says which questions are off for this user.
6. **From the dialog.** When the only questions in "Run these statements?" are data changes,
   on a type the user may waive, the dialog offers "Run, and don't ask again on {type}" between
   Cancel and "Run anyway", and a line saying it is for this user only, where to turn it back on
   (Settings › Connection types) and that the destructive questions stay. It writes the same
   personal setting, then runs the statements; if the setting cannot be written, the dialog stays
   open with the error and nothing runs.
7. **`spelaiondb check`** notes, for this user, which Production types (any type that confirms
   data changes before the waiver) have a waiver, so a waiver is never forgotten. Its findings
   still read only the repository (ADR-022): the personal directory is read, when it exists,
   only for these notes, which are printed after the findings and never change the exit status,
   so a team's CI is not affected.

## Alternatives
- **A per-connection switch.** Finer, but a user with ten Production connections would turn it
  off ten times, and a new connection would ask again with no clue why. ADR-029's "What would
  change this" named it as the place for a per-connection exception; it can still come later,
  in the personal layer only.
- **"Don't ask again in this tab", until the tab closes.** Nothing to forget, but it comes back
  with every tab, which is what the user asked to stop.
- **A global switch for every question.** Recommended against: it would hide the destructive
  risks too, which are the questions that save data.
- **Letting a user loosen team types as well.** It would undo what a team agreed in its
  repository, which is the point of team types (ADR-029, point 5).

## Consequences
- ADR-029's rule that safeguards only add up still holds for every other safeguard and for
  every team layer; only these two questions, for this user, on types the team does not define,
  can be turned off.
- A user who turns off data change questions on Production is still asked before a drop, a
  truncate or a change of every row, and their writes still wait for Commit under smart commit.

## What would change this
- If teams want to forbid the waiver on built-in Production for their members, a team setting
  such as `[types.prod] waivable = false` would be the place.
- If users need it per connection, a personal per-connection override, never in a repository.
