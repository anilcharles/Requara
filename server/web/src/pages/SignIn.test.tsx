import { fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { json, stubFetch } from "../test/helpers";

// The sign-in options are cached per module, so each test imports the page afresh.
beforeEach(() => vi.resetModules());

async function open(url: string, providers: Response) {
  stubFetch({ "GET /auth/providers": providers });
  const { default: SignIn } = await import("./SignIn");
  render(
    <MemoryRouter initialEntries={[url]}>
      <SignIn />
    </MemoryRouter>,
  );
}
const email = () => json({ org: "Acme", providers: [{ id: "email", name: "Email", type: "email", product: "email" }] });

describe("/signin", () => {
  it("names the organization and comes back to the page that asked for the sign-in", async () => {
    const assign = vi.fn();
    vi.stubGlobal("location", { ...window.location, assign });
    await open("/signin?redirect=%2Fsettings%2Fkeys", email());
    expect(await screen.findByText("to Acme")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Continue with Email" }));
    expect(assign).toHaveBeenCalledWith("/auth/login?provider=email&redirect=%2Fsettings%2Fkeys");
  });

  it("goes to the APIs page when nothing asked for the sign-in", async () => {
    const assign = vi.fn();
    vi.stubGlobal("location", { ...window.location, assign });
    await open("/signin", email());
    fireEvent.click(await screen.findByRole("button", { name: "Continue with Email" }));
    expect(assign).toHaveBeenCalledWith("/auth/login?provider=email&redirect=%2Fapis");
  });

  it("shows why the last sign-in failed", async () => {
    await open("/signin?error=This+sign-in+link+expired+or+was+already+used.", email());
    expect((await screen.findByRole("alert")).textContent).toContain("This sign-in link expired or was already used.");
  });

  it("names the organization too once a failed load is tried again", async () => {
    await open("/signin", json({}, 502));
    const again = await screen.findByRole("button", { name: "Try again" });
    stubFetch({ "GET /auth/providers": email() });
    fireEvent.click(again);
    expect(await screen.findByText("to Acme")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Continue with Email" })).toBeTruthy();
  });

  it("lets people go on without signing in", async () => {
    await open("/signin", email());
    const link = screen.getByRole("link", { name: /Continue without signing in/ });
    expect(link.getAttribute("href")).toBe("/");
    link.addEventListener("click", (e) => e.preventDefault());
    fireEvent.click(link);
    const { selectedWorkspace } = await import("../api");
    const { PERSONAL_ID } = await import("../personal/backend");
    expect(selectedWorkspace()).toBe(PERSONAL_ID);
  });
});
