// Replies that arrive late or out of order, against the real window store
// (store-fixture.html holds every command until a scenario answers it).
// Carried over from fix/mercurychat-audit (65d2cdc), one scenario per race.
// Run: node scripts/store-races.test.mjs (from apps/desktop; needs Chrome).
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { createServer } from "vite";

const PEER = "ZS2TEST";

/** Each scenario runs in its own page: a fresh store. */
const scenarios = {
  // A message that arrives while the conversation's history is loading is not
  // wiped by the history reply; the reactions only history knows are kept.
  async live_message_survives_opening(peer) {
    const row = (seq, extra = {}) => ({ peer, seq, id: String(seq), direction: "out", body: "hi",
      state: "queued", reactions: { mine: null, theirs: null }, ...extra });
    const opening = store.openPeer(peer);
    store.mirror.hooks.message(row(2, { state: "delivered" }));
    store.mirror.hooks.message(row(3));
    reply("history", { messages: [row(1), row(2, { reactions: { mine: "+", theirs: null } })] });
    await opening;
    return store.chat.messages.map((m) => [m.seq, m.state, m.reactions.mine]);
  },

  // Scrolling up twice before the first page arrives does not show it twice.
  async older_page_once(peer) {
    const row = (seq) => ({ peer, seq, id: String(seq), direction: "in", body: "hi",
      state: "received", reactions: { mine: null, theirs: null } });
    const opening = store.openPeer(peer);
    reply("history", { messages: [row(5)] });
    await opening;
    const both = [store.loadOlder(), store.loadOlder()];
    reply("history", { messages: [row(4)] });
    reply("history", { messages: [row(4)] });
    await Promise.all(both);
    return store.chat.messages.map((m) => m.seq);
  },

  // Another station was selected: the last one's late replies (its history,
  // its conversation list with drafts, its send's error) do not show on it.
  async old_station_replies_ignored(peer) {
    const row = (seq) => ({ peer, seq, id: String(seq), direction: "in", body: "hi",
      state: "received", reactions: { mine: null, theirs: null } });
    const old = store.openPeer(peer);
    const list = store.loadConversations();
    const sending = store.send("from the old station");
    snap.activeProfileId = "2";
    store.forgetStation();
    const fresh = store.openPeer(peer);
    // The new station's history first, then the old one's, late.
    window.pending.reverse();
    reply("history", { messages: [row(9)] });
    reply("history", { messages: [row(8)] });
    reply("conversations", { conversations: [{ peer, draft: "private" }] });
    fail("sendChat", "Queue full");
    await Promise.all([old, fresh, list]);
    const sent = await sending;
    return { ids: store.chat.messages.map((m) => m.seq), conversations: store.chat.conversations,
      error: store.chat.error, sent };
  },

  // Live changes that overtake a reload are not put back to the database's
  // older copy: a log entry finalised, a file further along.
  async live_changes_survive_reload(peer) {
    const log = store.reloadLogbook();
    const files = store.reloadTransfers();
    store.mirror.hooks.qso({ id: "q1", state: "final" });
    store.mirror.hooks.transfer({ id: "t1", peer, state: "receiving", bytesDone: 90, size: 100 });
    reply("qsos", { qsos: [{ id: "q1", state: "draft" }] });
    reply("transfers", { transfers: [{ id: "t1", peer, state: "receiving", bytesDone: 20, size: 100 }] });
    await Promise.all([log, files]);
    return [store.logbook.qsos[0].state, store.files.t.byId.t1.bytesDone];
  },

  // A station change in the order the window makes it (the store's own
  // watcher reloads the logbook, then App forgets the last station): the new
  // station's log shows, and the last one's late reply does not.
  async station_change_shows_new_logbook() {
    const old = store.reloadLogbook();
    snap.activeProfileId = "2";
    await tick();
    store.forgetStation();
    window.pending.reverse();
    reply("qsos", { qsos: [{ id: "new", state: "final" }] });
    reply("qsos", { qsos: [{ id: "old", state: "final" }] });
    await old;
    await tick();
    return store.logbook.qsos.map((q) => q.id);
  },

  // A station change whose snapshot is newer than its event took the events
  // between with it: what lives outside the snapshot is reloaded.
  async newer_snapshot_reloads() {
    let syncs = 0;
    const mirror = new api.Mirror(() => {}, { resynced: () => syncs++ });
    const start = mirror.resync();
    reply("snapshot", { ...snap, seq: 1 });
    await start;
    const changed = mirror.receive({ seq: 2, generation: 1, event: { type: "profilesChanged" } });
    reply("snapshot", { ...snap, seq: 3 });
    await changed;
    return syncs;
  },

  // Another conversation opened while the picked station's history is still
  // loading (a slow remote link): the call goes to the station picked.
  async call_goes_to_the_station_picked(peer) {
    const menu = await import("/src/stationMenu.ts");
    const calling = menu.callStation(peer);
    const other = store.openPeer("ZS5OTHER");
    reply("history", { messages: [] });
    reply("history", { messages: [] });
    await Promise.all([other, tick()]);
    (await import("/src/callConfirmState.ts")).answerCall(true);
    await tick();
    reply("call", { type: "done" });
    await calling;
    return window.sent.filter((c) => c.type === "call").map((c) => c.peer);
  },

  // Text sent just before another conversation is opened is not shown again
  // as an unsent draft; text typed since then is kept.
  async sent_text_leaves_no_draft(peer) {
    snap.tune = { active: false, supported: true };
    const type = (text) => { store.chat.draft = text; store.saveDraft(text); };
    const go = async (typed) => {
      void store.openPeer(peer);
      type("73 and good luck");
      const sending = store.send("73 and good luck");
      if (typed) type(typed);
      void store.openPeer("ZS5OTHER");
      reply("sendChat", { type: "done" });
      await sending;
      void store.openPeer(peer);
      return store.chat.draft;
    };
    return [await go(""), await go("one more thing")];
  },

  // "Call failed" once closed stays closed at the next event, and goes by
  // itself when a new call goes out.
  async call_failed_notice_stays_closed() {
    let view;
    const mirror = new api.Mirror((v) => (view = v));
    const start = mirror.resync();
    reply("snapshot", { ...snap, seq: 1 });
    await start;
    let seq = 1;
    const event = (e) => mirror.receive({ seq: ++seq, generation: 1, event: e });
    const shown = [];
    await event({ type: "callFailed", peer: "ZS5OTHER", reason: "no answer" });
    shown.push(view.callFailed);
    mirror.dismissCallFailed();
    await event({ type: "fault", message: "x" });
    shown.push(view.callFailed);
    await event({ type: "callFailed", peer: "ZS5OTHER", reason: "no answer" });
    await event({ type: "modemState", state: { type: "calling" }, detail: null });
    shown.push(view.callFailed);
    return shown;
  },

  // The Map follows a change of station.
  async map_shows_the_new_stations_pins() {
    const { default: MapView } = await import("/src/views/Map.vue");
    mountDialog(MapView);
    await tick();
    snap.activeProfileId = "2";
    await tick();
    window.pending.reverse();
    const at = (callsign) => ({ callsign, grid: "KG33", source: "heard", lastUtc: "2027-01-01T00:00:00Z", count: 1 });
    reply("mapStations", { stations: [at("ZS9NEW")] });
    reply("mapStations", { stations: [at("ZS1OLD")] });
    await tick();
    await tick();
    const text = document.body.textContent;
    return [text.includes("ZS9NEW"), text.includes("ZS1OLD")];
  },

  // A record with unsaved edits goes with its station: the new station's
  // records open.
  async logbook_edits_do_not_hold_the_next_station() {
    const { default: Logbook } = await import("/src/views/Logbook.vue");
    const qso = (id, peer) => ({ id, peer, state: "draft", startUtc: "2027-01-01T00:00:00Z", endUtc: null, freq: null, logSent: [] });
    snap.logTargets = [];
    store.logbook.qsos = [qso("old", "ZS1OLD")];
    mountDialog(Logbook);
    await tick();
    const row = (peer) => [...document.querySelectorAll("tbody tr")].find((r) => r.textContent.includes(peer));
    const open = (peer) => (row(peer).querySelector("button") ?? row(peer)).click();
    open("ZS1OLD");
    await tick();
    document.querySelector(".qso-form").dispatchEvent(new Event("input", { bubbles: true }));
    await tick();
    store.logbook.qsos = [qso("new", "ZS9NEW")];
    await tick();
    await tick();
    open("ZS9NEW");
    await tick();
    return !!document.querySelector(".qso-form");
  },

  // Leaving the frequency field for another one leaves the focus there.
  async frequency_field_gives_the_focus_up() {
    const { default: FreqDigits } = await import("/src/components/FreqDigits.vue");
    const other = document.body.appendChild(document.createElement("input"));
    mountDialog(FreqDigits, { hz: 7105000, ageMs: 100, editable: true, refusal: "" });
    const press = (key) => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    const digit = () => document.querySelector('[data-place="3"]');
    const open = async () => {
      digit().focus();
      press("Enter");
      await tick();
    };
    await open();
    const opened = document.activeElement.className.includes("freq-input");
    other.focus();
    await tick();
    const left = document.activeElement === other;
    await open();
    press("Escape");
    await tick();
    return { opened, left, back: document.activeElement === digit() };
  },

  // The send dialog: a second file dropped on it stops Send until it is
  // ready, and a new link closes it, discarding what was prepared for the old.
  async modem_picker_preserves_chat_and_blocks_ptt(peer) {
    const Picker = (await import("/src/components/ModemPicker.vue")).default;
    const mercury = { kind: "existing", host: "127.0.0.1", controlPort: 8300, dataPort: 8301 };
    const data2g = { kind: "data2g", host: "127.0.0.1", controlPort: 8500 };
    snap.tune = { active: false, supported: true };
    snap.profiles[0].modem = mercury;
    snap.stationModems = [mercury, data2g];
    snap.modemCapabilities = { "1": { files: true, tune: true, broadcast: true } };
    store.chat.open = peer;
    store.chat.messages = [{ id: "preserved", body: "keep this" }];
    mountDialog(Picker);
    document.querySelector(".modem-picker").click();
    await tick();
    snap.rig.modemKeyed = true;
    await tick();
    const choice = document.querySelector(".modem-panel .choice");
    const busyDisabled = choice.disabled;
    choice.click();
    const callsWhileKeyed = window.sent.filter(c => c.type === "switchModem").length;
    snap.rig.modemKeyed = false;
    await tick();
    choice.click();
    await tick();
    reply("switchModem", { type: "done" });
    snap.profiles[0].modem = data2g;
    snap.stationModems = [data2g, mercury];
    snap.modemCapabilities["1"] = { files: false, tune: false, broadcast: false };
    await tick();
    document.querySelector(".modem-picker").click();
    await tick();
    return {
      busyDisabled, callsWhileKeyed,
      switch: window.sent.find(c => c.type === "switchModem"),
      visible: document.querySelector(".modem-picker").getAttribute("aria-label"),
      unavailable: document.querySelector(".modem-panel").textContent.includes("Unavailable"),
      peer: store.chat.open,
      history: store.chat.messages[0].id,
    };
  },
  // Settings → Audio with a modem that keeps its own sound: only the spectrum
  // is chosen, saving keeps the rest of the modem as it was, and nothing is
  // sent while the station is on the air.
  async spectrum_source_is_saved_with_the_modem() {
    const Audio = (await import("/src/components/AudioSettings.vue")).default;
    const xara = { kind: "xara", host: "127.0.0.1", controlPort: 8300, kissPort: 8100, spectrum: { from: "modem", port: 8080 } };
    window.shell = { sound_inputs: ["Line 1", "USB Codec"], modem_sound_input: "Line 1" };
    snap.tune = { active: false, supported: true };
    snap.profiles[0].modem = xara;
    snap.telemetry = { link: { type: "lost", sinceUtc: "", reason: "refused" } };
    mountDialog(Audio);
    await tick();
    await tick();
    const $ = (s) => document.querySelector(s);
    const before = { port: $(".spectrum-port").value, state: $(".spectrum-state").textContent, mercury: !!$(".audio-settings"), save: $(".spectrum-save").disabled };
    $(".from-auto").click();
    await tick();
    await tick();
    const found = $(".spectrum-found").textContent;
    $(".from-input").click();
    await tick();
    const unchosen = $(".spectrum-save").disabled;
    const list = [...$(".spectrum-input").options].map((o) => o.value);
    $(".spectrum-input").value = "USB Codec";
    $(".spectrum-input").dispatchEvent(new Event("change"));
    snap.rig.modemKeyed = true;
    await tick();
    const keyed = $(".spectrum-save").disabled;
    snap.rig.modemKeyed = false;
    await tick();
    $(".spectrum-save").click();
    await tick();
    const sent = window.sent.filter((c) => c.type === "switchModem");
    reply("switchModem", { type: "done" });
    // The input was unplugged later: it stays named, not silently replaced.
    window.shell.sound_inputs = ["Line 1"];
    snap.profiles[0].modem = { ...xara, spectrum: { from: "input", name: "USB Codec" } };
    await tick();
    $(".refresh-inputs").click();
    await tick();
    await tick();
    return { before, found, unchosen, list, keyed, sent, gone: $(".spectrum-input").selectedOptions[0].textContent };
  },

  async send_dialog_follows_file_and_link(peer) {
    const { default: Dialog } = await import("/src/components/SendFileDialog.vue");
    snap.modem = { type: "connected" };
    snap.session = { peer, sessionId: "a", files: true };
    mountDialog(Dialog);
    store.offerFile("one.txt");
    await tick();
    reply("fileSettings", {});
    await tick();
    reply("prepareFile", { type: "prepared", prepId: "one", name: "one.txt", size: 10, wireSize: 10, airtimeS: 1 });
    await tick();
    store.offerFile("two.txt");
    await tick();
    const sendOff = document.querySelector(".send-file .send")?.disabled;
    reply("fileSettings", {});
    await tick();
    snap.session = { peer, sessionId: "b", files: true };
    await tick();
    reply("prepareFile", { type: "prepared", prepId: "two", name: "two.txt", size: 10, wireSize: 10, airtimeS: 1 });
    await tick();
    await tick();
    const discarded = window.sent.filter((c) => c.type === "discardPrepared").map((c) => c.prepId);
    return { sendOff, discarded, open: store.files.sending };
  },
};

