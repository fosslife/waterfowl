import { describe, expect, it } from "vitest";
import { formatAsSqlLiteral, formatValue, inferType } from "./sql";

describe("formatValue", () => {
  it("shows scalars as they are", () => {
    expect(formatValue(null)).toBe("NULL");
    expect(formatValue(true)).toBe("TRUE");
    expect(formatValue(1.5)).toBe("1.5");
    expect(formatValue("$1,449.53")).toBe("$1,449.53");
    expect(formatValue({ a: 1 })).toBe('{"a":1}');
  });

  it("joins array elements, NULL included", () => {
    expect(formatValue([1, null, 3])).toBe("1, NULL, 3");
    expect(formatValue([])).toBe("");
  });

  it("keeps the shape of multi-dimensional arrays", () => {
    expect(
      formatValue([
        [1, 2],
        [3, null],
      ]),
    ).toBe("[1, 2], [3, NULL]");
  });

  it("shows json array elements as JSON", () => {
    expect(formatValue([{ a: 1 }, null])).toBe('{"a":1}, NULL');
  });
});

describe("formatAsSqlLiteral", () => {
  it("writes NULL, booleans and numbers bare", () => {
    expect(formatAsSqlLiteral(null)).toBe("NULL");
    expect(formatAsSqlLiteral(undefined)).toBe("NULL");
    expect(formatAsSqlLiteral(false)).toBe("FALSE");
    expect(formatAsSqlLiteral(-1.5)).toBe("-1.5");
  });

  it("quotes strings, doubling single quotes", () => {
    expect(formatAsSqlLiteral("it's")).toBe("'it''s'");
    // Decoded types the grid holds as strings stay strings: the server casts.
    expect(formatAsSqlLiteral("$1,449.53")).toBe("'$1,449.53'");
    expect(formatAsSqlLiteral("9007199254740993")).toBe("'9007199254740993'");
  });

  it("writes arrays as ARRAY[...] and objects as jsonb", () => {
    expect(formatAsSqlLiteral([1, null, "a"])).toBe("ARRAY[1, NULL, 'a']");
    expect(formatAsSqlLiteral({ k: "it's" })).toBe(`'{"k":"it''s"}'::jsonb`);
  });
});

describe("inferType", () => {
  it("reads the first non-null value", () => {
    const rows = [{ a: null }, { a: 3 }, { a: "x" }];
    expect(inferType(rows, "a")).toBe("int");
  });

  it("tells numbers, booleans, dates, text and json apart", () => {
    expect(inferType([{ a: 1.5 }], "a")).toBe("float");
    expect(inferType([{ a: true }], "a")).toBe("bool");
    expect(inferType([{ a: "2026-01-01 10:00:00" }], "a")).toBe("date");
    expect(inferType([{ a: "x".repeat(101) }], "a")).toBe("text");
    expect(inferType([{ a: "short" }], "a")).toBe("varchar");
    expect(inferType([{ a: { k: 1 } }], "a")).toBe("json");
  });

  it("is unknown for a column with no values", () => {
    expect(inferType([{ a: null }], "a")).toBe("unknown");
    expect(inferType([], "a")).toBe("unknown");
  });
});
