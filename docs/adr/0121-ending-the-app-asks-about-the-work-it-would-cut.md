# ADR-121: Ending the app asks about the work it would cut

- **Status:** Accepted (implemented in SDB-815)
- **Date:** 2026-12-29
- **Builds on:** ADR-031 (quitting asks), ADR-060 (the core knows which jobs run)
- **Decides:** SDB-815

## Context

Quitting and installing an update ask about open transactions, running queries, row edits and
diagrams. An import, an export, a backup or a restore that was running was cut without a word, and
could leave half a file or a table with a part of its rows.

## Decision

1. **Quitting and installing an update ask when work that writes something is running:** an export,
   an import, a copy of a table, a backup, a restore, a file run and a saved task's run. Also when
   it runs in one transaction: hours of work may be lost, and the app cannot always tell which kind
   it is.
2. **Work that only reads for the screen does not ask:** a data search, a column's statistics, loading
   rows, comparing schemas, testing a connection. Nor does installing a plugin, which is checked
   before it is put in place and can be done again.
3. **The core says what is running** (`JobKind::leaves_half_done`, `work_cut_by_ending`), whatever tab
   or window started it, also when that tab was closed. The page does not rebuild it from events, and
   no server is asked, so one that does not answer never holds the question.
4. **It is a question of its own, before any other and before any window closes.** The work is the
   app's, not a tab's, and closing a connection's window first could already cut it.
5. **Going on cuts it at once, as before.** Cancel leaves it running.

## Alternatives

- **Ask only about what leaves something half done for certain.** A restore's file or an import's
  settings decide it, and the person cares about the time lost too.
- **One more reason in the dialog that names the tabs.** That one is asked after the connections'
  windows have closed.
- **Wait for the work to end and then quit.** The app would stay open for hours after it was told to
  close.

## Consequences

- Up to two questions in a row when there is also an open transaction, as with tabs that cannot be
  kept.
- Closing only a connection's window, or a folder, does not ask about work: it is out of this
  decision.
- Work that starts while the question is open is not named.

## What would change this

If work could go on after the app closes, or be taken up again at the next start.
