# ADR-118: A Spark script asks where another Spark version ends its comments elsewhere

- **Status:** Accepted (implemented in SDB-721)
- **Date:** 2026-12-22
- **Builds on:** ADR-029 (the guard's questions), ADR-037 (session setup), ADR-065 (one lexical
  scanner per dialect), ADR-079, point 6 (where servers are known to read otherwise, the core
  asks instead of guessing)
- **Decides:** SDB-721

## Context

The core reads block comments on Spark and Kyuubi as Spark 3.5.10 and 4.3.0 do (SDB-714): they
nest, and a `/*+` inside one opens nothing. Two other readings exist:

- **Spark 3.0 and older** do not nest them: a comment ends at its first `*/`.
- **Spark's `master`** also nests a `/*+` inside a comment.

So `/* /* */ drop table t -- */ select 1` is a `SELECT` to the core and a `DROP` to Spark 3.0.
Each statement is sent whole, comments included, so the server's own reading decides.

ADR-079, point 6, asks where servers leave the reading, but for engines with no dialect of ours,
by a marker or by where the script is cut. Neither fits: Spark has a dialect, and the script above
is one statement in every reading. What changes is what the statement is.

## Decision

1. **A dialect may name the other places its engine's versions end comments**
   (`Dialect::other_comments`). Spark's and Kyuubi's names the two above.
2. **The guard judges each statement as every one of them reads it**, comments blanked, and asks
   (`Risk::OtherCommentEnd`) when one of them is riskier than the core's own reading, under the
   same safeguards: a `DROP`, a `TRUNCATE` or a change of every row on every connection type, and
   a data change where the type confirms them. A statement that already asks for as much keeps its
   own question. It cannot be turned off with "Don't ask again" (ADR-098).
3. **The core does not guess that a version would refuse the statement.** Text left over from a
   comment (`… */ select 1`) is usually a syntax error there, but some commands (`SET`, `ADD
   JAR`) take any text. So a commented-out block with a comment inside it may ask when it holds a
   risky statement, and on Production whenever its rest is not a read.
4. **A session setup that is restricted (ADR-037) must pass as every version reads it**: nobody is
   asked before it runs.
5. A script whose comments hold no other comment is read alike by every version and asks nothing
   new.

Spark and Kyuubi have no read-only mode and agents never see them (ADR-020), so there is no
barrier to change there. An engine that gets one must refuse what any of its versions would run.

## Options not taken

- **Ask the server its version and read as it does.** The guard also reads scripts with no
  session open, Kyuubi's version is not its engine's, and vendors' builds carry patches of other
  versions.
- **Ask before every nested comment.** Simpler, but it asks about comments that hide nothing.
- **Refuse them.** They are valid on the versions in use.
- **Strip the comments before sending.** What runs is the text the user wrote, hints included.

## What would make us revisit

- Spark releases `master`'s reading: it becomes the core's, and today's one of the others.
- The question turns out to be common on scripts people use.
