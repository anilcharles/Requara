const onMac = () => /Mac OS X/.test(navigator.userAgent); // iPhones and iPads say it too

/** A shortcut's label for this computer, from its Mac one: "⌥⌘C" is "Ctrl+Alt+C" on Windows and Linux, as in the desktop app. */
export function shortcut(mac: string): string {
  if (onMac()) return mac;
  const key = mac.replace(/[⌘⌥]/g, "");
  return key === "↵" ? "Ctrl ↵" : `Ctrl+${mac.includes("⌥") ? "Alt+" : ""}${key}`;
}
