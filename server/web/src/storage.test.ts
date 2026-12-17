import { describe, expect, it } from "vitest";
import { usableStorage } from "./storage";

describe("usableStorage", () => {
  it("stands in for a localStorage the browser blocks", () => {
    const w = {} as Window;
    Object.defineProperty(w, "localStorage", {
      configurable: true,
      get() {
        throw new DOMException("The operation is insecure.", "SecurityError");
      },
    });
    usableStorage(w);
    expect(w.localStorage.getItem("a")).toBeNull();
    w.localStorage.setItem("a", "1");
    expect([w.localStorage.getItem("a"), w.localStorage.length, w.localStorage.key(0)]).toEqual(["1", 1, "a"]);
    w.localStorage.removeItem("a");
    expect(w.localStorage.length).toBe(0);
  });

  it("leaves a working localStorage alone", () => {
    const before = window.localStorage;
    usableStorage(window);
    expect(window.localStorage).toBe(before);
  });
});
