import { describe, expect, it } from "vitest";
import type { RecordingRow } from "../../types";
import { fileReady, settledRow } from "./settling";

function row(id: number, file_pending: boolean | undefined): RecordingRow {
  return { id, file_pending } as RecordingRow;
}

describe("fileReady", () => {
  it("is false only while a step is owed", () => {
    expect(fileReady(row(1, true))).toBe(false);
    expect(fileReady(row(1, false))).toBe(true);
  });

  it("takes a row without the field as final", () => {
    expect(fileReady(row(1, undefined))).toBe(true);
  });
});

describe("settledRow", () => {
  it("returns the library's row once it is final", () => {
    const fresh = row(1, false);
    expect(settledRow(row(1, true), [row(2, true), fresh])).toBe(fresh);
  });

  it("waits while the library still says it is owed", () => {
    expect(settledRow(row(1, true), [row(1, true)])).toBeNull();
  });

  it("waits when the row has left the library", () => {
    expect(settledRow(row(1, true), [row(2, false)])).toBeNull();
    expect(settledRow(row(1, true), [])).toBeNull();
  });

  it("never reloads a recording that was already final", () => {
    expect(settledRow(row(1, false), [row(1, false)])).toBeNull();
    expect(settledRow(row(1, false), [row(1, true)])).toBeNull();
  });
});
