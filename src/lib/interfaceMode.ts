import { useSyncExternalStore } from "react";
import {
  readLocalPreference,
  writeLocalPreference,
} from "@/lib/localPreferences";

const KEY = "aihubmix:advanced-interface";
const EVENT = "aihubmix:interface-changed";

// 写入失败或读不回时，仍允许当前窗口切换界面。
let unsavedMode: boolean | undefined;

function getAdvancedInterface(): boolean {
  return unsavedMode ?? (readLocalPreference(KEY) === "true");
}

export function setAdvancedInterface(enabled: boolean): void {
  const value = String(enabled);
  const saved =
    writeLocalPreference(KEY, value) && readLocalPreference(KEY) === value;
  unsavedMode = saved ? undefined : enabled;
  window.dispatchEvent(new Event(EVENT));
}

function subscribe(callback: () => void) {
  function onStorage(event: StorageEvent) {
    if (event.key !== KEY && event.key !== null) return;
    unsavedMode = undefined;
    callback();
  }
  window.addEventListener(EVENT, callback);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(EVENT, callback);
    window.removeEventListener("storage", onStorage);
  };
}

export function useAdvancedInterface(): boolean {
  return useSyncExternalStore(subscribe, getAdvancedInterface, () => false);
}
