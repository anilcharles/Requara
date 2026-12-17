import { fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it } from "vitest";
import { callsTo, json, stubFetch } from "../test/helpers";
import SignInEmail from "./SignInEmail";

const open = (query: string) =>
  render(
    <MemoryRouter initialEntries={[`/signin/email?${query}`]}>
      <SignInEmail />
    </MemoryRouter>,
  );
const flowOk = (desktop = false) => json({ org: "Acme", desktop });
const field = () => screen.findByRole("textbox", { name: "Email address" }) as Promise<HTMLInputElement>;
const send = async (address: string) => {
  fireEvent.change(await field(), { target: { value: address } });
  fireEvent.click(screen.getByRole("button", { name: "Email me a sign-in link" }));
};

describe("/signin/email?flow: asking for a link", () => {
  it("sends the flow and the address, then says where the link went and for how long it works", async () => {
    const fetched = stubFetch({ "GET /auth/email": flowOk(), "POST /auth/email/start": json({ sent: true, expiresInMinutes: 10 }) });
    open("flow=f%261");
    await send("ana@acme.dev");
    expect(await screen.findByText(/If ana@acme.dev may sign in to Acme.*expires in 10 minutes/)).toBeTruthy();
    expect(callsTo(fetched, "/auth/email")[0].url).toBe("/auth/email?flow=f%261");
    const [start] = callsTo(fetched, "/auth/email/start");
    expect(start.body).toEqual({ flow: "f&1", email: "ana@acme.dev" });
    expect(start.headers.get("X-Requested-With")).toBe("requara");
  });

  it("moves focus to the answer, and back to the address to change it", async () => {
    stubFetch({ "GET /auth/email": flowOk(), "POST /auth/email/start": json({ sent: true }) });
    open("flow=f1");
    await send("ana@acme.dev");
    await screen.findByText("Check your email");
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement!.textContent).toContain("Check your email");
    fireEvent.click(screen.getByRole("button", { name: "Use a different address" }));
    const input = await field();
    expect(input.value).toBe("ana@acme.dev");
    expect(document.activeElement).toBe(input);
  });

  it("tells desktop users to open the link on this computer", async () => {
    stubFetch({ "GET /auth/email": flowOk(true), "POST /auth/email/start": json({ sent: true }) });
    open("flow=f1");
    await send("ana@acme.dev");
    expect(await screen.findByText(/Open it on this computer/)).toBeTruthy();
  });

  it("keeps the address and shows the server's reason when the link isn't sent", async () => {
    stubFetch({ "GET /auth/email": flowOk(), "POST /auth/email/start": json({ error: "Too many sign-in links requested." }, 429) });
    open("flow=f1");
    await send("ana@acme.dev");
    expect((await screen.findByRole("alert")).textContent).toContain("Too many sign-in links requested.");
    expect((await field()).value).toBe("ana@acme.dev");
    expect((screen.getByRole("button", { name: "Email me a sign-in link" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("says the server can't be reached, not the browser's own network error", async () => {
    stubFetch({
      "GET /auth/email": flowOk(),
      "POST /auth/email/start": () => {
        throw new TypeError("NetworkError when attempting to fetch resource.");
      },
    });
    open("flow=f1");
    await send("ana@acme.dev");
    expect((await screen.findByRole("alert")).textContent).toBe("Couldn't reach the server. Check your connection and try again.");
  });

  it("offers the way back when the flow expired", async () => {
    stubFetch({ "GET /auth/email": json({ error: "sign-in expired, please try again" }, 410) });
    open("flow=old");
    expect((await screen.findByRole("alert")).textContent).toContain("sign-in expired");
    expect(screen.getByRole("link", { name: "Back to sign in" }).getAttribute("href")).toBe("/signin");
    expect(screen.queryByRole("textbox")).toBeNull();
  });
});

describe("/signin/email?token: the link from the email", () => {
  it("asks first, then posts the token as a form, so a mail scanner can't use the link up", async () => {
    stubFetch({ "GET /auth/email": json({ org: "Acme", email: "ana@acme.dev" }) });
    const { container } = open("token=t-1");
    const go = await screen.findByRole("button", { name: "Continue" });
    expect(screen.getByText("ana@acme.dev")).toBeTruthy();
    const form = container.querySelector("form")!;
    expect([form.method, form.getAttribute("action")]).toEqual(["post", "/auth/email/verify"]);
    expect(form.querySelector<HTMLInputElement>("input[name=token]")!.value).toBe("t-1");
    expect(go.getAttribute("type")).toBe("submit");
  });

  it("says when the link expired or was used, with no Continue button", async () => {
    stubFetch({ "GET /auth/email": json({ error: "This sign-in link expired or was already used. Request a new one." }, 410) });
    open("token=old");
    expect((await screen.findByRole("alert")).textContent).toContain("expired or was already used");
    expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
    expect(screen.getByRole("link", { name: "Back to sign in" })).toBeTruthy();
  });
});
