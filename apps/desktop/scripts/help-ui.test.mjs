// The question mark and the manual in the real window (help-fixture.html replaces the core): a
// click while asking presses, switches and sends nothing, wherever it lands.
// Run: node scripts/help-ui.test.mjs ["part of a scenario's name"] (from apps/desktop; needs Chrome).
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { createServer } from "vite";

const card = (p) => p.locator(".help-card");
/** Everything a click could have changed: the page, switches and fields, open boxes and what was sent. */
const state = (p) => p.evaluate(() => ({
  sent: window.sent.join(),
  page: window.store.app.page,
  chat: window.store.chat.open,
  fields: [...document.querySelectorAll("#app input, #app select, #app textarea")].map((e) => `${e.checked ?? ""}${e.value}`).join("|"),
  open: document.querySelectorAll(".modal, .station-menu, .broadcast-menu, [aria-expanded=true]").length,
}));
const ask = async (p, x, y) => {
  await p.mouse.click(x, y);
  await card(p).waitFor();
  return card(p).getAttribute("data-topic");
};
/** The middle of an element, if the pointer can reach it there. */
const middle = (p, selector) => p.locator(selector).first().evaluate((e) => {
  e.scrollIntoView({ block: "nearest" });
  const r = e.getBoundingClientRect();
  return [r.x + r.width / 2, r.y + r.height / 2];
});

