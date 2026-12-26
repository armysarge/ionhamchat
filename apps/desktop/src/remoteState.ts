// Remote access in the window: read from the shell at start, then kept up to
// date by its `remote-status` event. Every change goes to the shell's own
// commands (remote.rs); a refusal comes back in words.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { computed, ref } from "vue";
import { describeError } from "./api";
import { connectedNames, type RemoteRole, type RemoteStatus } from "./remote";

export const remote = ref<RemoteStatus | null>(null);
export const remoteNames = computed(() => connectedNames(remote.value));

let started = false;
export async function startRemote() {
  if (started) return;
  started = true;
  let told = false;
  await listen<RemoteStatus>("remote-status", (e) => {
    told = true;
    remote.value = e.payload;
  });
  try {
    const now = await invoke<RemoteStatus | null>("remote_status");
    // An event that came meanwhile is newer.
    if (!told) remote.value = now;
  } catch {
    // No service in this window (start-up failed): there is nothing to show.
  }
}

async function ask(command: string, args?: Record<string, unknown>): Promise<string> {
  try {
    await invoke(command, args);
    return "";
  } catch (e) {
    return describeError(e);
  }
}
export const setRemote = (on: boolean, port: number) => ask("remote_set", { on, port });
export const pairDevice = () => ask("remote_pair");
export const stopPairing = () => ask("remote_pair_stop");
export const answerDevice = (id: string, role: RemoteRole | null) => ask("remote_answer", { id, role });
export const removeDevice = (id: string) => ask("remote_remove", { id });
export const setDeviceRole = (id: string, role: RemoteRole) => ask("remote_role", { id, role });
