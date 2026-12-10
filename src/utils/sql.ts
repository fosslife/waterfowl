import { arrayLiteral, isArrayType } from "./pgArray";

export function formatAsSqlLiteral(val: any): string {
  if (val === null || val === undefined) return "NULL";
  if (typeof val === "boolean") return val ? "TRUE" : "FALSE";
  if (typeof val === "number") return String(val);
  if (Array.isArray(val)) {
    return `ARRAY[${val.map((v) => formatAsSqlLiteral(v)).join(", ")}]`;
  }
  if (typeof val === "object") {
    return `'${JSON.stringify(val).replace(/'/g, "''")}'::jsonb`;
  }
  return `'${String(val).replace(/'/g, "''")}'`;
}

/**
 * A cell's value as editable text that PostgreSQL reads back as the same
 * value: an array column as an array literal (`{1,2}`), json as JSON, NULL
 * as empty. The editor starts from this, and an edit that still equals it
 * changed nothing.
 */
export function cellEditText(value: unknown, pgType?: string): string {
  if (value === null || value === undefined) return "";
  // A JS array is a PostgreSQL array only in an array column; in a json
  // column it's a JSON array.
  if (Array.isArray(value) && isArrayType(pgType)) return arrayLiteral(value);
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

export function inferType(data: Record<string, any>[], col: string): string {
  const sample = data.find(
    (row) => row[col] !== null && row[col] !== undefined,
  )?.[col];
  if (sample === undefined) return "unknown";
  if (typeof sample === "number")
    return Number.isInteger(sample) ? "int" : "float";
  if (typeof sample === "boolean") return "bool";
  if (typeof sample === "string") {
    if (/^\d{4}-\d{2}-\d{2}/.test(sample)) return "date";
    if (sample.length > 100) return "text";
    return "varchar";
  }
  if (typeof sample === "object") return "json";
  return "unknown";
}

/** Check if column type is numeric (for right-alignment) */
export function isNumericColumn(type: string | undefined): boolean {
  if (!type) return false;
  const numericTypes = [
    "int",
    "float",
    "int2",
    "int4",
    "int8",
    "smallint",
    "integer",
    "bigint",
    "serial",
    "smallserial",
    "bigserial",
    "float4",
    "float8",
    "real",
    "double precision",
    "numeric",
    "decimal",
    "money",
    "oid",
  ];
  return numericTypes.includes(type.toLowerCase());
}

export function formatValue(val: any): string {
  if (val === null || val === undefined) return "NULL";
  if (typeof val === "boolean") return val ? "TRUE" : "FALSE";
  if (Array.isArray(val)) {
    // Display arrays as comma-separated values
    return val.map(formatArrayElement).join(", ");
  }
  if (typeof val === "object") return JSON.stringify(val);
  return String(val);
}

/** An array element: a nested array (a multi-dimensional PostgreSQL array)
 *  keeps its brackets, and a json element shows as JSON. */
function formatArrayElement(v: unknown): string {
  if (v === null || v === undefined) return "NULL";
  if (Array.isArray(v)) return `[${v.map(formatArrayElement).join(", ")}]`;
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}