const scenarios = {
  async "asking about everything on each page changes nothing"(p) {
    for (const rail of ["operate", "chats", "files", "broadcasts", "logbook", "games", "map", "band", "propagation", "settings"]) {
      await p.click(`.rail [data-rail=${rail}]`);
      // This page's code is loaded when it is first opened.
      if (rail === "games") await p.locator("section.games").waitFor();
      await p.waitForTimeout(250);
      const before = await state(p);
      await p.click(".help-toggle");
      const spots = await p.evaluate(() => [...document.querySelectorAll("#app [data-help]")].flatMap((e) => {
        const r = e.getBoundingClientRect();
        const [x, y] = [r.x + r.width / 2, r.y + Math.min(r.height / 2, 40)];
        return r.width && r.height && x > 0 && y > 0 && x < innerWidth && y < innerHeight ? [[x, y]] : [];
      }));
      assert.ok(spots.length > 15, `${rail}: ${spots.length} spots`);
      for (const [x, y] of spots) {
        // The explanation may lie over the next spot: start afresh, as an operator would.
        await p.keyboard.press("Escape");
        await p.keyboard.press("F1");
        const own = await p.evaluate(([a, b]) => !!document.elementFromPoint(a, b)?.closest(".help-bar button"), [x, y]);
        if (!own) assert.ok(await ask(p, x, y), `${rail}: no help at ${x}, ${y}`);
      }
      await p.keyboard.press("Escape");
      assert.deepEqual(await state(p), before, rail);
    }
  },

  async "every settings page explains itself, and its switches stay as they are"(p) {
    await p.click(".rail [data-rail=settings]");
    const tabs = await p.locator("[role=tab]").evaluateAll((all) => all.map((t) => t.id));
    assert.ok(tabs.length > 10);
    for (const id of tabs) {
      await p.click(`#${id}`);
      await p.waitForTimeout(120);
      const before = await state(p);
      await p.keyboard.press("F1");
      const spots = await p.evaluate(() => [...document.querySelectorAll("[role=tabpanel] :is(button, input, select, .switch)")].map((e) => e.getBoundingClientRect())
        .filter((r) => r.width && r.y > 60 && r.y + r.height < innerHeight - 90).slice(0, 6).map((r) => [r.x + r.width / 2, r.y + r.height / 2]));
      for (const [x, y] of spots) {
        await p.keyboard.press("Escape");
        await p.keyboard.press("F1");
        assert.ok(await ask(p, x, y), `${id} at ${x}, ${y}`);
      }
      await p.keyboard.press("Escape");
      assert.deepEqual(await state(p), before, id);
    }
  },

  async "a button that is off can be asked about, and says why it is off"(p) {
    await p.evaluate(() => { const b = document.querySelector(".station-home .open-beacons"); b.disabled = true; b.title = "Not now"; });
    const at = await middle(p, ".station-home .open-beacons");
    await p.click(".help-toggle");
    assert.equal(await ask(p, ...at), "beacons");
    assert.equal(await p.locator(".help-tip").textContent(), "Not now");
  },

  async "an open menu stays open while it is asked about; a box has its own question mark"(p) {
    await p.click(".broadcast-toggle");
    const at = await middle(p, ".broadcast-toggle ~ * button, .broadcast-menu button");
    await p.keyboard.press("F1");
    const before = await state(p);
    assert.equal(await ask(p, ...at), "broadcast-menu");
    await p.keyboard.press("Escape");
    assert.deepEqual(await state(p), before);
    await p.keyboard.press("Escape");
    await p.click(".station-home .open-beacons");
    await p.click(".modal .modal-help");
    assert.equal(await ask(p, ...(await middle(p, ".modal .switch, .modal input"))), "beacons");
    await p.click(".help-more");
    await p.locator(".manual-text #beacons").waitFor();
    await p.keyboard.press("Escape");
    await p.locator(".manual-panel").waitFor({ state: "detached" });
    assert.equal(await p.locator(".modal").count(), 1, "Escape closes the manual first");
    assert.equal(await p.evaluate(() => window.sent.join()), "");
  },

  async "what lies under the bar at the bottom can be asked about"(p) {
    await p.evaluate(() => { window.store.chat.open = "N1TEST"; });
    await p.setViewportSize({ width: 680, height: 700 });
    await p.waitForTimeout(300);
    await p.click(".help-toggle");
    const bar = await p.locator(".help-bar").boundingBox();
    assert.equal(await ask(p, bar.x + 200, bar.y + bar.height / 2), "composer");
    assert.equal(await p.locator(".help-bar").count(), 0);
    const [box, more] = await Promise.all([card(p).boundingBox(), p.locator(".help-more").boundingBox()]);
    assert.ok(box.y >= 0 && more.y + more.height <= 700);
  },

  async "with the keyboard alone"(p) {
    await p.focus(".station-home .open-cq, .station-home button");
    const before = await state(p);
    await p.keyboard.press("F1");
    await p.keyboard.press("Enter");
    assert.equal(await card(p).getAttribute("data-topic"), "cq");
    assert.ok(await p.evaluate(() => document.activeElement.closest(".help-card")));
    await p.keyboard.press("Escape");
    assert.equal(await p.locator(".help-pointer").count(), 0);
    assert.ok(await p.evaluate(() => document.activeElement.closest(".station-home")), "the focus is back");
    await p.keyboard.press("F1");
    await p.keyboard.press("Tab");
    await p.keyboard.press(" ");
    await card(p).waitFor();
    // Letters are not typed into anything either.
    await p.keyboard.press("F1");
    assert.equal(await p.locator(".help-pointer").count(), 0);
    assert.deepEqual(await state(p), before);
  },

  async "the wheel scrolls a list and turns no digit"(p) {
    await p.click(".station-pill");
    await p.waitForTimeout(300);
    const digit = await middle(p, ".strip-host .freq-digits, .strip-host");
    const list = await middle(p, ".heard .row");
    const top = () => p.evaluate(() => { let e = document.querySelector(".heard .row"); while (e && e.scrollHeight <= e.clientHeight + 1) e = e.parentElement; return e.scrollTop; });
    const before = await state(p);
    await p.keyboard.press("F1");
    await p.mouse.move(...digit);
    await p.mouse.wheel(0, 100);
    await p.mouse.move(...list);
    await p.mouse.wheel(0, 200);
    await p.waitForTimeout(150);
    assert.ok((await top()) > 0);
    await p.keyboard.press("Escape");
    assert.deepEqual(await state(p), before);
  },

  async "after Done the app works again, and a link that starts ends the help"(p) {
    await p.click(".help-toggle");
    await ask(p, ...(await middle(p, ".rail [data-rail=files]")));
    await p.click(".help-done");
    await p.click(".rail [data-rail=files]");
    assert.equal((await state(p)).page, "files");
    await p.click(".help-toggle");
    await p.evaluate(() => { window.store.app.view.snapshot.modem = { type: "negotiating" }; });
    await p.locator(".help-pointer").waitFor({ state: "detached" });
  },

  async "the manual: contents, search, links, and the page beside it"(p) {
    await p.click(".rail [data-rail=manual]");
    await p.locator(".manual-list .chapter").first().waitFor();
    await p.keyboard.type("dummy load");
    assert.ok((await p.locator(".manual-hits button").count()) > 1);
    await p.locator(".manual-hits button").first().click();
    await p.locator(".manual-text h1").waitFor();
    const y = await p.locator(".manual-pages").evaluate((e) => e.scrollTop);
    assert.ok(y >= 0);
    // Back to what was found, and with an empty box to the contents.
    await p.click(".manual-contents");
    assert.ok((await p.locator(".manual-hits button").count()) > 1);
    await p.fill(".manual-search", "");
    await p.locator(".manual-list button", { hasText: "Radio control and PTT" }).click();
    const [heading, panel] = await Promise.all([p.locator("#radio").boundingBox(), p.locator(".manual-pages").boundingBox()]);
    assert.ok(heading.y >= panel.y && heading.y < panel.y + 40, `it goes to the section: heading at ${heading.y}, the page starts at ${panel.y}`);
    await p.waitForFunction(() => [...document.querySelectorAll(".manual-text img")].every((i) => i.complete && i.naturalWidth > 0));
    // A link outside goes through the shell, by name; the window itself stays.
    await p.evaluate(() => { const a = document.createElement("a"); a.href = "https://github.com/armysarge/ionhamchat/issues"; a.textContent = "x"; a.id = "out"; document.querySelector(".manual-text").prepend(a); });
    await p.locator("#out").click();
    assert.equal(await p.evaluate(() => window.sent.join()), "open_link issues");
    // The page beside it still works, and the manual stays.
    await p.click(".rail [data-rail=files]");
    assert.equal((await state(p)).page, "files");
    assert.equal(await p.locator(".manual-panel").count(), 1);
    await p.click(".manual-close");
    await p.locator(".manual-panel").waitFor({ state: "detached" });
  },

  async "during a link the chat's own buttons stay in reach"(p) {
    await p.evaluate(() => { window.store.chat.open = "N1TEST"; });
    await p.click(".rail [data-rail=manual]");
    await p.locator(".manual-list").waitFor();
    await p.waitForTimeout(400);
    const [head, panel] = await Promise.all([p.locator(".peer-header").boundingBox(), p.locator(".manual-panel").boundingBox()]);
    assert.ok(panel.y >= head.y + head.height - 1, `the panel starts at ${panel.y}, the header ends at ${head.y + head.height}`);
  },
  async "during the setup guide"(p) {
    const at = await middle(p, "main button");
    await p.click(".help-toggle");
    assert.ok(await ask(p, ...at));
    await p.click(".help-more");
    await p.locator(".manual-text").waitFor();
    assert.equal(await p.evaluate(() => window.sent.join()), "");
  },

  async "remote access shows its devices, and removing one is asked first"(p) {
    await p.click(".remote-badge");
    const row = p.locator("[data-device='Garden laptop']");
    await row.locator(".remove").click();
    assert.equal(await p.evaluate(() => window.sent.length), 0, "removed without asking");
    await row.locator(".remove-yes").click();
    await p.locator("[data-device='Kitchen tablet'] select").selectOption("operate");
    await p.fill(".remote-port", "80");
    await p.locator(".remote-port").blur();
    await p.locator(".remote-access .err").waitFor();
    await p.click(".stop-pairing");
    assert.deepEqual(await p.evaluate(() => window.sent), [
      'remote_remove {"id":"a1"}', 'remote_role {"id":"b2","role":"operate"}', "remote_pair_stop {}",
    ]);
    assert.ok(await p.locator(".qr path").getAttribute("d"));
  },

  async "another station is on the screen, and what this device may not do is off"(p) {
    assert.match(await p.locator("header .controlling").innerText(), /ZS6ABC/);
    assert.ok(await p.locator(".send-cq").isDisabled());
    assert.match(await p.locator(".send-cq").getAttribute("title"), /level of this device/);
    // A command that is tried all the same goes nowhere, and says why.
    const refused = await p.evaluate(async () => {
      const { call, describeError } = await import("/src/api.ts");
      return call({ type: "sendCq" }).then(() => "sent", describeError);
    });
    assert.match(refused, /level of this device/);
    await p.click(".rail [data-rail=settings]");
    await p.click("#tab-station");
    await p.locator(".whose").waitFor();
    assert.ok(await p.locator("form.station-info").evaluate((e) => e.inert));
    await p.click("#tab-appearance");
    assert.equal(await p.locator(".whose").count(), 0, "this computer's own page");
    assert.equal(await p.evaluate(() => window.sent.join()), "");
  },

  async "a lost station says so, and the way back is one press"(p) {
    await p.evaluate(() => window.shell("viewer-status", { ...window.viewerNow, link: { state: "down", why: "lost", again: true } }));
    await p.locator(".station-link.banner").waitFor();
    assert.equal(await p.locator("header .state").count(), 0, "the modem's state is not known now");
    await p.click(".station-link .try-again");
    assert.deepEqual(await p.evaluate(() => window.sent), ['viewer_show {"id":"d4"}']);
    // Connected again: the station's state is read anew.
    await p.evaluate(() => window.shell("viewer-status", { ...window.viewerNow, link: { ...window.viewerNow.link, serial: 2 } }));
    await p.locator(".station-link").waitFor({ state: "detached" });
  },

  async "a station that has not answered yet holds the page, not the window"(p) {
    assert.match(await p.locator(".station-link.card").innerText(), /ZS6ABC/);
    await p.evaluate(() => window.shell("viewer-status", { ...window.viewerNow, link: { state: "up", role: "operate", app: "1", startedUtc: "2026-01-01T00:00:00Z", serial: 1, commands: ["snapshot", "getWizard", "sendCq", "heard", "activity", "heardBroadcasts"] } }));
    await p.locator(".station-home").waitFor();
    // Heard since the station's app started, not since this window opened.
    assert.ok((await p.locator(".heard").innerText()).includes("N5OLD"));
  },

  async "a station is paired with by its code"(p) {
    await p.click(".rail [data-rail=settings]");
    await p.click("#tab-remote");
    await p.fill(".station-code", "IONHAM1BAC2");
    await p.click(".pair-station");
    await p.locator(".pair-form .waiting").waitFor();
    await p.evaluate(() => window.answerPairing("viewer.trouble.badCode"));
    assert.match(await p.locator(".connect-station .err").innerText(), /used or out of date/);
    await p.locator("[data-station=ZS6ABC] .change-address").click();
    await p.fill(".station-address", "10.0.0.5");
    await p.click(".address-save");
    await p.locator("[data-station=ZS6ABC] .forget").click();
    assert.deepEqual(await p.evaluate(() => window.sent), [
      'viewer_pair {"code":"IONHAM1BAC2","name":"Garden laptop"}', 'viewer_address {"id":"d4","address":"10.0.0.5"}',
    ]);
  },

  async "waves run in the header while the radio is keyed, and only then"(p) {
    const wave = p.locator("header .tx-wave");
    /** How much of the picture is painted. */
    const lit = () => wave.evaluate((c) => c.getContext("2d").getImageData(0, 0, c.width, c.height).data.filter((v, i) => i % 4 === 3 && v > 0).length);
    const ptt = (on) => p.evaluate((o) => window.coreSays({ type: "activity", entry: { kind: "ptt", text: o ? "PTT on" : "PTT off", atUtc: new Date().toISOString() } }), on);
    const header = () => p.locator("header").evaluate((e) => [e.offsetHeight, e.dataset.fit, ...[...e.children].map((c) => c.getBoundingClientRect().x)].join());
    const before = await header();
    assert.equal(await lit(), 0);
    // A send the modem has only taken is not on the air yet.
    await p.evaluate(() => { window.store.discovery.onAir = "cq"; });
    await p.waitForTimeout(300);
    assert.equal(await lit(), 0);
    await ptt(true);
    await p.waitForTimeout(400);
    assert.ok((await lit()) > 1000);
    assert.equal(await header(), before, "nothing in the header moved");
    assert.equal(await p.locator(".tx-ring").count(), 1);
    // Every control is still the one a click lands on: the header's, and the menu that opens from it.
    for (const s of [".station-pill", ".broadcast-toggle", ".help-toggle", ".station-mode .switch"]) {
      const at = await middle(p, s);
      assert.ok(await p.evaluate(([x, y, q]) => !!document.elementFromPoint(x, y)?.closest(q), [...at, s]), s);
    }
    await p.click(".broadcast-toggle");
    const menu = await middle(p, ".broadcast-menu button:not(.broadcast-toggle)");
    assert.ok(await p.evaluate(([x, y]) => !!document.elementFromPoint(x, y)?.closest(".broadcast-menu"), menu));
    await p.keyboard.press("Escape");
    await ptt(false);
    await p.waitForTimeout(500);
    assert.equal(await lit(), 0);
    // The same over goes on: no second wide ring.
    await p.waitForTimeout(800);
    await ptt(true);
    await p.waitForTimeout(200);
    assert.ok((await lit()) > 1000);
    assert.equal(await p.locator(".tx-ring").count(), 0);
    // The modem is lost while keyed: no PTT off comes, and the core takes its PTT back.
    await p.evaluate(() => window.coreSays({ type: "rig", rig: { ...window.store.snapshot.value.rig, modemKeyed: false } }));
    await p.waitForTimeout(500);
    assert.equal(await lit(), 0);
    assert.equal(await p.evaluate(() => window.store.onAirLog.pttSince), null);
  },

  async "the band page: a click tunes, the picture stands still on the air, and a gap in it is explained"(p) {
    const sent = () => p.evaluate(() => window.sent.join());
    const show = (picture) => p.evaluate((q) => window.shell("mc://band", q ?? window.bandPicture(14_105_000)), picture);
    await p.click(".rail [data-rail=band]");
    await p.locator(".band-page .none").waitFor();
    assert.equal(await sent(), "band true");
    for (const [state, button] of [["tooSlow", ".open-rig"], ["refused", ".again"], ["noData", ".again"], ["stopped", ".again"]]) {
      await show({ state, lowHz: 0, highHz: 0, centred: false, points: "" });
      await p.locator(`.none[data-why=${state}] ${button}`).waitFor();
    }
    await p.click(".again");
    await p.waitForFunction(() => window.sent.length === 3);
    assert.equal(await sent(), "band true,band false,band true");
    await show();
    const fall = p.locator(".fall canvas");
    await fall.waitFor();
    await p.waitForTimeout(100);
    const picture = () => p.locator(".spectrum canvas").evaluate((c) => c.toDataURL());
    assert.ok(await fall.evaluate((c) => c.width > 600 && c.getContext("2d").getImageData(5, 1, 1, 1).data[3] > 0), "the first picture is drawn");
    assert.equal(await p.locator(".width[aria-pressed=true]").innerText(), "±25");
    const box = await p.locator(".picture").boundingBox();
    const at = (hz) => box.x + ((hz - 14_080_000) / 50_000) * box.width;
    await p.evaluate(() => { window.asked = []; const f = window.__TAURI_INTERNALS__.invoke; window.__TAURI_INTERNALS__.invoke = (n, a) => (n === "app_call" && window.asked.push(a.cmd), f(n, a)); });
    await p.mouse.click(at(14_119_000), box.y + 60);
    const asked = (type) => p.evaluate((q) => window.asked.filter((c) => c.type === q), type);
    const [tuned] = await asked("rigSet");
    assert.equal(tuned.change.type, "frequency");
    assert.ok(Math.abs(tuned.change.hz - 14_117_500) <= 100, String(tuned.change.hz));
    await p.locator(".width").nth(4).click();
    assert.deepEqual(await asked("setBandSpan"), [{ type: "setBandSpan", hz: 50_000 }]);
    // On the air: nothing new is drawn, and a click tunes nothing.
    await p.evaluate(() => window.coreSays({ type: "rig", rig: { ...window.store.snapshot.value.rig, modemKeyed: true } }));
    const before = await picture();
    await show();
    await p.waitForTimeout(100);
    assert.ok((await picture()) === before, "it moved while transmitting");
    await p.mouse.click(at(14_093_200), box.y + 60);
    assert.equal((await asked("rigSet")).length, 1);
    await p.locator(".band-page .err").waitFor();
    assert.match(await p.locator(".hint").innerText(), /transmitting/);
    await p.evaluate(() => window.coreSays({ type: "rig", rig: { ...window.store.snapshot.value.rig, modemKeyed: false } }));
    await show();
    await p.waitForTimeout(100);
    assert.ok((await picture()) !== before, "it goes on afterwards");
    await p.click(".rail [data-rail=map]");
    await p.waitForFunction(() => window.sent.at(-1) === "band false");
  },

  async "the band page marks clear spots, and a click in one keeps the signal inside"(p) {
    await p.click(".rail [data-rail=band]");
    await p.evaluate(() => window.shell("mc://band", window.bandPicture(14_105_000)));
    assert.equal(await p.locator(".spot").count(), 0, "marked before anything was heard");
    await p.evaluate(() => window.bandFor(14_105_000));
    await p.locator(".spot").first().waitFor();
    assert.ok((await p.locator(".spot").count()) >= 3);
    // Nothing lies under a signal, the strongest one here.
    const box = await p.locator(".picture").boundingBox();
    const hzOf = (x) => 14_080_000 + ((x - box.x) / box.width) * 50_000;
    const spots = (await p.locator(".spot").evaluateAll((all) => all.map((e) => { const r = e.getBoundingClientRect(); return [r.left, r.right]; }))).map((r) => r.map(hzOf));
    assert.ok(spots.every(([low, high]) => high < 14_118_000 || low > 14_120_000), JSON.stringify(spots));
    await p.evaluate(() => { window.asked = []; const f = window.__TAURI_INTERNALS__.invoke; window.__TAURI_INTERNALS__.invoke = (n, a) => (n === "app_call" && window.asked.push(a.cmd), f(n, a)); });
    await p.mouse.click(box.x + ((spots[0][0] + 100 - 14_080_000) / 50_000) * box.width, box.y + 60);
    const dial = await p.evaluate(() => window.asked.find((c) => c.type === "rigSet").change.hz);
    assert.ok(Math.abs(dial + 1500 - 1150 - spots[0][0]) <= 200, `${dial} for ${spots[0]}`);
    await p.locator(".mark-clear").uncheck();
    assert.equal(await p.locator(".spot").count(), 0);
  },

  async "the band page is offered only for a radio that supports it"(p) {
    const rig = (more) => p.evaluate((m) => window.coreSays({ type: "rig", rig: { ...window.store.snapshot.value.rig, ...m } }), more);
    const band = p.locator(".rail [data-rail=band]");
    assert.deepEqual((await p.locator(".rail [data-rail]").evaluateAll((all) => all.map((e) => e.dataset.rail))).slice(0, 3), ["operate", "band", "chats"]);
    await band.click();
    await rig({ bandScope: false });
    await p.locator(".station-home").waitFor();
    assert.equal(await band.count(), 0);
    await rig({ bandScope: true });
    await band.waitFor();
  },

  async "with reduced motion the header lights up and stands still"(p) {
    const picture = () => p.locator("header .tx-wave").evaluate((c) => c.toDataURL());
    await p.emulateMedia({ reducedMotion: "reduce" });
    const key = (on) => p.evaluate((o) => window.coreSays({ type: "activity", entry: { kind: "ptt", text: o ? "PTT on" : "PTT off", atUtc: new Date().toISOString() } }), on);
    await key(true);
    await p.waitForTimeout(200);
    const lit = await picture();
    const painted = () => p.locator("header .tx-wave").evaluate((c) => c.getContext("2d").getImageData(0, 0, c.width, c.height).data.some((v) => v > 0));
    assert.ok(await painted());
    await p.waitForTimeout(300);
    assert.ok((await picture()) === lit, "it moves");
    assert.equal(await p.locator(".tx-ring").count(), 0);
    await key(false);
    await p.waitForTimeout(100);
    assert.ok(!(await painted()));
  },

  async "finished contacts say what became of them, and only what can go is sent"(p) {
    await p.click(".rail [data-rail=logbook]");
    assert.deepEqual(await p.locator("tbody td.sent").allTextContents(), ["Sent", "Failed", "No band", "Not sent"]);
    await p.click(".send-unsent");
    await p.locator("tbody tr").nth(2).click();
    assert.ok(await p.locator(".send-again").isDisabled(), "a contact with no band has nothing to send");
    assert.ok(await p.locator("input[name=rstSent]").isDisabled(), "a finished record stays as it is");
    assert.ok(await p.locator(".qso-save").isDisabled());
    await p.locator(".qso-form input:enabled").fill("14.110");
    await p.click(".qso-save");
    await p.click(".rail [data-rail=settings]");
    await p.click("#tab-logging");
    await p.locator(".test-place").first().click();
    assert.deepEqual(await p.evaluate(() => window.sent), ["sendQsos", "updateQso", "testLogTarget"]);
  },

  async "the GPS shows where the station is, and what is wrong with it"(p) {
    await p.click(".rail [data-rail=settings]");
    assert.match(await p.locator(".gps-in-use").innerText(), /KG44cg/, "the typed locator is not in use");
    await p.click("#tab-gps");
    assert.equal(await p.locator(".gps-place").innerText(), "25.74790° S, 28.22930° E");
    const tell = (change) => p.evaluate((c) => window.coreSays({ type: "gps", gps: { ...window.store.snapshot.value.gps, ...c } }), change);
    await tell({ state: "problem", problem: "lost" });
    await p.waitForFunction(() => document.querySelector(".gps-state.err")?.textContent.includes("gone"));
    assert.match(await p.locator(".gps-locator").innerText(), /KG44cg/, "the last one stays");
    await p.selectOption(".gps-kind", "network");
    await p.fill(".gps-host", "192.168.1.30");
    await p.click(".gps-save");
    await p.uncheck(".gps-on", { force: true }).catch(() => {}); // it follows the core, which says nothing here
    assert.deepEqual(await p.evaluate(() => window.sent), ["setGps", "setGpsOn"]);
  },

  async "the first page offers a station somewhere else"(p) {
    await p.click(".open-connect");
    assert.equal(await p.locator(".device-name").inputValue(), "Garden laptop");
  },

  async "the simple layout has the parts for a contact, and one press brings back the rest"(p) {
    const rail = () => p.locator(".rail [data-rail]").evaluateAll((all) => all.map((e) => e.dataset.rail));
    const simple = ["operate", "chats", "logbook", "map", "settings", "full", "manual"];
    assert.deepEqual(await rail(), simple);
    for (const gone of [".broadcast-menu", ".modem-picker", ".encryption-switch", ".open-broadcast", ".open-beacons", ".station-state", ".on-air .filters", ".on-air .ignore-busy"]) assert.equal(await p.locator(gone).count(), 0, gone);
    for (const there of [".send-cq", ".station-mode input", "header .state", ".on-air .now", ".on-air .channel", ".first-steps"]) assert.equal(await p.locator(there).count(), 1, there);
    await p.evaluate(() => { window.store.chat.open = "N1TEST"; });
    await p.locator(".composer-box").waitFor();
    assert.equal(await p.locator(".via-relay-btn").count(), 0);
    assert.ok(await p.locator(".peer-header .primary").isVisible());
    // Settings: fewer pages, and one that something else led to is there while it is open.
    await p.click(".rail [data-rail=settings]");
    const tabs = () => p.locator(".settings [role=tab]").evaluateAll((all) => all.map((e) => e.id.slice(4)));
    assert.equal((await tabs()).length, 10);
    await p.evaluate(async () => { (await import("/src/builtin.ts")).settingsTabRequest.value = "encryption"; });
    await p.locator("#tab-encryption[aria-selected=true]").waitFor();
    await p.click("#tab-appearance");
    assert.ok(!(await tabs()).includes("encryption"));
    // And back: kept, and nothing was sent.
    await p.click(".rail [data-rail=full]");
    assert.ok((await rail()).length > 9 && !(await rail()).includes("full"));
    assert.equal((await tabs()).length, 18);
    assert.equal(await p.evaluate(() => localStorage.getItem("mc.layout")), "full");
    await p.check(".layout-picker input[value=simple]");
    assert.deepEqual(await rail(), simple);
    assert.equal(await p.evaluate(() => window.sent.join()), "");
  },

  async "what the simple layout leaves out is there while it is on or waits for an answer"(p) {
    // ?full: beacons and encryption are in use; ?plans: two proposals wait for an answer.
    assert.equal(await p.locator(".open-beacons").count(), 1, "beacons are on: the way to stop them");
    assert.equal(await p.locator(".beacon-in").count(), 1);
    await p.evaluate(() => { window.store.app.view.snapshot.ignoreBusyUntilUtc = new Date(Date.now() + 3_600_000).toISOString(); });
    await p.locator(".on-air .stop-ignoring").waitFor();
    await p.locator("#rail-planned-new").waitFor();
    await p.click(".rail [data-rail=planned]");
    await p.evaluate(() => { window.store.app.view.snapshot.encryption.on = true; });
    await p.locator(".encryption-switch").waitFor();
    await p.evaluate(() => { window.store.app.view.snapshot.encryption.on = false; window.store.app.view.snapshot.beacon.active = false; });
    await p.locator(".encryption-switch").waitFor({ state: "detached" });
    await p.click(".rail [data-rail=operate]");
    await p.locator(".send-cq").waitFor();
    assert.equal(await p.locator(".open-beacons").count(), 0);
  },

  async "the tour in the simple layout points only at what is there"(p) {
    await p.evaluate(async () => (await import("/src/tourState.ts")).startTour());
    const total = Number(/(\d+)\D*$/.exec(await p.locator(".tour-card").innerText().then((s) => s.split("\n").find((l) => /of/.test(l))))[1]);
    for (let i = 1; i < total; i++) {
      await p.locator("#tour-body").waitFor({ state: "visible" });
      await p.waitForTimeout(950);
      if (i > 1) assert.ok((await p.locator(".tour-spot").boundingBox())?.width > 12, `step ${i}: ${await p.locator(".tour-card").innerText()}`);
      await p.keyboard.press("ArrowRight");
    }
  },

  async "a device that asks to connect is let in only by Allow"(p) {
    assert.ok(await p.locator(".ask-no").evaluate((e) => e === document.activeElement), "Don't allow has the focus");
    await p.keyboard.press("Escape");
    await p.check("input[name=remote-level][value=view]");
    await p.click(".ask-yes");
    assert.deepEqual(await p.evaluate(() => window.sent), ['remote_answer {"id":"c3","role":null}', 'remote_answer {"id":"c3","role":"view"}']);
  },
};
const OPTIONS = { "the simple layout has the parts for a contact, and one press brings back the rest": "?layout=simple", "what the simple layout leaves out is there while it is on or waits for an answer": "?layout=simple&plans&full",
  "the tour in the simple layout points only at what is there": "?layout=simple", "the band page marks clear spots, and a click in one keeps the signal inside": "?band", "the band page: a click tunes, the picture stands still on the air, and a gap in it is explained": "?band", "the band page is offered only for a radio that supports it": "?band",
  "asking about everything on each page changes nothing": "?band",
   "during a link the chat's own buttons stay in reach": "?linked", "during the setup guide": "?new",
  "remote access shows its devices, and removing one is asked first": "?remote=code", "a device that asks to connect is let in only by Allow": "?remote=ask",
  "another station is on the screen, and what this device may not do is off": "?viewer=view", "a lost station says so, and the way back is one press": "?viewer=operate",
  "a station that has not answered yet holds the page, not the window": "?viewer=first", "a station is paired with by its code": "?viewer=known",
  "the first page offers a station somewhere else": "?new", "finished contacts say what became of them, and only what can go is sent": "?contacts",
  "the GPS shows where the station is, and what is wrong with it": "?gps" };

