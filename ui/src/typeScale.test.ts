import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// R32-08: one type scale. Every text rule uses a shared token so the app does
// not drift into one-off sizes. The `.theme-preview*` miniatures are a scaled
// picture of the UI, so they are exempt by name.
describe("type scale", () => {
  it("uses the shared type tokens, not literal pixel font sizes", () => {
    const css = readFileSync(new URL("./styles.css", import.meta.url), "utf8");
    const offenders: string[] = [];
    let selector = "";
    css.split(/\r?\n/).forEach((line, index) => {
      const open = line.indexOf("{");
      if (open !== -1) selector = line.slice(0, open).trim();
      if (/^\.theme-preview/.test(selector)) return;
      if (/font-size:\s*[0-9.]+px/.test(line)) offenders.push(`${index + 1}: ${selector} ${line.trim()}`);
    });
    expect(offenders).toEqual([]);
  });
});
