import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { createServer } from "vite";
const server = await createServer({ server: { port: 0, strictPort: false, host: "127.0.0.1", hmr: false } });
await server.listen();
try {
  const b = await chromium.launch({
    channel: process.env.BROWSER_CHANNEL || "chrome",
    headless: true,
    args: ["--enable-unsafe-swiftshader"],
  });
  const errors = [];
  try {
    const p = await b.newPage({ viewport: { width: 860, height: 830 } });
    p.setDefaultTimeout(8000);
    p.on("pageerror", (e) => errors.push(e.message));
    await p.goto(server.resolvedUrls.local[0] + "scripts/games-fixture.html");
    const invite = p.locator("form button"),
      input = p.locator("input");
    await input.fill("ZS2TEST");
    const send = async (kind) => {
      await p.locator("form select").selectOption(kind);
      await invite.click();
      await p.waitForFunction((k) => window.rows.at(-1)?.body.endsWith(" 0 I" + k), kind);
      await p.evaluate(() => window.reply("A"));
      await p.getByText("2D", { exact: true }).waitFor();
    };
    for (const k of "TCBF") {
      await send(k);
      await p.waitForTimeout(250);
      assert.ok(await p.locator("canvas").isVisible());
      await p.setViewportSize({ width: 340, height: 740 });
      await p.waitForTimeout(120);
      assert.ok(
        await p.evaluate(() =>
          [...document.querySelectorAll(".games,article,.grid,.squares,.layout")].every(
            (x) => x.scrollWidth <= x.clientWidth + 1,
          ),
        ),
        k,
      );
      await p.setViewportSize({ width: 860, height: 830 });
    }
    // Island Survival and Frequency Wars are hidden for now: not offered, and an invitation to one is not listed.
    assert.deepEqual(await p.locator("form select option").evaluateAll((o) => o.map((x) => x.value)), ["T", "C", "B", "F"]);
    await p.evaluate(() => window.inbox("MCG1 00000000000000aa 0 IW"));
    await p.waitForTimeout(150);
    assert.equal(await p.locator("aside button").count(), 4);
    await p.evaluate(() => (window.snap.receiveOnly = true));
    assert.ok(await invite.isDisabled());
    await p.evaluate(() => {
      window.snap.receiveOnly = false;
      window.snap.receiveOnlyPending = true;
    });
    assert.ok(await invite.isDisabled());
    await p.evaluate(() => {
      window.snap.receiveOnlyPending = false;
      window.fail = true;
    });
    await invite.click();
    await p.locator("[role=alert]").waitFor();
    assert.equal(await p.locator("aside button").count(), 4);
    await p.evaluate(() => {
      window.fail = false;
    });
    await p.locator("aside button").last().click();
    await p.getByText("2D", { exact: true }).waitFor();
    await p.locator("canvas").evaluate((c) => c.getContext("webgl2").getExtension("WEBGL_lose_context").loseContext());
    await p.locator(".board.flat").waitFor();
    await p.locator(".squares button").first().click();
    await p.waitForFunction(() => window.rows.at(-1).body.endsWith(" 2 0"));
    await p.evaluate(() => {
      for (let i = 0; i < 115; i++) window.inbox("ordinary message");
    });
    await p.reload();
    await p.locator("article").waitFor();
    assert.equal(await p.locator("aside button").count(), 4);
    // Accept as the guest and keep the next shot locked until a delivery receipt.
    await p.evaluate(() => window.inbox("MCG1 0123456789abcdef 0 IB"));
    await p.locator("aside button").first().click();
    await p.getByText("Accept", { exact: true }).click();
    await p.evaluate(() => window.inbox("MCG1 0123456789abcdef 2 F00"));
    await p.getByRole("button", { name: /Send (hit|miss)/ }).click();
    const first = p.locator(".squares button").first();
    assert.ok(await first.isDisabled());
    await p.evaluate(() => window.eventState("uncertain"));
    await p.getByText("Retry", { exact: true }).click();
    assert.ok(await first.isEnabled());
    await first.click();
    await p.reload();
    await p.locator(".fleet").waitFor();
    assert.equal(await p.locator(".fleet .ship").count(), 17);
    assert.ok(await p.evaluate(() => window.rows.at(-1).body.endsWith(" 4 F00")));
    await p.evaluate(() => localStorage.removeItem(JSON.stringify(["MCG1", "1", "ZS2TEST", "0123456789abcdef"])));
    await p.reload();
    await p.getByText(/Local fleet missing/).waitFor();
    assert.equal(await p.locator(".squares").count(), 0);
    const chatPage = await b.newPage();
    chatPage.setDefaultTimeout(8000);
    chatPage.on("pageerror", (e) => errors.push(e.message));
    await chatPage.goto(server.resolvedUrls.local[0] + "scripts/games-fixture.html?chat");
    const start = chatPage.getByRole("button", { name: "Start game" });
    await start.click();
    const dialog = chatPage.getByRole("dialog");
    await dialog.getByText(/ZS2TEST/).waitFor();
    await dialog.locator("select").waitFor();
    assert.equal(await dialog.locator("option").count(), 4);
    await dialog.getByRole("button", { name: "Cancel" }).click();
    assert.equal(await chatPage.evaluate(() => window.rows.length), 0);
    await start.click();
    await chatPage.evaluate(() => (window.chat.open = "ZS4NEW"));
    await dialog.waitFor({ state: "hidden" });
    await chatPage.evaluate(() => (window.chat.open = "ZS2TEST"));
    await start.click();
    await dialog.locator("select").selectOption("B");
    await dialog.getByRole("button", { name: "Invite" }).click();
    await chatPage.locator("article").waitFor();
    assert.equal(await chatPage.locator("form input").inputValue(), "ZS2TEST");
    const sent = await chatPage.evaluate(() => window.rows);
    assert.equal(sent.length, 1);
    assert.equal(sent[0].peer, "ZS2TEST");
    assert.ok(sent[0].body.endsWith(" 0 IB"));
    assert.equal(await chatPage.evaluate(() => window.chat.draft), "Unsent message");
    await chatPage.evaluate(() => window.reply("A"));
    await chatPage.locator(".fleet").waitFor();
    assert.equal(await chatPage.locator(".fleet .ship").count(), 17);
    assert.deepEqual(errors, []);
    console.log("PASS receive-only, errors, graphics loss, 3 pages of mixed history");
  } finally {
    await b.close();
  }
} finally {
  await server.close();
}
