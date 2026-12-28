import { test, expect, type Page } from "./browser-test";
import { backToRoute, openSettings } from "./workbench";
import { demoSession } from "../src/fixtures";
import type { CanvasGroup } from "../src/CanvasGroups";

const edges = [
  {
    id: "mic-voice",
    sourceNode: "mic",
    sourcePort: "out",
    destinationNode: "voice",
    destinationPort: "in",
    matrix: [1],
    enabled: true,
  },
  {
    id: "voice-out",
    sourceNode: "voice",
    sourcePort: "out",
    destinationNode: "headphones",
    destinationPort: "in",
    matrix: [1, 1],
    enabled: true,
  },
];
const routedSession = { ...demoSession, edges };

const position = (page: Page, id: string) =>
  page.getByTestId(`rf__node-${id}`).evaluate((element) => {
    const parts = (element as HTMLElement).style.transform.match(/translate\(([-\d.]+)px,\s*([-\d.]+)px\)/);
    if (!parts) throw Error(`missing position for ${id}`);
    return { x: Number(parts[1]), y: Number(parts[2]) };
  });

const edgePaths = (page: Page) =>
  page
    .locator(".react-flow__edges .flow-line .react-flow__edge-path")
    .evaluateAll((elements) => elements.map((element) => element.getAttribute("d") ?? ""));

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`Arrange keeps a group and its tools together, with undo and redo, in ${theme}`, async ({ page }, testInfo) => {
    const group: CanvasGroup = {
      id: "group-voice",
      name: "Voice chain",
      color: "#5599dd",
      opacity: 5,
      fontSize: 18,
      x: 180,
      y: 60,
      width: 650,
      height: 420,
      moveContents: true,
    };
    const beforePoints = {
      mic: { x: 220, y: 100 },
      voice: { x: 560, y: 220 },
      headphones: { x: 1200, y: 560 },
    };
    await page.addInitScript(
      ({ session, groups, positions, theme }) => {
        Object.assign(window, { __routeFixtureSession: session });
        localStorage.setItem("audiorouter.ui.theme", theme);
        localStorage.setItem(`audiorouter.ui.groups.${session.id}`, JSON.stringify(groups));
        localStorage.setItem(`audiorouter.ui.layout.${session.id}`, JSON.stringify(positions));
      },
      { session: routedSession, groups: [group], positions: beforePoints, theme },
    );
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("rf__node-mic")).toBeVisible();
    await expect(page.locator(".visual-group-node")).toHaveCount(1);
    const before = {
      ...beforePoints,
      "group-voice": { x: group.x, y: group.y },
    };
    expect(await position(page, "group-voice")).toEqual(before["group-voice"]);

    await page.getByRole("button", { name: "Arrange", exact: true }).click();
    await expect(page.getByRole("button", { name: "Undo arrange", exact: true })).toBeVisible();
    await expect.poll(async () => (await position(page, "group-voice")).x).not.toBe(before["group-voice"].x);
    const arranged = {
      mic: await position(page, "mic"),
      voice: await position(page, "voice"),
      headphones: await position(page, "headphones"),
      "group-voice": await position(page, "group-voice"),
    };
    const shifts = Object.fromEntries(
      Object.keys(before).map((id) => [
        id,
        {
          x: arranged[id as keyof typeof arranged].x - before[id as keyof typeof before].x,
          y: arranged[id as keyof typeof arranged].y - before[id as keyof typeof before].y,
        },
      ]),
    );
    expect(shifts.mic).toEqual(shifts.voice);
    expect(shifts.mic).toEqual(shifts["group-voice"]);
    expect(shifts.headphones.x).not.toBe(0);
    expect(arranged.voice.x - arranged.mic.x).toBe(before.voice.x - before.mic.x);
    expect(arranged.voice.y - arranged.mic.y).toBe(before.voice.y - before.mic.y);
    expect(arranged.mic.x - arranged["group-voice"].x).toBe(before.mic.x - before["group-voice"].x);
    expect(arranged.mic.y - arranged["group-voice"].y).toBe(before.mic.y - before["group-voice"].y);
    expect(arranged["group-voice"].x + group.width).toBeLessThan(arranged.headphones.x);
    await expect(page.locator(".topbar").getByRole("button", { name: "Save", exact: true })).toBeDisabled();
    const saved = await page.evaluate(
      (id) => ({
        groups: JSON.parse(localStorage.getItem(`audiorouter.ui.groups.${id}`)!),
        layout: JSON.parse(localStorage.getItem(`audiorouter.ui.layout.${id}`)!),
      }),
      routedSession.id,
    );
    expect(saved.layout.mic).toEqual(arranged.mic);
    expect(saved.layout.voice).toEqual(arranged.voice);
    expect(saved.groups.find((item: CanvasGroup) => item.id === group.id)).toMatchObject(arranged["group-voice"]);
    await page
      .locator(".session-flow-canvas")
      .screenshot({ path: testInfo.outputPath(`issue258-arrange-${theme}.png`) });

    await page.getByRole("button", { name: "Undo arrange", exact: true }).click();
    await expect.poll(() => position(page, "group-voice")).toEqual(before["group-voice"]);
    expect(await position(page, "mic")).toEqual(before.mic);
    expect(await position(page, "voice")).toEqual(before.voice);
    expect(await position(page, "headphones")).toEqual(before.headphones);
    await expect(page.getByRole("button", { name: "Undo arrange", exact: true })).toHaveCount(0);
    await expect(page.locator(".topbar").getByRole("button", { name: "Save", exact: true })).toBeDisabled();
    await page.getByRole("button", { name: "Redo layout", exact: true }).click();
    await expect.poll(() => position(page, "group-voice")).toEqual(arranged["group-voice"]);
    expect(await position(page, "voice")).toEqual(arranged.voice);
    await page.getByRole("button", { name: "Undo layout", exact: true }).click();
    await expect.poll(() => position(page, "group-voice")).toEqual(before["group-voice"]);
  });
}

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`Connection bend choice is remembered, distinct and aligned in ${theme}`, async ({ page }, testInfo) => {
    const positions = {
      mic: { x: 0, y: 0 },
      voice: { x: 380, y: 180 },
      headphones: { x: 760, y: 0 },
    };
    await page.addInitScript(
      ({ session, positions, theme }) => {
        Object.assign(window, { __routeFixtureSession: session });
        localStorage.setItem("audiorouter.ui.theme", theme);
        localStorage.setItem(`audiorouter.ui.layout.${session.id}`, JSON.stringify(positions));
      },
      { session: routedSession, positions, theme },
    );
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("rf__node-mic")).toBeVisible();
    const classic = await edgePaths(page);
    expect(classic).toHaveLength(2);
    await page.mouse.move(5, 5);
    await page.locator(".session-flow-canvas").screenshot({
      path: testInfo.outputPath(`issue258-bend-${theme}-classic.png`),
    });
    const seen = new Map<string, string[]>();
    seen.set("classic", classic);
    let previous = classic;
    for (const option of ["arc", "elbow", "straight"]) {
      await openSettings(page, "Appearance");
      const panel = page.locator(".connection-bend-panel");
      const select = panel.getByLabel("How connections bend");
      if (option === "arc") await expect(select).toHaveValue("classic");
      await select.selectOption(option);
      if (option === "arc") {
        await panel.scrollIntoViewIfNeeded();
        await panel.screenshot({ path: testInfo.outputPath(`issue258-bend-setting-${theme}.png`) });
      }
      await backToRoute(page);
      await expect.poll(() => edgePaths(page)).not.toEqual(previous);
      previous = await edgePaths(page);
      seen.set(option, previous);
      expect(previous.every((path) => path.length > 0)).toBe(true);
      await page.mouse.move(5, 5);
      await page.locator(".session-flow-canvas").screenshot({
        path: testInfo.outputPath(`issue258-bend-${theme}-${option}.png`),
      });
    }
    expect(new Set([...seen.values()].map((paths) => paths.join("\n"))).size).toBe(4);

    // The screen-reader label (same anchor as the action bar) sits on the drawn line,
    // and the hit area follows the curved line so hovering it shows that edge's bar.
    await openSettings(page, "Appearance");
    const select = page.locator(".connection-bend-panel").getByLabel("How connections bend");
    await select.selectOption("arc");
    await backToRoute(page);
    await expect.poll(() => edgePaths(page)).toEqual(seen.get("arc")!);
    const alignment = await page.evaluate(() => {
      const path = document.querySelector<SVGPathElement>(
        '.react-flow__edges .react-flow__edge[data-id="mic-voice"] .react-flow__edge-path',
      );
      if (!path) throw new Error("missing path");
      const point = path.getPointAtLength(path.getTotalLength() / 2);
      const matrix = path.getScreenCTM();
      if (!matrix) throw new Error("missing screen matrix");
      const screen = point.matrixTransform(matrix);
      const label = [
        ...document.querySelectorAll<HTMLElement>('.react-flow__edgelabel-renderer span.sr-only[role="img"]'),
      ].find((element) => element.getAttribute("aria-label")?.startsWith("Connection mic-voice:"));
      if (!label) throw new Error("missing edge label");
      const rect = label.getBoundingClientRect();
      return {
        pathX: screen.x,
        pathY: screen.y,
        labelX: rect.left + rect.width / 2,
        labelY: rect.top + rect.height / 2,
      };
    });
    expect(Math.abs(alignment.pathX - alignment.labelX)).toBeLessThan(4);
    expect(Math.abs(alignment.pathY - alignment.labelY)).toBeLessThan(4);
    await page.mouse.move(alignment.pathX, alignment.pathY);
    const bar = page.locator('.edge-action-bar:has(button[aria-label="Remove connection mic-voice"])');
    await expect(bar).toHaveClass(/is-emphasized/);
    await page.mouse.move(5, 5);
    await expect(bar).not.toHaveClass(/is-emphasized/);

    // The non-default choice survives a reload.
    await page.reload();
    await expect(page.getByTestId("rf__node-mic")).toBeVisible();
    await openSettings(page, "Appearance");
    await expect(page.locator(".connection-bend-panel").getByLabel("How connections bend")).toHaveValue("arc");
    expect(await page.evaluate(() => localStorage.getItem("audiorouter.ui.flow-bend"))).toBe("arc");
    await backToRoute(page);
    await expect.poll(() => edgePaths(page)).toEqual(seen.get("arc")!);
  });
}

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`Insert menu near the canvas bottom is not clipped, and wheel and keyboard reach its items in ${theme}`, async ({
    page,
  }, testInfo) => {
    const session = {
      ...routedSession,
      nodes: [
        ...routedSession.nodes,
        {
          id: "spare",
          kind: "gain" as const,
          typeVersion: 1 as const,
          name: "Spare gain",
          enabled: true,
          bypass: false,
          parameters: { gainDb: 0 },
          ports: [
            { name: "in", direction: "input" as const, channels: 1 as const },
            { name: "out", direction: "output" as const, channels: 1 as const },
          ],
        },
      ],
    };
    const positions = {
      mic: { x: 100, y: 560 },
      voice: { x: 480, y: 560 },
      headphones: { x: 900, y: 560 },
      spare: { x: 100, y: 0 },
    };
    await page.addInitScript(
      ({ session, positions, theme }) => {
        Object.assign(window, { __routeFixtureSession: session });
        localStorage.setItem("audiorouter.ui.theme", theme);
        localStorage.setItem(`audiorouter.ui.layout.${session.id}`, JSON.stringify(positions));
      },
      { session, positions, theme },
    );
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("rf__node-mic")).toBeVisible();
    const trigger = page.getByRole("button", { name: "Add processor to connection mic-voice", exact: true });
    await trigger.focus();
    await page.keyboard.press("Enter");
    const menu = page.getByRole("menu", { name: "Configure connection mic-voice", exact: true });
    await expect(menu).toBeVisible();
    await expect.poll(async () => (await menu.boundingBox())?.height ?? 0).toBeGreaterThan(120);
    const canvasBox = (await page.locator(".session-flow-canvas").boundingBox())!;
    const menuBox = (await menu.boundingBox())!;
    expect(menuBox.y).toBeGreaterThanOrEqual(canvasBox.y - 1);
    expect(menuBox.y + menuBox.height).toBeLessThanOrEqual(canvasBox.y + canvasBox.height + 1);
    expect(menuBox.x).toBeGreaterThanOrEqual(canvasBox.x - 1);
    expect(menuBox.x + menuBox.width).toBeLessThanOrEqual(canvasBox.x + canvasBox.width + 1);
    expect(await menu.evaluate((element) => element.scrollHeight > element.clientHeight)).toBe(true);

    const viewportTransform = () =>
      page.locator(".react-flow__viewport").evaluate((element) => element.getAttribute("style"));
    const beforeTransform = await viewportTransform();
    await page.mouse.move(menuBox.x + menuBox.width / 2, menuBox.y + menuBox.height / 2);
    await page.mouse.wheel(0, 260);
    await expect.poll(() => menu.evaluate((element) => element.scrollTop)).toBeGreaterThan(0);
    expect(await viewportTransform()).toBe(beforeTransform);
    // Simulate the trigger moving outside the visible canvas during a pan.
    for (const dy of [-1500, 1500, 0]) {
      await trigger.evaluate((element, offset) => {
        element.style.translate = `0 ${offset}px`;
      }, dy);
      await page.evaluate(
        () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))),
      );
      const moved = (await menu.boundingBox())!;
      expect(moved.y).toBeGreaterThanOrEqual(canvasBox.y - 1);
      expect(moved.y + moved.height).toBeLessThanOrEqual(canvasBox.y + canvasBox.height + 1);
    }
    await page.screenshot({ path: testInfo.outputPath(`issue258-insert-menu-${theme}.png`) });

    await page.keyboard.press("End");
    const focused = await page.evaluate(() => ({
      role: document.activeElement?.getAttribute("role"),
      inside: !!document.activeElement?.closest(".edge-insert-menu"),
    }));
    expect(focused).toEqual({ role: "menuitem", inside: true });
    await expect
      .poll(async () => {
        const active = await page.evaluateHandle(() => document.activeElement);
        const itemBox = await active.evaluate((element) => {
          const target = element as HTMLElement;
          const box = target.getBoundingClientRect();
          const hit = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2);
          return {
            top: box.top,
            bottom: box.bottom,
            visible: hit === target || (hit !== null && target.contains(hit)),
          };
        });
        const box = (await menu.boundingBox())!;
        return {
          inView: itemBox.top >= box.y - 1 && itemBox.bottom <= box.y + box.height + 1,
          visible: itemBox.visible,
        };
      })
      .toEqual({ inView: true, visible: true });
    await page.keyboard.press("Home");
    expect(
      await page.evaluate(
        () =>
          document.activeElement?.getAttribute("role") === "menuitem" &&
          !!document.activeElement?.closest(".edge-insert-menu"),
      ),
    ).toBe(true);
    await page.keyboard.press("Escape");
    await expect(menu).toHaveCount(0);
    await expect(trigger).toBeFocused();

    // A scrolled-to processor item replaces the connection with two in the draft.
    await page.setViewportSize({ width: 760, height: 360 });
    await trigger.focus();
    await page.keyboard.press("Enter");
    await expect(menu).toBeVisible();
    const reopenedBox = (await menu.boundingBox())!;
    await expect
      .poll(async () => {
        const box = (await menu.boundingBox())!;
        return box.y + box.height;
      })
      .toBeLessThanOrEqual(360);
    const pageY = await page.evaluate(() => window.scrollY);
    await page.keyboard.press("End");
    await expect(menu.getByRole("menuitem").last()).toBeInViewport();
    expect(await page.evaluate(() => window.scrollY)).toBe(pageY);
    await page.keyboard.press("Home");
    await page.mouse.move(reopenedBox.x + reopenedBox.width / 2, reopenedBox.y + reopenedBox.height / 2);
    await page.mouse.wheel(0, 2000);
    await expect.poll(() => menu.evaluate((element) => element.scrollTop)).toBeGreaterThan(0);
    const pitch = menu.locator(".edge-processor-picker").getByRole("menuitem", { name: "Pitch", exact: true });
    await pitch.click();
    await expect(menu).toHaveCount(0);
    await expect(page.getByTestId("rf__node-pitch-1")).toBeVisible();
    const edgeIds = await page
      .locator(".react-flow__edges .react-flow__edge")
      .evaluateAll((elements) => elements.map((element) => element.getAttribute("data-id")));
    expect(edgeIds).toHaveLength(3);
    expect(edgeIds).not.toContain("mic-voice");
    expect(edgeIds).toEqual(expect.arrayContaining(["voice-out", "edge-1", "edge-2"]));
    await expect(page.locator(".topbar").getByRole("button", { name: "Save", exact: true })).toBeEnabled();
  });
}
