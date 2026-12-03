// An engine's mark (SDB-363). Which file each engine shows, and why an engine has none, is
// `assets/engines/marks.json`, also read by the desktop crate's test that every engine of the
// core's catalogue is in it: a new engine cannot be added without that decision. The files
// come only from licensed sources, listed in `assets/engines/README.md`.
//
// A multicolored mark (`colored`) is the file as it is, in both themes. A one-color mark is
// the file's shape used as a mask and painted in its `tints` entry (ADR-099): the brand color,
// or the shade or tint of it that reaches 3:1 on the surfaces marks are drawn on, per theme.
// `scripts/contrast.test.mjs` checks those values against the theme tokens.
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
const WITHOUT = table.without as Record<string, Without>;

// Every mark's file, as the address Vite gives it.
const FILES = import.meta.glob<string>("../assets/engines/*.svg", { eager: true, query: "?url", import: "default" });
const fileOf = (engine: string): string | undefined => {
  const name = MARKS[engine];
  return name ? FILES[`../assets/engines/${name}`] : undefined;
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
    const paint = { "--mark": `url("${src}")`, "--mark-light": tint.light, "--mark-dark": tint.dark } as CSSProperties;
    return <span className="engine-icon engine-mark" style={paint} aria-hidden="true" />;
  }
  if (src && shown) return <img className="engine-icon" src={src} alt="" aria-hidden="true" />;
  // No licensed mark: a deliberate neutral one, in the interface's own icon set.
  return (
    <span className="engine-icon engine-icon-fallback" aria-hidden="true">
      <Icon name={without?.shows === "folder" ? "folderOpen" : "database"} />
    </span>
  );
}
