# ADR-115: The docs are served at `spelaion.dev/db/docs`, from our own server

- **Status:** Accepted
- **Date:** 2026-12-16 (SDB-677)
- **Builds on:** ADR-023 (the website is `https://spelaion.dev`, this product at
  `https://spelaion.dev/db`, and the schemas at `https://spelaion.dev/schema/db/`) and ADR-114
  (the docs site is built in `spelaiondb-doc` from this repository)
- **Decides:** SDB-677

## Context
ADR-114 leaves open where the built site is served. The project has a server of its own (on
Oracle's cloud) that already answers for `spelaion.dev`, and the team will deploy to it. ADR-023
puts this product's page at `/db`, so the docs cannot take that path: it is the product's front
page.

## Decision
1. **The docs are served at `https://spelaion.dev/db/docs/`** (the latest `v*` tag) and
   **`https://spelaion.dev/db/docs/next/`** (`dev`, marked as unreleased). Astro is built with
   `site: https://spelaion.dev` and `base: /db/docs` (and `/db/docs/next` for the next build).
   `/db` stays the product's own page, which links to the docs.
2. **The host is our server,** not a hosting service. `spelaiondb-doc`'s workflow builds the
   site and leaves it as a build artifact (a compressed folder per version); putting it on the
   server is a step the team does and owns (a pull from the server or a push over SSH, decided
   when it is built, SDB-681). The workflow holds no credential for the server until then.
3. **The schemas stay where ADR-023 put them,** `https://spelaion.dev/schema/db/<name>.schema.json`
   (the app already writes that URL into new files), not under the docs' path. The build leaves
   them as a folder of their own, to be served at that address.
4. **Nothing in the docs depends on the host:** every link inside the site is relative to
   `base`, so moving it to another path or host changes the build's two settings and nothing else.

## Consequences
- A reader moving from the product page to the docs, and back, stays on one domain.
- No third-party hosting account is needed, and nobody else sees the site's traffic.
- Publishing depends on the server being up and on someone with access to it; until the
  deployment step exists, a built version is copied by hand.
- The server must route `/db/docs/` and `/db/docs/next/` to static files and `/schema/db/` to the
  schemas, and must not answer `/db/docs/…` with the product page.
- Revisit if the server becomes a bottleneck or an availability problem for readers: a static
  host or a CDN in front only changes step 2.
