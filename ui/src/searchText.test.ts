import { describe, expect, it } from "vitest";
import { languageLowerCase, searchFold } from "./searchText";
import { paletteScore } from "./paletteItems";
import { filterLibraryEntries, type LibraryEntry } from "./library";

describe("searchFold", () => {
  it("folds the four Turkish I forms together without depending on the system locale", () => {
    expect(searchFold("İ")).toBe("i");
    expect(searchFold("I")).toBe("i");
    expect(searchFold("ı")).toBe("i");
    expect(searchFold("i")).toBe("i");
    expect(searchFold("GİRİŞ")).toBe(searchFold("giriş"));
    expect(searchFold("IŞIK")).toBe(searchFold("ışık"));
  });

  it("keeps other letters and accents lowercase", () => {
    expect(searchFold("Éditeur")).toBe("éditeur");
    expect(searchFold("Параметры")).toBe("параметры");
    expect(searchFold("Ayarlar")).toBe("ayarlar");
  });

  it("lowercases Turkish display labels with Turkish casing", () => {
    expect(languageLowerCase("İkincil metin", "tr")).toBe("ikincil metin");
    expect(languageLowerCase("Kırpılma", "tr")).toBe("kırpılma");
    expect(languageLowerCase("Secondary text", "en")).toBe("secondary text");
  });
});

describe("Turkish search matching", () => {
  it("finds palette items typed with Turkish dotted and dotless I", () => {
    const item = { title: "İşlemler", detail: "Aygıt erişimi", keywords: "privacy input" };
    expect(paletteScore(item, "işlem")).toBeGreaterThan(0);
    expect(paletteScore(item, "İŞLEM")).toBeGreaterThan(0);
    expect(paletteScore(item, "giris")).toBe(0);
    expect(paletteScore({ title: "Giriş aygıtı", detail: "", keywords: "input" }, "GİRİŞ")).toBeGreaterThan(0);
    expect(paletteScore({ title: "Kırpılma", detail: "", keywords: "clip" }, "KIRPILMA")).toBeGreaterThan(0);
  });

  it("filters the tool shelf with Turkish text in upper or lower case", () => {
    const entry: LibraryEntry = { id: "custom-turkish", label: "İşlemler", category: "Araç", flow: "tool" };
    expect(filterLibraryEntries([entry], "işlem")).toEqual([entry]);
    expect(filterLibraryEntries([entry], "İŞLEM")).toEqual([entry]);
    expect(filterLibraryEntries([entry], "ışlem")).toEqual([entry]);
  });
});
