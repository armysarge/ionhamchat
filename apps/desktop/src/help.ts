// Help inside the app (roadmap 10): what the question mark says about each thing on the screen.
// A thing carries its topic's name in `data-help`; what has none belongs to the nearest thing
// around it that has. This module is the part with no Vue in it. HelpPointer.vue does the pointing
// and help.test.mjs checks that every topic has its words, its place in the manual and a user.

/** title: the app's own name for the thing. manual: where the manual says more (an id in
 *  manual/manual.html). text: the words, when they are not `help.text.<topic>`. */
export interface HelpTopic { title: string; manual: string; text?: string }

const topic = (title: string, manual: string, text?: string): HelpTopic => (text ? { title, manual, text } : { title, manual });
/** The tour has said it already. */
const toured = (step: string, manual: string) => topic(`tour.step.${step}.title`, manual, `tour.step.${step}.body`);

export const HELP = {
  // The top of the window.
  "top-bar": topic("help.name.top-bar", "top-bar"),
  station: toured("station", "top-bar"),
  "modem-menu": topic("features.title", "modems"),
  answering: toured("answering", "answering"),
  "answer-choice": topic("wizard.operate.title", "answering"),
  "encryption-switch": topic("encryption.encryptionTitle", "encryption"),
  "broadcast-menu": topic("broadcast.title", "broadcast"),
  away: topic("extras.away.title", "away"),
  "next-beacon": topic("beacon.next", "beacons"),
  "modem-state": toured("status", "top-bar"),
  clock: topic("help.name.clock", "top-bar"),
  "help-button": topic("help.button", "help"),
  "window-buttons": topic("help.name.window-buttons", "this-computer"),
  notice: topic("help.name.notice", "trouble"),
  waiting: topic("help.name.waiting", "channel-busy"),
  held: topic("help.name.held", "encryption"),
  // The station panel.
  "station-panel": topic("help.name.station-panel", "station-panel"),
  frequency: toured("frequency", "station-panel"),
  "band-mode": topic("help.name.band-mode", "station-panel"),
  "frequency-pick": topic("strip.freqList", "frequency-list"),
  "profile-switch": toured("profiles", "profiles"),
  tune: topic("strip.tune", "station-panel"),
  "rig-panel": topic("rigPanel.title", "station-panel"),
  // The pages, and their buttons on the left.
  operate: topic("nav.operate", "around"),
  chats: toured("chats", "left-side"),
  files: topic("nav.files", "files"),
  relay: topic("nav.relay", "relaying"),
  planned: topic("nav.planned", "planned"),
  "plan-form": topic("plans.form.title", "planned"),
  "plan-now": topic("help.name.plan-now", "planned-start"),
  net: topic("help.name.net", "nets"),
  "net-now": topic("help.name.net-now", "nets-taking-part"),
  broadcasts: topic("nav.broadcasts", "broadcast"),
  logbook: topic("nav.logbook", "logbook"),
  games: topic("nav.games", "games"),
  map: topic("nav.map", "map"),
  band: topic("nav.band", "band"),
  "band-width": topic("band.width", "band"),
  "clear-spots": topic("band.mark", "band"),
  propagation: topic("nav.propagation", "propagation"),
  diagnostics: topic("nav.diagnostics", "asking"),
  settings: toured("settings", "settings"),
  manual: topic("nav.manual", "help"),
  "logbook-export": topic("logbook.export.button", "logbook"),
  // The lists of stations.
  heard: topic("tour.step.heard.title", "heard"),
  star: topic("help.name.star", "heard"),
  "station-menu": topic("help.name.station-menu", "heard"),
  "new-chat": topic("help.name.new-chat", "calling"),
  "old-chats": topic("help.name.old-chats", "old-chats"),
  // Operate.
  cq: toured("cq", "cq"),
  broadcast: toured("broadcast", "broadcast"),
  beacons: toured("beacons", "beacons"),
  "station-state": topic("home.stateAria", "around"),
  spectrum: topic("spectrumSource.title", "on-air"),
  "on-air": toured("onAir", "on-air"),
  channel: topic("onAir.live.channel", "on-air"),
  "ignore-busy": topic("wait.ignore", "channel-busy"),
  // A chat.
  call: topic("tour.step.call.title", "calling"),
  "call-confirm": topic("callConfirm.setting", "calling"),
  "call-progress": topic("help.name.call-progress", "calling"),
  "link-security": topic("help.name.link-security", "encryption"),
  "station-id": topic("help.name.station-id", "ending"),
  messages: topic("help.name.messages", "messages"),
  "file-card": topic("help.name.file-card", "files"),
  "auto-connect": topic("help.name.auto-connect", "when-heard"),
  composer: topic("tour.step.compose.title", "messages"),
  macros: topic("macros.title", "writing"),
  emoji: topic("emoji.title", "writing"),
  attach: topic("composer.attach", "files"),
  "relay-send": topic("relay.send.button", "relay"),
  qso: topic("operate.qsoRecord", "qso"),
  session: topic("session.title", "during-link"),
  "ask-peer": topic("help.name.ask-peer", "during-link"),
  qsy: topic("qsy.title", "qsy"),
  telemetry: topic("telemetry.title", "during-link"),
  activity: topic("activity.title", "trouble"),
  // Settings and the setup guide.
  "setup-guide": topic("settings.setup.title", "setup"),
  "station-details": topic("settings.tabs.station", "your-station"),
  share: topic("stationInfo.share.title", "during-link"),
  psk: topic("psk.title", "your-station"),
  gps: topic("gps.title", "gps"),
  logging: topic("logging.title", "logging"),
  "auto-log": topic("logbook.finaliseOnDisconnect", "qso"),
  profiles: topic("settings.stationProfiles", "profiles"),
  "add-station": topic("settings.addStation", "modems"),
  ports: topic("help.name.ports", "modems"),
  "modem-launch": topic("modemLaunch.title", "modems"),
  "modem-info": topic("modem.title", "modems"),
  "listen-first": topic("modem.lbt", "channel-busy"),
  "busy-detector": topic("busyTuning.title", "busy-detector"),
  ptt: topic("rigSettings.pttMethod", "radio"),
  "ptt-test": topic("rigSettings.pttTest", "radio"),
  cat: topic("help.name.cat", "radio"),
  "cat-import": topic("rigSettings.importFile", "radio"),
  "rig-test": topic("rigSettings.testOwn", "radio-link"),
  "cat-log": topic("rigSettings.catLog", "radio-link"),
  "frequency-control": topic("rigSettings.freqControl", "radio"),
  "rig-reading": topic("help.name.rig-reading", "radio"),
  "frequency-test": topic("help.name.frequency-test", "radio"),
  "rig-address": topic("help.name.rig-address", "radio"),
  region: topic("rigSettings.region", "frequency-list"),
  "band-levels": topic("bandLevels.title", "sound-levels"),
  "frequency-list": topic("freqList.title", "frequency-list"),
  schedule: topic("schedule.title", "frequency-list"),
  audio: topic("help.name.audio", "sound-card"),
  "spectrum-source": topic("spectrumSource.title", "spectrum-source"),
  "beacon-content": topic("beaconSettings.title", "beacons"),
  writing: topic("chatSettings.title", "writing"),
  "file-settings": topic("files.settings.title", "files"),
  "relay-settings": topic("relay.settings.title", "relaying"),
  remote: topic("remote.title", "remote-access"),
  "connect-station": topic("viewer.title", "remote-access"),
  "remote-devices": topic("remote.devices", "remote-access"),
  notifications: topic("notifySettings.title", "notifications"),
  sounds: topic("sounds.title", "notifications"),
  encryption: topic("encryption.title", "encryption"),
  signing: topic("signing.title", "signing"),
  "station-key": topic("help.name.station-key", "keys"),
  trusted: topic("encryption.trusted.title", "keys"),
  computer: topic("computer.heading", "this-computer"),
  updates: topic("updates.title", "updating"),
  language: topic("help.name.language", "look"),
  theme: topic("theme.title", "look"),
  layout: topic("layout.title", "layouts"),
  about: topic("settings.tabs.about", "asking"),
  licences: topic("licences.title", "asking"),
  "diagnostics-file": topic("diagnostics.file.title", "asking"),
} satisfies Record<string, HelpTopic>;

