# ADR-114: The user docs live in this repository, and a separate repository builds the site from them

- **Status:** Accepted
- **Date:** 2026-12-16 (SDB-676)
- **Builds on:** ADR-012 (CI is the reviewer) and ADR-023 (the website is
  `https://spelaion.dev/db`, and it publishes the schemas)
- **Decides:** SDB-676. Where the site is served (SDB-677) is a separate decision.

## Context

SpelaionDB needs a documentation site (Astro with Starlight). The guide in `docs/guide/`, the
release notes in `docs/releases/` and the JSON schemas in `schema/` already exist here.

All the code is written by an agent and nobody reviews it line by line: the compiler, the tests
and CI are the only reviewer (ADR-012). Documentation follows the same rule. It stays true only
if it changes in the same pull request as the behavior it describes, where CI can check it. Text
kept in another repository needs a second pull request, which nothing makes anyone open, and it
falls behind.

## Decision

1. **The content lives in this repository:** `docs/guide/`, `docs/releases/`, `schema/` and
   `docs/reference/`. A change users can see updates the guide in its own pull request.
2. **Reference pages the code can give are generated, never written by hand.** A generator
   writes each into `docs/reference/` and a test fails when the committed file differs from what
   the code gives now (the way `scripts/commands.test.mjs` checks the command registry). The
   first ones: the command line, the MCP tools, the supported engines, the shortcuts and the
   configuration files.
3. **`spelaion-dev/spelaiondb-doc` holds only the site:** the Starlight configuration, the landing
   page, the theme, the script that brings the content in and the workflow that publishes it.
   It keeps no copy of the content: it reads this repository at a ref when it builds, and the
   brought-in files are in its `.gitignore`.
4. **The two are connected by an event, not by a copy.** This repository sends a
   `repository_dispatch` to `spelaiondb-doc` when a push to `dev` changes `docs/guide/`,
   `docs/releases/`, `docs/reference/` or `schema/`, and on every `v*` tag. `spelaiondb-doc` also
   rebuilds daily, so a missed event is caught up. Not a git submodule (every change here would
   need a bump commit there that someone must remember), and not a push of files into
   `spelaiondb-doc` (it needs a write token for commits nobody reads).
5. **Two versions are published:** the docs of the latest `v*` tag as the stable ones and the
   docs of `dev` as the next ones, marked as unreleased. Where they are served is decided
   apart (SDB-677); ADR-023 names `https://spelaion.dev/db`.
6. **The guide stays plain Markdown that reads well on GitHub:** no Starlight frontmatter in it.
   The site's script takes each page's title from its first heading, rewrites relative links and
   sends links to what the site does not publish (ADRs, code) to GitHub at the same ref. A link
   it cannot resolve fails the build.
7. **Not published:** ADRs, `docs/agent-map/`, `docs/ui-guidelines.md` and the contributor
   documents. They are for people and agents who change the code.
8. **The language is English,** as everywhere in the repository. Whether and where to translate
   is decided apart (SDB-693).
9. **The site's check on pull requests** (building the docs against a pull request's own
   changes) starts as an optional check and becomes required only by its own decision (SDB-689,
   SDB-690).

## Consequences
- A pull request that changes a flag, an MCP tool, an engine or a shortcut fails CI until the
  generated page is updated, and the page changes in that same pull request.
- Documentation work for a feature is part of the feature, reviewed by the same checks.
- `spelaiondb-doc` is small and rarely changes; its own pull requests are about the site.
- A docs change reaches the site minutes after it lands on `dev`, and the stable site changes
  with each release tag.
- The workflow that sends the event is under `.github/`, so CODEOWNERS applies, and it needs a
  token that may write to `spelaiondb-doc` (SDB-682).
- If this repository's docs grow so large that the site's sparse checkout becomes slow, or if
  people outside the team need to edit the docs without touching the code, revisit: move the
  guide to `spelaiondb-doc` and keep only the generated reference here.
