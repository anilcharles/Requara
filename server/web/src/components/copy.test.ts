import { afterEach, describe, expect, it, vi } from "vitest";
import { copyText } from "./copy";

// jsdom has neither navigator.clipboard nor execCommand, like a page on plain http has no clipboard.
const clipboard = (v: unknown) => Object.defineProperty(navigator, "clipboard", { value: v, configurable: true });
let copied: string | undefined;
const exec = (ok: boolean) => {
  document.execCommand = vi.fn(() => {
    copied = (document.activeElement as HTMLTextAreaElement).value;
    return ok;
  });
};
afterEach(() => {
  clipboard(undefined);
  copied = undefined;
  document.body.innerHTML = "";
});

describe("copyText", () => {
  it("uses the clipboard where the browser has one", async () => {
    const writeText = vi.fn(async () => {});
    clipboard({ writeText });
    exec(true);
    expect(await copyText("a")).toBe(true);
    expect(writeText).toHaveBeenCalledWith("a");
    expect(document.execCommand).not.toHaveBeenCalled();
  });

  it("copies through a selection on plain http, leaves nothing behind and gives the focus back", async () => {
    document.body.innerHTML = '<div role="dialog"><button>Copy</button></div>';
    const button = document.querySelector("button")!;
    button.focus();
    exec(true);
    expect(await copyText("curl -X GET")).toBe(true);
    expect(copied).toBe("curl -X GET");
    expect(document.querySelector("textarea")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("says so when the browser refuses both", async () => {
    clipboard({ writeText: async () => Promise.reject(new Error("denied")) });
    exec(false);
    expect(await copyText("a")).toBe(false);
  });
});
