/**
 * Which section of Settings is showing.
 *
 * Held here, not in `Settings.svelte`, so something outside the view (the
 * status bar's "Manage" and "Link in Settings") can open a section. Front-end
 * state only: no command and no event.
 */

import { showView } from "../../router";

export type SettingsSectionId =
  | "appearance"
  | "audio"
  | "capture"
  | "background"
  | "notifications"
  | "storage"
  | "cloud"
  | "advanced"
  | "about";

let current = $state<SettingsSectionId>("appearance");

export const settingsSection = {
  get current() {
    return current;
  },
  set current(id: SettingsSectionId) {
    current = id;
  },
};

/** Selects the section, then shows the Settings view. */
export function openSettings(section: SettingsSectionId) {
  current = section;
  showView("settings");
}
