import { describe, expect, it } from "vitest";
import { lineAt, parseLrc } from "./lrc";

describe("synced lyrics", () => {
  const lines = parseLrc("[ar:Someone]\n[00:10.00] One\n[00:30.5][00:20] Again\n[00:40]\nno time");

  it("reads times, repeats and skips everything else", () => {
    expect(lines).toEqual([
      { at: 10, text: "One" },
      { at: 20, text: "Again" },
      { at: 30.5, text: "Again" },
      { at: 40, text: "" },
    ]);
  });

  it("finds the line for a position", () => {
    expect(lineAt(lines, 5)).toBe("");
    expect(lineAt(lines, 9.8)).toBe("One");
    expect(lineAt(lines, 25)).toBe("Again");
    expect(lineAt(lines, 99)).toBe("♪");
    expect(lineAt([], 5)).toBe("");
  });
});