export type HelpId = keyof typeof HELP;

/** The topic of each settings page: its tab, and what is on the page outside its cards. */
export const SETTINGS_HELP = {
  station: "station-details", logging: "logging", gps: "gps", profiles: "profiles", modem: "modem-menu", rig: "cat", audio: "audio", beacon: "beacon-content", chat: "writing",
  files: "file-settings", relay: "relay-settings", remote: "remote", notifications: "notifications", encryption: "encryption", computer: "computer",
  updates: "updates", appearance: "theme", about: "about",
} as const satisfies Record<string, HelpId>;

export const helpText = (id: HelpId): string => (HELP[id] as HelpTopic).text ?? `help.text.${id}`;

/** What help there is for an element: the nearest thing around it with a topic, and the app's own
 *  words for the control itself (its tooltip, such as why a button is off), if it has any. */
export function topicAt(el: Element | null): { id: HelpId; el: HTMLElement; tip: string } | null {
  const found = el?.closest<HTMLElement>("[data-help]");
  const id = found?.dataset.help;
  if (!found || !id || !Object.prototype.hasOwnProperty.call(HELP, id)) return null;
  const titled = el!.closest<HTMLElement>("[title]");
  return { id: id as HelpId, el: found, tip: titled && found.contains(titled) ? titled.title : "" };
}
