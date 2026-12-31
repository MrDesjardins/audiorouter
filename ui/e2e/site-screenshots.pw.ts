import path from "node:path";
import { mkdirSync } from "node:fs";
import type { Page } from "./browser-test";
import { Builder } from "./shot-scenes";
import { test, expect } from "./real-backend";

// Renders the main-window screenshots shown on the website (site/assets/screens).
// Opt-in: set AUDIOROUTER_SITE_SHOTS=1 and run this file with Playwright, then
// convert the PNG files to WebP (see site/README.md). This env-gated generator
// is the one test allowed to write into the repository.
const out = path.resolve(process.env.AUDIOROUTER_SITE_SHOTS_DIR ?? "../site/assets/screens");

type Language = "en" | "fr" | "zh-Hans" | "pl" | "ru" | "tr";

// Node names are the user's own words, so each language names its own route.
const names: Record<Language, Record<string, string>> = {
  en: {
    session: "Streamer voice",
    mic: "Microphone",
    gate: "Noise gate",
    denoise: "Denoise",
    eq: "Voice EQ",
    comp: "Compressor",
    discord: "Discord",
    obs: "OBS",
    headphones: "Headphones",
  },
  fr: {
    session: "Voix de streamer",
    mic: "Microphone",
    gate: "Porte de bruit",
    denoise: "Réduction du bruit",
    eq: "Égaliseur voix",
    comp: "Compresseur",
    discord: "Discord",
    obs: "OBS",
    headphones: "Casque",
  },
  "zh-Hans": {
    session: "主播人声",
    mic: "麦克风",
    gate: "噪声门",
    denoise: "降噪",
    eq: "人声均衡器",
    comp: "压缩器",
    discord: "Discord",
    obs: "OBS",
    headphones: "耳机",
  },
  pl: {
    session: "Głos streamera",
    mic: "Mikrofon",
    gate: "Bramka szumów",
    denoise: "Redukcja szumu",
    eq: "Korektor głosu",
    comp: "Kompresor",
    discord: "Discord",
    obs: "OBS",
    headphones: "Słuchawki",
  },
  ru: {
    session: "Голос стримера",
    mic: "Микрофон",
    gate: "Шумовой гейт",
    denoise: "Шумоподавление",
    eq: "Эквалайзер голоса",
    comp: "Компрессор",
    discord: "Discord",
    obs: "OBS",
    headphones: "Наушники",
  },
  tr: {
    session: "Yayıncı sesi",
    mic: "Mikrofon",
    gate: "Gürültü kapısı",
    denoise: "Gürültü Azaltma",
    eq: "Ses EQ’su",
    comp: "Kompresör",
    discord: "Discord",
    obs: "OBS",
    headphones: "Kulaklık",
  },
};

function streamerScene(language: Language) {
  const n = names[language];
  const b = new Builder(`site-${language}`, n.session);
  const mic = b.add("physicalInput", n.mic, { endpointId: "site-microphone" });
  const gate = b.add("gate", n.gate);
  const denoise = b.add("denoise", n.denoise);
  const eq = b.add("parametricEq", n.eq, {
    band0Enabled: true,
    band0Type: "highPass",
    band0FrequencyHz: 90,
    band1Enabled: true,
    band1Type: "peaking",
    band1FrequencyHz: 250,
    band1GainDb: -3.5,
    band1Q: 1.2,
    band2Enabled: true,
    band2Type: "peaking",
    band2FrequencyHz: 3200,
    band2GainDb: 4,
    band2Q: 0.9,
  });
  const comp = b.add("compressor", n.comp);
  const discord = b.add("physicalOutput", n.discord, { endpointId: "site-discord" });
  const obs = b.add("physicalOutput", n.obs, { endpointId: "site-obs" });
  const headphones = b.add("physicalOutput", n.headphones, { endpointId: "site-headphones" });
  b.chain(mic, gate, denoise, eq, comp, discord);
  b.link(comp, obs);
  b.link(comp, headphones);
  return b.session;
}

const shots: { file: string; language: Language; theme: string }[] = [
  { file: "app-en-dark", language: "en", theme: "dark" },
  { file: "app-fr-dark", language: "fr", theme: "dark" },
  { file: "app-zh-hans-dark", language: "zh-Hans", theme: "dark" },
  { file: "app-pl-dark", language: "pl", theme: "dark" },
  { file: "app-ru-dark", language: "ru", theme: "dark" },
  { file: "app-tr-dark", language: "tr", theme: "dark" },
  { file: "app-en-light", language: "en", theme: "light" },
  { file: "app-en-high-contrast", language: "en", theme: "high-contrast" },
  { file: "app-en-neon-cyber-punk", language: "en", theme: "neon-cyber-punk" },
  { file: "app-en-hacker", language: "en", theme: "hacker" },
  { file: "app-en-golden-olive", language: "en", theme: "golden-olive" },
];

