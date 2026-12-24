import { afterEach, expect, it, vi } from "vitest";
import { shortcut } from "./shortcut";

const LABELS = ["⌘K", "⌘,", "⌥⌘C", "⌘↵"];
const on = (userAgent: string) => vi.stubGlobal("navigator", { userAgent });
afterEach(() => vi.unstubAllGlobals());

it.each(["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Safari/605.1.15", "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) Mobile/15E148"])("keeps the Mac keys on %s", (ua) => {
  on(ua);
  expect(LABELS.map(shortcut)).toEqual(LABELS);
});

it.each(["Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/140.0", "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Firefox/140.0"])("says Ctrl and Alt on %s", (ua) => {
  on(ua);
  expect(LABELS.map(shortcut)).toEqual(["Ctrl+K", "Ctrl+,", "Ctrl+Alt+C", "Ctrl ↵"]);
});
