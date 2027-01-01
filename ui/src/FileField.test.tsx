/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, expect, it, vi } from "vitest";
import { FileField } from "./FileField";
import { applyLanguage } from "./i18n";

afterEach(async () => {
  cleanup();
  await applyLanguage("en");
});

it("says choose and no file in the app language, not the browser's", async () => {
  await applyLanguage("tr");
  render(<FileField aria-label="Tema dosyası" />);
  expect(screen.getByText("Dosya seç")).toBeTruthy();
  expect(screen.getByText("Dosya seçilmedi")).toBeTruthy();
  expect(screen.getByLabelText<HTMLInputElement>("Tema dosyası").type).toBe("file");
});

it("shows the chosen file name and passes the change on", () => {
  const onChange = vi.fn();
  render(<FileField aria-label="Theme" onChange={onChange} />);
  const input = screen.getByLabelText("Theme");
  fireEvent.change(input, { target: { files: [new File(["{}"], "night.json")] } });
  expect(onChange).toHaveBeenCalledTimes(1);
  expect(screen.getByText("night.json")).toBeTruthy();
});

it("is the only file input in the app, so none shows untranslated browser text", () => {
  const offenders = readdirSync(__dirname)
    .filter((name) => name.endsWith(".tsx") && !name.endsWith(".test.tsx") && name !== "FileField.tsx")
    .filter((name) => /type=["']file["']/.test(readFileSync(`${__dirname}/${name}`, "utf8")));
  expect(offenders).toEqual([]);
});
