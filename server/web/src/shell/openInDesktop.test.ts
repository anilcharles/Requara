import { describe, expect, it } from "vitest";
import { desktopSignInUrl } from "./openInDesktop";

describe("desktopSignInUrl (#623)", () => {
  it("names this server, URL-encoded", () => {
    expect(desktopSignInUrl("https://requara.acme.example")).toBe("requara://signin?server=https%3A%2F%2Frequara.acme.example");
  });
  it("keeps a port and drops a trailing slash", () => {
    expect(desktopSignInUrl("http://localhost:5176/")).toBe("requara://signin?server=http%3A%2F%2Flocalhost%3A5176");
  });
});
