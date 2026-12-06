import { test, expect } from "./browser-test";
import { demoSession } from "../src/fixtures";

// Two computers: audio arrives from another address than the one entered
// (for example the sending PC's second network adapter). The receive node
// names the real address and fixes the sender in one click.
const port = (name: string, direction: string) => ({ name, direction, channels: 2 });
const session = {
  ...demoSession,
  nodes: [
    {
      id: "net-receive",
      kind: "networkReceive",
      typeVersion: 1,
      name: "From gaming PC",
      enabled: true,
      bypass: false,
      parameters: { sender: "192.168.1.20", port: 47800, bufferMs: 40 },
      ports: [port("out", "output")],
    },
    {
      id: "speakers",
      kind: "physicalOutput",
      typeVersion: 1,
      name: "Speakers",
      enabled: true,
      bypass: false,
      parameters: {},
      ports: [port("in", "input")],
    },
  ],
  edges: [
    {
      id: "net-speakers",
      sourceNode: "net-receive",
      sourcePort: "out",
      destinationNode: "speakers",
      destinationPort: "in",
      matrix: [1, 0, 0, 1],
      enabled: true,
    },
  ],
};
const telemetry = [
  {
    nodeId: "net-receive",
    meter: null,
    network: {
      direction: "receive",
      receivedPackets: 0,
      rejectedDatagrams: 120,
      rejectedFrom: "192.168.1.51",
      bufferedMs: 0,
      thisAddress: "192.168.1.30",
    },
  },
];

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`packet and sender updates keep the network footer fixed in ${theme}`, async ({ page }) => {
    await page.addInitScript(
      ({ session, theme }) => {
        localStorage.setItem("audiorouter.ui.theme", theme);
        Object.assign(window, {
          __routeFixtureSession: session,
          __routeFixtureRunning: true,
          __routeFixtureTelemetry: [],
        });
      },
      { session, theme },
    );
    await page.goto("/route-harness.html");
    await page.getByTestId("rf__node-net-receive").locator(".flow-node-title").click();
    const editor = page.getByLabel("Network receive settings");
    await expect(editor.getByRole("status")).toContainText("Waiting for audio");
    const footerOffset = () =>
      editor.evaluate((root) => {
        const footer = root.querySelector(".network-node-footer")!;
        return footer.getBoundingClientRect().top - root.getBoundingClientRect().top;
      });
    const initial = await footerOffset();

    await page.evaluate((next) => {
      (window as unknown as { __routeFixtureTelemetry: unknown[] }).__routeFixtureTelemetry = next;
    }, telemetry);
    await expect(editor.getByRole("alert")).toContainText("arriving from 192.168.1.51");
    await expect
      .poll(async () => Math.abs((await footerOffset()) - initial), { intervals: [100] })
      .toBeLessThanOrEqual(1);

    await page.evaluate(
      (next) => {
        (window as unknown as { __routeFixtureTelemetry: unknown[] }).__routeFixtureTelemetry = next;
      },
      [
        {
          nodeId: "net-receive",
          meter: null,
          network: {
            direction: "receive",
            receivedPackets: 900,
            rejectedDatagrams: 0,
            rejectedFrom: null,
            bufferedMs: 38.6,
            thisAddress: "192.168.1.30",
          },
        },
      ],
    );
    await expect(editor.getByRole("status")).toContainText("Receiving");
    await expect
      .poll(async () => Math.abs((await footerOffset()) - initial), { intervals: [100] })
      .toBeLessThanOrEqual(1);

    await page.evaluate(() => {
      (window as unknown as { __routeFixtureTelemetry: unknown[] }).__routeFixtureTelemetry = [];
    });
    await expect(editor.getByRole("status")).toContainText("Waiting for audio");
    await expect
      .poll(async () => Math.abs((await footerOffset()) - initial), { intervals: [100] })
      .toBeLessThanOrEqual(1);
  });

  test(`network receive names the real sender and fixes it in one click in ${theme}`, async ({ page }, testInfo) => {
    await page.addInitScript(
      ({ session, telemetry, theme }) => {
        localStorage.setItem("audiorouter.ui.theme", theme);
        Object.assign(window, {
          __routeFixtureSession: session,
          __routeFixtureRunning: true,
          __routeFixtureTelemetry: telemetry,
        });
      },
      { session, telemetry, theme },
    );
    await page.goto("/route-harness.html");
    await page.getByTestId("rf__node-net-receive").locator(".flow-node-title").click();
    const editor = page.getByLabel("Network receive settings");
    await expect(editor.getByRole("status")).toContainText("audio from 192.168.1.51 was ignored");
    const fix = editor.getByRole("alert");
    await expect(fix).toContainText("arriving from 192.168.1.51");
    // This PC's real address, for the sending computer's Network Send.
    await expect(editor).toContainText("this computer's address 192.168.1.30 and port 47800");
    await expect(editor.locator("figcaption")).toContainText("Set Send's destination to 192.168.1.30.");
    await editor.screenshot({ path: testInfo.outputPath(`network-receive-hint-${theme}.png`) });
    await fix.getByRole("button", { name: "Use 192.168.1.51" }).click();
    await expect(editor.getByLabel("Sending computer's IP address")).toHaveValue("192.168.1.51");
  });
}
