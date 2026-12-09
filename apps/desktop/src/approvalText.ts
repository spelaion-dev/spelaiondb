// What the approval dialog draws of an agent's statement (ADR-071, point 10): the text as it
// will run, never cut, with every character that would hide or reorder what is read shown as a
// visible escape. Pure, so `scripts/approval-text.test.mjs` checks it with `node --test`.

/** A piece of the statement: plain text, or one character drawn as its escape. */
export type StatementPiece = { kind: "text"; text: string } | { kind: "escape"; text: string; codePoint: number };

/** Characters that reorder text (bidirectional controls) or are invisible: zero-width ones,
 *  the line and paragraph separators, the soft hyphen, the byte order mark. */
const INVISIBLE = new Set([
  0x00ad, 0x061c, 0x180e, 0x200b, 0x200c, 0x200d, 0x200e, 0x200f, 0x2028, 0x2029, 0x202a, 0x202b, 0x202c, 0x202d,
  0x202e, 0x2060, 0x2061, 0x2062, 0x2063, 0x2064, 0x2066, 0x2067, 0x2068, 0x2069, 0xfeff,
]);

/** Whether a character is drawn as its escape: a control character (but a tab, a line feed and
 *  a carriage return before a line feed, which only lay the text out), or one of `INVISIBLE`. */
function escaped(codePoint: number, next: number | undefined): boolean {
  if (codePoint === 0x09 || codePoint === 0x0a) return false;
  if (codePoint === 0x0d) return next !== 0x0a;
  return codePoint < 0x20 || (codePoint >= 0x7f && codePoint <= 0x9f) || INVISIBLE.has(codePoint);
}

/** `U+202E`, as the dialog writes an escaped character. */
export function escapeText(codePoint: number): string {
  return `U+${codePoint.toString(16).toUpperCase().padStart(4, "0")}`;
}

/** The statement in pieces: runs of plain text, and each escaped character on its own. The
 *  pieces' text joined back is the statement with each escaped character replaced by its
 *  escape; nothing is dropped or cut. */
export function statementPieces(statement: string): StatementPiece[] {
  const pieces: StatementPiece[] = [];
  let plain = "";
  const chars = Array.from(statement);
  chars.forEach((char, index) => {
    const codePoint = char.codePointAt(0) ?? 0;
    if (escaped(codePoint, chars[index + 1]?.codePointAt(0))) {
      if (plain) pieces.push({ kind: "text", text: plain });
      plain = "";
      pieces.push({ kind: "escape", text: escapeText(codePoint), codePoint });
    } else {
      plain += char;
    }
  });
  if (plain) pieces.push({ kind: "text", text: plain });
  return pieces;
}

/** How many escaped characters a statement has: the dialog says so, since one may be what an
 *  agent hid. */
export function escapedCount(statement: string): number {
  return statementPieces(statement).filter((piece) => piece.kind === "escape").length;
}

/** A name from the request (the connection's, the client's, the target's), drawn on one line:
 *  every character `statementPieces` escapes, and the line breaks too. */
export function visibleName(text: string): string {
  return Array.from(text)
    .map((char, index, chars) => {
      const codePoint = char.codePointAt(0) ?? 0;
      return codePoint === 0x09 || codePoint === 0x0a || codePoint === 0x0d || escaped(codePoint, chars[index + 1]?.codePointAt(0))
        ? `‹${escapeText(codePoint)}›`
        : char;
    })
    .join("");
}

/** The whole seconds left before `deadlineMs`, never below 0. */
export function secondsLeft(deadlineMs: number, nowMs: number): number {
  return Math.max(0, Math.ceil((deadlineMs - nowMs) / 1000));
}

/** The time left as the dialog writes it: `1:05`, `0:09`. */
export function timeLeftText(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  return `${minutes}:${String(seconds % 60).padStart(2, "0")}`;
}

/** Where the dialog's focus starts: always Deny (ADR-071, point 10). */
export const APPROVAL_FOCUS_START = "deny" as const;

/** What a key pressed on the dialog itself does. Escape only puts the request aside, still
 *  waiting in the MCP page's Activity; Enter and Space press the button that has the focus, as
 *  on any button, and the focus starts on Deny. Approve has no key of its own: no key is ever
 *  read as approving. */
export function approvalKey(key: string): "later" | null {
  return key === "Escape" ? "later" : null;
}
