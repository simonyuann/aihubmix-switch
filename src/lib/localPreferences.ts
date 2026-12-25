/** 受限 WebView 可能连 localStorage 本身都不允许访问。值的校验和默认值由各偏好决定。 */
export function readLocalPreference(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** 只有 null 删除键，空字符串仍是有效值。 */
export function writeLocalPreference(key: string, value: string | null): boolean {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}
