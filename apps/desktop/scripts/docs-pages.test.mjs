// The documentation the app and the README link to (SDB-759), run by `npm run build` with
// `node --test`, so also on a pull request that only changes the docs. An installed version keeps
// the addresses it was built with: a page that is renamed or deleted leaves a dead link in it.
// - every page the app opens (src-tauri/src/docs_site.rs) is in the guide;
// - the app opens the stable docs, and no other file of it writes one of their addresses;
// - every page of the site the README names is in the guide or the reference;
// - only a build for the smoke test can write a page to a file instead of opening it.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

const desktop = resolve(import.meta.dirname, "..");
const root = resolve(desktop, "../..");
const read = (path) => readFileSync(path, "utf8");
const SITE = "https://spelaion.dev/db/docs/";
const HOME = "src-tauri/src/docs_site.rs";

/** The file a page of the site is made from (ADR-114): `guide/mcp/` is `docs/guide/mcp.md`, and a
 *  folder's own page is its README. The site's first page, "", is not made from one. */
function source(page) {
  const path = page.replace(/\/$/, "");
  return [`docs/${path}.md`, `docs/${path}/README.md`].find((file) => existsSync(join(root, file)));
}

test("every page the app opens is in the guide", () => {
  const code = read(join(desktop, HOME));
  assert.match(code, new RegExp(`^const DOCS_SITE: &str = "${SITE.replaceAll(".", "\\.")}";$`, "m"), "the app opens the stable docs");
  const variants = /pub enum DocsPageItem \{([^}]*)\}/.exec(code)[1].match(/^\s+[A-Z]\w*(?=,$)/gm).map((name) => name.trim());
  const pages = [...code.matchAll(/^\s+Self::(\w+) => "([^"]*)",$/gm)].map(([, name, page]) => ({ name, page }));
  assert.deepEqual(pages.map(({ name }) => name), variants, "this test reads the address of every page");
  assert.ok(pages.length > 1);
  for (const { name, page } of pages) {
    if (name === "Home") {
      assert.equal(page, "");
      continue;
    }
    assert.match(page, /^guide\/[a-z-]+\/$/, `${name}: a page of the guide, as the site serves it`);
    assert.ok(source(page), `${name} opens ${SITE}${page}, but docs/${page.replace(/\/$/, "")}.md is gone: installed versions keep that address`);
  }
});

test("the addresses are written in one file of the app", () => {
  for (const folder of ["src", "src-tauri/src"]) {
    for (const name of readdirSync(join(desktop, folder), { recursive: true })) {
      if (!/\.(rs|ts|tsx|json)$/.test(name)) continue;
      const path = `${folder}/${name.replaceAll("\\", "/")}`;
      if (path !== HOME) assert.ok(!read(join(desktop, path)).includes("spelaion.dev/db/docs"), `${path} writes an address of the docs`);
    }
  }
});

test("only the e2e feature writes the pages to a file instead of opening them", () => {
  const lines = read(join(desktop, "src-tauri/src/browser.rs")).split("\n").map((line) => line.trim());
  const uses = lines.flatMap((line, index) => (/\bSWITCH\b|env::var/.test(line) ? [index] : []));
  assert.equal(uses.length, 2, "the variable's name and its one reader");
  for (const index of uses) assert.equal(lines[index - 1], '#[cfg(feature = "e2e")]', lines[index]);
});

test("every page of the site the README links to is in the guide or the reference", () => {
  const readme = read(join(root, "README.md"));
  const pages = [...readme.matchAll(/https:\/\/spelaion\.dev\/db\/docs\/([^\s)"#]*)/g)].map(([, page]) => page);
  assert.ok(pages.includes(""), "the README links to the site");
  assert.ok(pages.includes("guide/"), "the README links to the guide on the site");
  for (const page of pages) if (page !== "") assert.ok(source(page), `the README links to ${SITE}${page}, which no file of docs/ makes`);
  assert.doesNotMatch(readme, /\]\(docs\/guide\/|href="docs\/guide\//, "the README leads to the site, not to the guide's files");
});
