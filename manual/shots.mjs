// The user manual's pictures, taken by scripts/manual.mjs. Three runs of the app, side by
// side, each on its own DevTools port and data folder. The first two use the simulator
// (scripts/screenshots.mjs explains the fields); the third walks the setup guide with a
// stand-in modem and rigctld (scripts/manual-setup-shots.mjs). None has a radio or a sound card.
// Callsigns, names and places are made up. Never add a picture that lists this computer's own
// speakers, folders or ports.
const SIZE = { width: 1180, height: 760, scale: 2, maxKB: 700 };

const tab = (id) => ({ view: "settings", theme: "daylight", tab: id });
const closeModal = [["click", ".modal-close"], ["wait", "!document.querySelector('.modal')"]];
/** A file dropped on the window: the system's own file picker cannot be driven. */
const drop = (path) =>
  `window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'tauri://drag-drop', payload: { paths: [${JSON.stringify(path)}], position: { x: 300, y: 300 } } })`;
/** The panel beside the chat is a drawer at this width: open it, and close it again. */
const openPanel = ["run", "document.querySelector('.session-pane.open') || document.querySelector('.peer-header button.toggle-session').click()"];
const closePanel = [["run", "document.querySelector('.session-pane.open') && document.querySelector('.scrim')?.click()"]];
/** The question mark's click: it lands on the help's own layer, over the thing at that point. */
const askAbout = (what) =>
  `(() => { const r = document.querySelector(${JSON.stringify(what)}).getBoundingClientRect(); document.querySelector('.help-layer').dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, clientX: r.x + r.width / 2, clientY: r.y + r.height / 2 })); })()`;
const offer = "[...document.querySelectorAll('.transcript .transfer.in')].find((c) => c.querySelector('button.accept'))";

