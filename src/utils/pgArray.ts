/**
 * PostgreSQL array literals (`{a,b,"c d"}`), shared by the SQL exporter and
 * the cell editor so an array is written the same way wherever it goes back
 * to the server.
 */

/**
 * Is `pgType` a PostgreSQL array? `udt_name` spells these `_text`; the live
 * row metadata spells them `TEXT[]`.
 */
export function isArrayType(pgType: string | undefined): boolean {
  if (!pgType) return false;
  return pgType.startsWith("_") || pgType.endsWith("[]");
}

/**
 * Render `items` in PostgreSQL's array-literal syntax, `{a,b,c}`. The result
 * still has to go through `quoteLiteral` to become a SQL literal.
 */
export function arrayLiteral(items: unknown[]): string {
  const parts = items.map((item) => {
    // Bare NULL is the null element; the quoted form is the string "NULL".
    if (item === null || item === undefined) return "NULL";
    if (Array.isArray(item)) return arrayLiteral(item);
    if (typeof item === "boolean") return item ? "true" : "false";
    if (typeof item === "number") return String(item);
    if (typeof item === "string") return arrayElement(item);
    try {
      return arrayElement(JSON.stringify(item));
    } catch {
      return "NULL";
    }
  });
  return `{${parts.join(",")}}`;
}

/**
 * One array element, quoted when the bare form would be misparsed. Inside
 * quotes `"` and `\` are backslash-escaped — the array-literal grammar,
 * separate from the single-quote doubling applied to the whole literal after.
 */
function arrayElement(s: string): string {
  const needsQuotes =
    s === "" || s.toLowerCase() === "null" || /[{},"\\\s]/.test(s);
  if (!needsQuotes) return s;
  return `"${s.replace(/([\\"])/g, "\\$1")}"`;
}
