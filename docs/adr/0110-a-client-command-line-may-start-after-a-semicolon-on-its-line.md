# ADR-110: A client command line may start after a `;` on its line

- **Status:** Accepted (implemented in SDB-541)
- **Date:** 2026-12-13
- **Amends:** ADR-078, point 2 ("nothing but white space before it on its line")
- **Builds on:** ADR-065 (one lexical scanner per dialect, read alike by every reader) and
  ADR-078 (client commands in scripts)
- **Decides:** SDB-541

## Context

ADR-078, point 2, makes a client command line (`@` and an ASCII letter) start its line: only
white space before the `@`, and no code yet in the current statement. In `a;@a'` the `@`
follows `a;` on its line, so in the script it is SQL, and the `'` opens a string. But the
statement after that `;`, read on its own, is `@a'`: there the `@` starts the text, so it is a
command line, and the `'` opens nothing. `code_ranges`, which decides where placeholders and
`${name}` variables are looked for, reads the statement one way in its script and another way
on its own. The property test `readers_agree_with_the_splitter` found it on every SQL dialect.

Nothing reaches a server either way: a statement that starts with `@` and a letter is refused
by `refuse_statement`, and by the agents' own check. But the readers disagree, which is the
family of bug ADR-065 makes structural, and the editor's resolver (`resolve.rs`) already read
such a statement as a command, since it reads each statement's text alone.

Two fixes were possible:

- **Tell the readers that read a statement alone where its line started.** That keeps
  ADR-078's line rule, but those readers only have the statement's text: the resolver's
  `client_command`, `refuse_statement`, an agent's one statement, `substitute_variables`
  and the placeholder scanner. Each would need the script around the statement, or a flag
  every caller must remember to pass; one that forgot would read the statement as today, and
  an agent's statement has no script at all.
- **Let a command line also start where a statement starts after a `;` on its line.** The
  scanner then reads the `@` in `a;@a'` as the statement on its own does. It is the rule
  SDB-514 gave psql's `\` lines (`select 1;\echo x`).

## Decision

1. **A command line starts at `@` and an ASCII letter where a statement could begin (no code
   yet in the current statement), with nothing but white space before it since its line's
   start or since the current statement's start, whichever is later.** After a `;` (or a
   MySQL `DELIMITER`, a Firebird `SET TERM` terminator) on the same line, white space alone
   may stand between the separator and the `@`. A comment before the `@` keeps it SQL, as it
   does at a line's start, and so it does on the statement's own text.
2. **The line still runs to its end**, `;` and all: `select 1; @set x = 1; select 2` is
   `select 1` and the command `@set x = 1; select 2`, as on its own, where that is already a
   command line today. Nothing new can be sent: the text after the `@` is the command's, as it
   is when the same line starts its line, and a statement that starts with `@` and a letter
   was refused wherever nothing resolves it before this decision too.
3. **Everything else in ADR-078 holds**: one rule in `scanner::command_line` for every SQL
   dialect, refused wherever nothing resolves it, agents never run one.

## Consequences

- Every SQL dialect's statements read alike with `code_ranges` alone and in their script for
  this shape; the property test no longer lets it through (`KNOWN` loses its entry).
- The few scripts that wrote SQL after a `;` on a command's line now see it as part of the
  command, as they would with the command at the line's start: `@set x = 1; select 2` gives
  `x` the value `1; select 2` (whose use is refused wherever it would end its statement, as
  for any value), and an `@echo` shows the rest as text. `select 2` is not run.

## What would make us revisit

- DBeaver, whose syntax ADR-078 follows, turns out to read `select 1; @set x = 1` otherwise
  and users bring such scripts: the rule is then decided again for both readings at once, never
  by a reader of its own.