const server = await createServer({ server: { port: 0, strictPort: false, host: "127.0.0.1", hmr: false } });
await server.listen();
let failed = 0;
try {
  const path = process.env.BROWSER_PATH;
  const browser = await chromium.launch({ ...(path ? { executablePath: path } : { channel: process.env.BROWSER_CHANNEL || "chrome" }), headless: true });
  try {
    const run = async (name, query, size, body) => {
      if (process.argv[2] && !name.includes(process.argv[2])) return;
      const p = await browser.newPage({ viewport: size });
      p.setDefaultTimeout(5000);
      const errors = [];
      p.on("pageerror", (e) => errors.push(e.message));
      p.on("console", (m) => m.text().includes("Runtime directive") && errors.push(m.text()));
      try {
        await p.goto(`${server.resolvedUrls.local[0]}scripts/help-fixture.html${query}`);
        await p.waitForFunction(() => window.ready && document.querySelector(".help-toggle"), null, { timeout: 30_000 });
        await p.waitForTimeout(400);
        await body(p);
        assert.deepEqual(errors, []);
        console.log("PASS", name);
      } catch (e) {
        failed++;
        console.log("FAIL", name, "\n ", e.message.split("\n").slice(0, 20).join("\n  "));
      } finally {
        await p.close();
      }
    };
    for (const [name, body] of Object.entries(scenarios)) await run(name, OPTIONS[name] ?? "", { width: 1280, height: 800 }, body);
    // The button and the window's own buttons fit in every language, also zoomed to 200 %.
    // With everything on, too (?full), as lab/windows/header-check.mjs measures in the real app.
    for (const lang of ["en", "es", "fr", "pt-BR"]) {
      for (const [width, what] of [680, 768, 911, 1180].flatMap((w) => ["linked&viewer=operate", "full", "full&remote", "full&viewer=operate"].map((q) => [w, q]))) {
        await run(`the header fits: ${lang}, ${width} px, ${what}`, `?${what}&lang=${lang}`, { width, height: 700 }, async (p) => {
          const right = await p.evaluate(() => Math.max(...[...document.querySelectorAll("header :is(.help-toggle, .winctl, .winctl button)")].map((e) => e.getBoundingClientRect().right)));
          assert.ok(right <= width, `the last button ends at ${right}`);
        });
      }
    }
  } finally {
    await browser.close();
  }
} finally {
  await server.close();
}
if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