/** Everything but files. SIM1 answers, and repeats what it is sent. */
const chat = {
  ...SIZE,
  port: 9371,
  shots: [
    { name: "home", view: "home", theme: "daylight", setup: ["station", "heard", "stationInfo"], side: "heard" },
    { name: "header", view: "home", theme: "daylight", clip: ".shell > header", margin: 0 },
    { name: "help", view: "home", theme: "daylight", do: [["click", ".help-toggle"], ["wait", "!!document.querySelector('.help-layer')"], ["run", askAbout(".station-home .open-beacons")], ["wait", "!!document.querySelector('.help-card[data-topic=beacons]')"], ["pause", 400]], after: [["click", ".help-done"]] },
    { name: "manual", view: "home", theme: "daylight", do: [["click", ".rail [data-rail=manual]"], ["wait", "!!document.querySelector('.manual-list')"], ["pause", 400]], after: [["click", ".manual-close"]] },
    { name: "broadcast", view: "home", theme: "daylight", do: [["click", ".station-home .open-broadcast"], ["wait", "!!document.querySelector('.modal .broadcast-text')"], ["set", ".modal .broadcast-text", "QRV on 20 m until 18:00 UTC, 73"]], clip: ".modal", margin: 0, after: closeModal },
    { name: "beacons", view: "home", theme: "daylight", setup: ["beacons"], do: [["click", ".station-home .open-beacons"], ["wait", "!!document.querySelector('.modal input.beacon-toggle')"]], clip: ".modal", margin: 0, after: [["click", ".modal input.beacon-toggle"], ["wait", "!document.querySelector('.modal input.beacon-toggle').checked"], ...closeModal] },
    { name: "on-air", view: "home", theme: "daylight", clip: "section.on-air" },
    { name: "chat", view: "operate", theme: "daylight", setup: ["session", "chat", "panel", "qso"], side: "chats" },
    { name: "session", view: "operate", theme: "daylight", side: "chats", do: [openPanel, ["click", "#panel-tab-session"], ["click", ".session-menu .info-snr"], ["wait", "!!document.querySelector('.peer-snr')", "SIM1's signal report"]], clip: "#panel-pane-session section[aria-labelledby=h-session]", after: [["click", "#panel-tab-qso"], ...closePanel] },
    // Linked with SIM1, which accepts every proposal.
    { name: "plan-form", view: "operate", theme: "daylight", do: [["click", ".rail [data-rail=planned]"], ["click", ".plan-new"], ["wait", "!!document.querySelector('.modal .plan-peer')"], ["set", ".modal .plan-peer", "SIM1"], ["set", ".modal .plan-freq", "14.105"], ["set", ".modal .plan-note", "Bring the antenna results"], ["wait", "!document.querySelector('.modal .plan-send').disabled"]], clip: ".modal", margin: 0, after: [["click", ".modal .plan-send"], ["wait", "!!document.querySelector('.plan[data-state=agreed]')", "SIM1's answer"]] },
    { name: "planned", view: "planned", theme: "daylight" },
    { name: "qso", view: "operate", theme: "daylight", do: [openPanel, ["pause", 500]], clip: "section.qso-card", after: closePanel },
    { name: "macros", view: "operate", theme: "daylight", do: [["set", "textarea.composer", "Good evening, the signal is steady here."], ["click", "button.macro-toggle"], ["wait", "!!document.querySelector('.macro-menu button')"]], clip: ".chat-pane", margin: 0, after: [["click", "button.macro-toggle"], ["set", "textarea.composer", ""]] },
    { name: "games", view: "games", theme: "daylight", setup: ["chess"], game: "C", ready: "!!document.querySelector('.games article canvas') && getComputedStyle(document.querySelector('.games article canvas')).display !== 'none'" },
    { name: "map", view: "map", theme: "daylight", setup: ["disconnect", "mapPins"], ready: "document.querySelectorAll('.map-page .pin').length >= 7", do: [["click", ".map-page .bar button:last-child"]] },
    // Nobody checks in to a net of the simulator's: the stations are added by hand. A net cannot be
    // opened during a link, so this comes after "map", which ends the one with SIM1.
    { name: "net", view: "planned", theme: "daylight", do: [["click", ".net-open-now"], ["set", ".opening .net-name", "Sunday Net"], ["wait", "!document.querySelector('.net-open').disabled", "the minute between broadcasts"], ["click", ".net-open"], ["wait", "!!document.querySelector('.net[data-running=true]')", "the net"], ...["SIM1", "N1TEST", "N2TEST"].flatMap((c) => [["click", ".net-add"], ["set", ".net-add-call", c], ["click", ".net-add-yes"], ["wait", `!!document.querySelector('[data-station="${c}"]')`]])], after: [["click", ".net-close"], ["click", ".net-close-silent"], ["wait", "!!document.querySelector('.net-dismiss')"], ["click", ".net-dismiss"]] },
    { name: "heard", view: "home", theme: "daylight", side: "heard", do: [["wait", "document.querySelectorAll('.heard .row').length >= 6"]], clip: ".sidebar", margin: 0 },
    { name: "station-menu", view: "home", theme: "daylight", side: "heard", do: [["click", ".heard .row[data-callsign=SIM1] button.more"], ["wait", "!!document.querySelector('.station-menu button')"]], clip: ".station-menu", margin: 0, after: [["run", "document.querySelector('.station-menu button').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); document.activeElement?.blur()"]] },
    { name: "propagation", view: "propagation", theme: "daylight", do: [["pick", ".prop-page select", "SIM6"]] },
    { name: "logbook", view: "logbook", theme: "daylight", do: [["click", "table.qsos tbody button.link"], ["wait", "!!document.querySelector('.logbook .qso-form')"]] },
    { name: "queued", view: "operate", theme: "daylight", setup: ["disconnect"], side: "chats", do: [["click", ".conv-row[data-callsign=SIM1] button.item"], ["wait", "!!document.querySelector('.queue-notice')"], ["set", "textarea.composer", "Good evening, are you on 40 m later?"], ["click", "button.send"], ["wait", "!!document.querySelector('.queue-notice .count')", "the queued message"]], clip: ".chat-pane", margin: 0 },
    // Not connected still, from "queued": the button is off while linked with SIM1.
    { name: "relay-send", view: "operate", theme: "daylight", do: [["set", "textarea.composer", "Net moved to 7090 kHz tonight, 73"], ["wait", "!!document.querySelector('button.via-relay-btn:not([disabled])')"], ["click", "button.via-relay-btn"], ["wait", "!!document.querySelector('.modal .relay-via')"], ["set", ".modal .relay-via", "SIM2"], ["wait", "!document.querySelector('.modal .relay-send').disabled"]], clip: ".modal", margin: 0, after: [...closeModal, ["set", "textarea.composer", ""]] },
    { name: "settings-relay", ...tab("relay"), do: [["wait", "!!document.querySelector('.relay-settings .relay-who:not([disabled])')"]], clip: ".relay-settings" },
    { name: "settings-station", ...tab("station") },
    { name: "settings-notifications", ...tab("notifications"), clip: "#panel-notifications section.notifications" },
    { name: "settings-appearance", ...tab("appearance"), clip: "section[aria-labelledby=h-theme]" },
  ],
};