// Two rows keep the cards large enough to read: the chain runs left to right,
// drops from the EQ to the compressor and fans out to the three outputs.
function layoutFor(language: Language) {
  const session = streamerScene(language);
  const [mic, gate, denoise, eq, comp, discord, obs, headphones] = session.nodes.map((node) => node.id);
  const at = (x: number, y: number) => ({ x, y });
  const positions = {
    [mic]: at(0, 0),
    [gate]: at(290, 0),
    [denoise]: at(580, 0),
    [eq]: at(870, 0),
    [comp]: at(870, 250),
    [discord]: at(1250, 0),
    [obs]: at(1250, 250),
    [headphones]: at(1250, 500),
  };
  const sides: Record<string, { source: string; target: string }> = {};
  for (const edge of session.edges)
    sides[edge.id] =
      edge.sourceNode === eq && edge.destinationNode === comp
        ? { source: "bottom", target: "top" }
        : { source: "right", target: "left" };
  return { id: session.id, positions, sides };
}

// The Russian tab labels do not fit the default 400 px side panel (the Settings
// gear is cut off), so that shot uses a slightly wider panel.
const panelWidth: Partial<Record<Language, number>> = { ru: 430 };

async function setPreferences(page: Page, language: Language, theme: string) {
  const layout = layoutFor(language);
  await page.evaluate(
    ([lang, themeId, saved, width]) => {
      localStorage.setItem("audiorouter.ui.sidebar-width", String(width));
      localStorage.setItem("audiorouter.ui.language", lang);
      localStorage.setItem("audiorouter.ui.theme", themeId);
      const key = `audiorouter.ui.layout.${(saved as { id: string }).id}`;
      localStorage.setItem(key, JSON.stringify((saved as { positions: unknown }).positions));
      localStorage.setItem(`${key}.edges`, JSON.stringify((saved as { sides: unknown }).sides));
    },
    [language, theme, layout, panelWidth[language] ?? 400] as const,
  );
}

test.skip(!process.env.AUDIOROUTER_SITE_SHOTS, "Website screenshots are generated on request");
test.setTimeout(240_000);
test("website screenshots", async ({ page, backend }) => {
  mkdirSync(out, { recursive: true });
  for (const language of ["en", "fr", "zh-Hans", "pl", "ru", "tr"] as const)
    await backend.call("sessions.create", {
      session: streamerScene(language),
      idempotencyKey: `site-${language}`,
    });
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto("/backend-harness.html");
  await expect(page.getByRole("heading", { name: "Offline qualification", exact: true })).toBeVisible();
  // The English labels are only needed for this first selection.
  // The tab bar keeps its order in every language; only its labels change.
  const tabs = page
    .locator('[role="tablist"]')
    .filter({ has: page.locator('[role="tab"]:nth-child(5)') })
    .first()
    .getByRole("tab");
  const labels = await tabs.allInnerTexts();
  const propertiesIndex = labels.indexOf("Properties");
  const sessionIndex = labels.indexOf("Session");
  expect(propertiesIndex).toBeGreaterThanOrEqual(0);
  expect(sessionIndex).toBeGreaterThanOrEqual(0);

  for (const shot of shots) {
    const n = names[shot.language];
    await setPreferences(page, shot.language, shot.theme);
    await page.reload();
    await tabs.nth(sessionIndex).click();
    // Pick the language's own route by its id through the session chooser.
    const chooser = page.locator("select").filter({ has: page.locator(`option[value="site-${shot.language}"]`) });
    await chooser.first().selectOption(`site-${shot.language}`);
    await expect(page.getByRole("heading", { name: n.session, exact: true })).toBeVisible();
    await page
      .locator(".react-flow__node")
      .filter({ hasText: n.comp })
      .locator("h3, .node-title, strong")
      .first()
      .click({ position: { x: 20, y: 8 } })
      .catch(async () => {
        await page
          .locator(".react-flow__node")
          .filter({ hasText: n.comp })
          .first()
          .click({ position: { x: 60, y: 30 } });
      });
    await tabs.nth(propertiesIndex).click();
    await page.locator(".react-flow__controls-fitview").click();
    await page.waitForTimeout(700);
    await page.mouse.move(2, 2);
    // The app sets this at startup (main.tsx), which the harness does not run.
    // CSS upper-casing needs it: without it Turkish "i" loses its dot.
    await page.evaluate((lang) => (document.documentElement.lang = lang), shot.language);
    await page.screenshot({ path: path.join(out, `${shot.file}.png`) });
  }
});
