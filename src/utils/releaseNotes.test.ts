import { describe, expect, it } from "vitest";
import { parseReleaseNotes } from "./releaseNotes";

describe("unbind parseReleaseNotes", () => {
  it("parses What's Changed bullets and drops Downloads table", () => {
    const raw = [
      "### What's Changed",
      "",
      "#### Fixes",
      "- **uninstaller**: prevent Job Object wait hangs (`d546cfb`)",
      "",
      "### Downloads",
      "| Platform | Package | SHA-256 |",
      "| --- | --- | --- |",
      "| macOS | `unbind.dmg` | `deadbeef` |",
    ].join("\n");

    const parsed = parseReleaseNotes(raw);
    expect(parsed.blocks).toHaveLength(2);
    expect(parsed.blocks[0]).toEqual({ kind: "heading", text: "Fixes" });
    expect(parsed.blocks[1].kind).toBe("list");
  });

  it("returns empty blocks when legacy notes only contain Downloads", () => {
    const raw = "### Downloads\n| Platform | Package |\n| --- | --- |\n| Windows | `unbind.exe` |";
    expect(parseReleaseNotes(raw).blocks).toEqual([]);
  });
});