/** Files, with a SIM1 that offers notes.txt and then a picture; `photo` is a picture to send. */
const files = (photo) => ({
  ...SIZE,
  port: 9373,
  env: { MC_SIM_PEER_OFFERS: "1" },
  shots: [
    { name: "file-offer", view: "operate", theme: "daylight", setup: ["station", "session"], do: [["wait", `!!${offer}`, "SIM1's offer"]], clip: ".transcript .transfer.in" },
    { name: "files", view: "files", theme: "daylight", ready: "true", do: [
      ["click", ".rail [data-rail=chats]"], ["click", ".transcript .transfer.in button.accept"],
      ["wait", `${offer}?.querySelector('.name').textContent.trim() === 'photo.jpg'`, "the picture's offer"], ["run", `${offer}.querySelector('button.accept').click()`],
      ["wait", "document.querySelectorAll('.transcript .transfer.in[data-state=complete]').length === 2", "both files"], ["click", ".rail [data-rail=files]"], ["wait", "document.querySelectorAll('.files-table tbody tr').length === 2"]] },
    { name: "file-send", view: "operate", theme: "daylight", do: [["run", drop(photo)], ["wait", "!!document.querySelector('.send-file .airtime')", "the file prepared"]], clip: ".send-file", margin: 0, after: [["click", ".send-file .cancel"]] },
    { name: "call", view: "operate", theme: "daylight", setup: ["disconnect"], do: [["click", ".rail [data-rail=settings]"], ["click", "#tab-chat"], ["click", "input.chat-ask-before-call"], ["click", ".rail [data-rail=chats]"], ["click", ".peer-header button.primary"], ["wait", "!!document.querySelector('.modal')"]], clip: ".modal", margin: 0, after: closeModal },
  ],
});

export const simulatorRuns = (photo) => [chat, files(photo)];
/** The setup guide's pictures (scripts/manual-setup-shots.mjs). */
export const setupRun = { ...SIZE, port: 9372, names: ["guide-welcome", "guide-station", "guide-modem", "guide-audio", "guide-rig", "guide-operate", "guide-computer", "strip", "modem-menu", "rig-builtin", "rig-hamlib", "busy-detector", "frequency-list", "encryption", "spectrum-source"] };
/** Remote access and the Band page (scripts/manual-remote-shots.mjs): the window with the core replaced by a page's own answers
 *  (apps/desktop/scripts/help-fixture.html), so the addresses and signals are made up, and no second computer or radio is needed. */
export const remoteRun = [
  { name: "remote-pair", query: "?remote=code", tab: "remote", clip: ".remote-devices" },
  { name: "remote-allow", query: "?remote=ask", clip: ".modal" },
  { name: "remote-connect", query: "?viewer=known", tab: "remote", clip: ".connect-station" },
  { name: "remote-controlling", query: "?viewer=operate" },
  { name: "band", query: "?band", band: 14_105_000 },
];
/** The phone's pictures come from its own repository: `SHOTS=dir npm test` there makes heard.png and chat.png.
 *  They are kept as manual/pictures/phone-*.webp, and not taken here. */
export const phoneShots = ["phone-heard", "phone-chat"];
/** Every picture the manual may use. */
export const allShots = [...remoteRun.map((s) => s.name), ...chat.shots.map((s) => s.name), ...files("").shots.map((s) => s.name), ...setupRun.names, ...phoneShots];
