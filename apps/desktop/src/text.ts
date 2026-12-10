// The core gives positions in UTF-8 bytes; JavaScript indexes in UTF-16 units.

const encoder = new TextEncoder();

/** JS index corresponding to a UTF-8 byte offset within `text`. */
export function byteToIndex(text: string, byteOffset: number): number {
  let bytes = 0;
  let index = 0;
  for (const ch of text) {
    if (bytes >= byteOffset) break;
    bytes += encoder.encode(ch).length;
    index += ch.length;
  }
  return index;
}

/** `byteToIndex` for many offsets at once, in one pass over `text`: the JS index of each, in
 *  the order given. */
export function byteIndexes(text: string, byteOffsets: readonly number[]): number[] {
  const order = byteOffsets.map((offset, at) => ({ offset, at })).sort((a, b) => a.offset - b.offset);
  const out = byteOffsets.map(() => 0);
  let bytes = 0;
  let index = 0;
  let next = 0;
  for (const ch of text) {
    for (let wanted = order[next]; wanted && bytes >= wanted.offset; wanted = order[++next]) out[wanted.at] = index;
    if (next === order.length) break;
    bytes += encoder.encode(ch).length;
    index += ch.length;
  }
  for (let wanted = order[next]; wanted; wanted = order[++next]) out[wanted.at] = index;
  return out;
}

/** UTF-8 byte offset of the JS index `index` within `text` (the inverse of `byteToIndex`). */
export function indexToByte(text: string, index: number): number {
  return encoder.encode(text.slice(0, index)).length;
}

/** End of the word starting at `index` (to underline an error). */
export function wordEnd(text: string, index: number): number {
  const match = /^[\p{L}\p{N}_."$]+/u.exec(text.slice(index));
  return index + Math.max(1, match ? match[0].length : 1);
}
