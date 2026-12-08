// An engine's mark (SDB-363). Which file each engine shows, and why an engine has none, is
// `assets/engines/marks.json`, also read by the desktop crate's test that every engine of the
// core's catalogue is in it: a new engine cannot be added without that decision. The files
// come only from licensed sources, listed in `assets/engines/README.md`.
//
// A mark is its one-color file's shape used as a mask and painted in its `tints` entry
// (ADR-099): the brand color, or the shade or tint of it that reaches 3:1 on the surfaces marks
// are drawn on, per theme. A mark that also has a multicolored file (`colored`) is drawn as that
// file in the themes where its edge reaches 3:1 (ADR-103); `styles.css` picks by theme.
// `scripts/contrast.test.mjs` checks both against the theme tokens.
import type { CSSProperties } from "react";
import table from "../assets/engines/marks.json";
import { Icon } from "./Icons";

interface Without {
  /** What stands in: the base engine's mark (a kind of its connection), a folder or a database. */
  shows: "base" | "folder" | "database";
  why: string;
}

const MARKS = table.marks as Record<string, string>;
interface Tint {
  /** The color the mark's source gives it. */
  brand: string;
  /** What it is drawn in on each theme's surfaces. */
  light: string;
  dark: string;
}

const TINTS = table.tints as Record<string, Tint>;

interface Colored {
  /** The multicolored file. */
  file: string;
  /** The themes where it is drawn as it is. */
  themes: ("light" | "dark")[];
  /** The colors on the file's edge, which decide those themes. */
  edge: string[];
}

const COLORED = table.colored as Record<string, Colored>;
const WITHOUT = table.without as Record<string, Without>;

// Every mark's file, as the address Vite gives it.
const FILES = import.meta.glob<string>("../assets/engines/*.svg", { eager: true, query: "?url", import: "default" });
const urlOf = (name: string): string | undefined => FILES[`../assets/engines/${name}`];
const fileOf = (engine: string): string | undefined => {
  const name = MARKS[engine];
  return name ? urlOf(name) : undefined;
};

/** Engine marks are decorative: the engine name is already present in the surrounding UI.
 *  `fallback` is the engine whose mark stands in when `engine` has none of its own (a server
 *  reached through PostgreSQL's protocol shows PostgreSQL's). */
export function EngineIcon({ engine, fallback }: { engine: string | null; fallback?: string | null }) {
  const own = engine ? fileOf(engine) : undefined;
  const without = engine ? WITHOUT[engine] : undefined;
  const shown = own ? engine : without?.shows === "folder" || without?.shows === "database" ? null : fallback ?? null;
  const src = own ?? (shown ? fileOf(shown) : undefined);
  const tint = shown ? TINTS[shown] : undefined;
  if (src && tint) {
    const colored = shown ? COLORED[shown] : undefined;
    const file = colored ? urlOf(colored.file) : undefined;
    const paint = {
      "--mark": `url("${src}")`,
      "--mark-light": tint.light,
      "--mark-dark": tint.dark,
      ...(file ? { "--mark-file": `url("${file}")` } : {}),
    } as CSSProperties;
    const asFile = file ? colored?.themes.map((theme) => ` engine-mark-file-${theme}`).join("") : "";
    return <span className={`engine-icon engine-mark${asFile ?? ""}`} style={paint} aria-hidden="true" />;
  }
  // No licensed mark: a deliberate neutral one, in the interface's own icon set.
  return (
    <span className="engine-icon engine-icon-fallback" aria-hidden="true">
      <Icon name={without?.shows === "folder" ? "folderOpen" : "database"} />
    </span>
  );
}
