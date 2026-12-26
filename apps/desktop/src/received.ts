// A received file, from its card or the Files page: shown in its folder here,
// or, while the window shows another station, copied to this computer.
import { otherStation, saveReceived } from "./viewerState";
import type { TransferView } from "./bindings/TransferView";
import { t } from "./i18n";
import { fileAct, files } from "./store";

export const receivedLabel = () => t(otherStation.value ? "viewer.saveCopy" : "files.card.showInFolder");

export async function openReceived(v: TransferView) {
  if (!otherStation.value) return fileAct({ type: "showInFolder", id: v.id });
  const { save } = await import("@tauri-apps/plugin-dialog");
  const path = await save({ defaultPath: v.savedName ?? v.originalName });
  if (path) files.error = await saveReceived(v.id, path);
}