const expected = {
  live_message_survives_opening: [[1, "queued", null], [2, "delivered", "+"], [3, "queued", null]],
  older_page_once: [4, 5],
  old_station_replies_ignored: { ids: [9], conversations: [], error: "", sent: false },
  live_changes_survive_reload: ["final", 90],
  station_change_shows_new_logbook: ["new"],
  newer_snapshot_reloads: 2,
  modem_picker_preserves_chat_and_blocks_ptt: {
    busyDisabled: true, callsWhileKeyed: 0,
    switch: { type: "switchModem", profileId: "1", modem: { kind: "data2g", host: "127.0.0.1", controlPort: 8500 } },
    visible: "Switch modem · Data2G (beta)", unavailable: true, peer: PEER, history: "preserved",
  },
  spectrum_source_is_saved_with_the_modem: {
    before: { port: "8080", state: "No spectrum: refused", mercury: false, save: true },
    found: "XARA HF is using: Line 1", unchosen: true, list: ["", "Line 1", "USB Codec"], keyed: true,
    sent: [{ type: "switchModem", profileId: "1", modem: {
      kind: "xara", host: "127.0.0.1", controlPort: 8300, kissPort: 8100, spectrum: { from: "input", name: "USB Codec" } } }],
    gone: "USB Codec (not connected)",
  },
  call_goes_to_the_station_picked: [PEER],
  sent_text_leaves_no_draft: ["", "one more thing"],
  call_failed_notice_stays_closed: ["ZS5OTHER: no answer", null, null],
  map_shows_the_new_stations_pins: [true, false],
  logbook_edits_do_not_hold_the_next_station: true,
  frequency_field_gives_the_focus_up: { opened: true, left: true, back: true },
  send_dialog_follows_file_and_link: { sendOff: true, discarded: ["one", "two"], open: null },
};

