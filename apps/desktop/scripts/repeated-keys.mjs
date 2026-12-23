/** The keys a JSON text gives twice in one group, as paths (`privileges.database`). `JSON.parse`
 *  keeps the last one and says nothing, so the first text would never be shown. The text must be
 *  valid JSON. */
export function repeatedKeys(text) {
  const repeated = [];
  // One entry per open group or list; `keys` is null in a list.
  const open = [];
  let key = null;
  for (const [token, , colon] of text.matchAll(/("(?:[^"\\]|\\.)*")(\s*:)?|[{}[\]]/g)) {
    if (token === "{" || token === "[") {
      const parent = open.at(-1);
      const path = parent ? [...parent.path, ...(parent.keys ? [key] : [])] : [];
      open.push({ path, keys: token === "{" ? new Set() : null });
    } else if (token === "}" || token === "]") {
      open.pop();
    } else if (colon) {
      const group = open.at(-1);
      key = JSON.parse(token.slice(0, token.length - colon.length));
      if (group.keys.has(key)) repeated.push([...group.path, key].join("."));
      group.keys.add(key);
    }
  }
  return repeated;
}
