import { describe, it, expect } from "vitest";
import { exportCsvBlob, DEFAULT_CSV_OPTIONS, type CsvOptions } from "./csv";
import type { ExportColumn } from "./types";

/**
 * These expectations are copied verbatim from the Rust exporter's tests in
 * `src-tauri/src/exporters/csv.rs`. The in-memory (current page / selection)
 * path runs this file and the streamed path runs the Rust one, so the two
 * must produce identical bytes for the same rows.
 */

const col = (name: string): ExportColumn => ({ name });

function exportText(
  rows: Record<string, unknown>[],
  columns: ExportColumn[],
  opts: Partial<CsvOptions> = {},
): Promise<string> {
  return exportCsvBlob(rows, columns, {
    ...DEFAULT_CSV_OPTIONS,
    ...opts,
  }).text();
}

describe("exportCsvBlob", () => {
  it("writes a header and a row", async () => {
    expect(
      await exportText([{ a: "hello", b: 42 }], [col("a"), col("b")]),
    ).toBe("a,b\r\nhello,42\r\n");
  });

  it("quotes a field containing the delimiter", async () => {
    expect(await exportText([{ a: "x,y" }], [col("a")])).toBe('a\r\n"x,y"\r\n');
  });

  it("doubles embedded quotes", async () => {
    expect(await exportText([{ a: 'she said "hi"' }], [col("a")])).toBe(
      'a\r\n"she said ""hi"""\r\n',
    );
  });

  it("quotes a field containing a newline", async () => {
    expect(await exportText([{ a: "line1\nline2" }], [col("a")])).toBe(
      'a\r\n"line1\nline2"\r\n',
    );
  });

  it("writes null as empty by default", async () => {
    expect(await exportText([{ a: null, b: "x" }], [col("a"), col("b")])).toBe(
      "a,b\r\n,x\r\n",
    );
  });

  it("uses a custom null string", async () => {
    expect(
      await exportText([{ a: null }], [col("a")], { null_string: "NULL" }),
    ).toBe("a\r\nNULL\r\n");
  });

  it("can leave out the header", async () => {
    expect(
      await exportText([{ a: "x" }], [col("a")], { include_header: false }),
    ).toBe("x\r\n");
  });

  it("quotes for the chosen delimiter only", async () => {
    expect(
      await exportText([{ a: "x,y", b: "z" }], [col("a"), col("b")], {
        delimiter: "|",
      }),
    ).toBe("a|b\r\nx,y|z\r\n");
  });

  it("leaves booleans and numbers unquoted", async () => {
    expect(
      await exportText(
        [{ a: true, b: 2.75, c: -7 }],
        [col("a"), col("b"), col("c")],
      ),
    ).toBe("a,b,c\r\ntrue,2.75,-7\r\n");
  });

  it("writes nested values as JSON", async () => {
    expect(await exportText([{ a: { k: 1 } }], [col("a")])).toBe(
      'a\r\n"{""k"":1}"\r\n',
    );
  });

  it("quotes a column name containing the delimiter", async () => {
    expect(await exportText([{ "first,last": "v" }], [col("first,last")])).toBe(
      '"first,last"\r\nv\r\n',
    );
  });
});