const server = await createServer({ server: { port: 0, strictPort: false, host: "127.0.0.1", hmr: false } });
await server.listen();
let failed = 0;
try {
  const browser = await chromium.launch({ channel: process.env.BROWSER_CHANNEL || "chrome", headless: true });
  try {
    for (const [name, run] of Object.entries(scenarios)) {
      const page = await browser.newPage();
      const errors = [];
      page.on("pageerror", (e) => errors.push(e.message));
      try {
        await page.goto(server.resolvedUrls.local[0] + "scripts/store-fixture.html");
        await page.waitForFunction(() => window.ready);
        const body = `(${run.toString().replace(/^async \w+/, "async function")})(${JSON.stringify(PEER)})`;
        // A reply the scenario never gets would hang it: give up after 10 s.
        const actual = await Promise.race([
          page.evaluate(body),
          new Promise((_, no) => setTimeout(() => no(Error("timed out; still waiting: " + "see pending")), 10000)),
        ]).catch(async (e) => {
          const waiting = await page.evaluate(() => window.pending.map((p) => p.cmd.type)).catch(() => "?");
          throw Error(e.message.split("\n")[0] + " | commands unanswered: " + JSON.stringify(waiting));
        });
        assert.deepEqual(errors, []);
        assert.deepEqual(actual, expected[name]);
        console.log("PASS", name);
      } catch (e) {
        failed++;
        console.log("FAIL", name, "\n ", e.message.split("\n").slice(0, 12).join("\n  "));
      } finally {
        await page.close();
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
