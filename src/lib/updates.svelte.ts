// Covebar's own updates, from its GitHub releases (release builds also check by themselves).
// Shared, because Settings offers them in more than one place.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type UpdateInfo = { version: string; notes: string | null };

export const updates = $state<{ found: UpdateInfo | null; busy: boolean; note: string; percent: number | null }>({
  found: null,
  busy: false,
  /** How the last check or install went; empty before the first. */
  note: "",
  percent: null,
});

let started = false;
export function watchUpdates() {
  if (started) return;
  started = true;
  listen<UpdateInfo | null>("update-available", (e) => (updates.found = e.payload));
  listen<[number, number | null]>("update-progress", (e) => {
    const [got, total] = e.payload;
    updates.percent = total ? Math.min(100, (got / total) * 100) : null;
  });
  invoke<UpdateInfo | null>("found_update").then((f) => (updates.found = f));
}

export async function checkUpdate() {
  updates.busy = true;
  updates.note = "Checking…";
  try {
    updates.found = await invoke<UpdateInfo | null>("check_update");
    updates.note = updates.found ? "" : "You have the latest version.";
  } catch (e) {
    updates.note = `Couldn't check for updates: ${e}`;
  } finally {
    updates.busy = false;
  }
}

export async function installUpdate() {
  updates.busy = true;
  updates.note = "Downloading the update…";
  try {
    await invoke("install_update");
  } catch (e) {
    updates.note = `Couldn't install the update: ${e}`;
    updates.percent = null;
    updates.busy = false;
  }
}
