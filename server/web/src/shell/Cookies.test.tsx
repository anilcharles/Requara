import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { callsTo, json, stubFetch } from "../test/helpers";
import CookiesModal from "./Cookies";
import { ownerMe, renderShell } from "./testing";

const jar = [
  { domain: "acme.dev", path: "/", name: "sid", value: "abc" },
  { domain: "acme.dev", path: "/app", name: "theme", value: "dark" },
];
async function setup(over: Parameters<typeof stubFetch>[0] = {}) {
  const f = stubFetch({ "GET /api/me": ownerMe(), "GET /api/cookies": json(jar), "DELETE /api/cookies": new Response(null, { status: 204 }), ...over });
  await renderShell(<CookiesModal open onClose={() => {}} />);
  return f;
}
const deletes = (f: ReturnType<typeof stubFetch>) => callsTo(f, "/api/cookies").filter((c) => c.init.method === "DELETE").map((c) => c.url);

describe("cookies", () => {
  it("says when there are none, and offers no Delete all", async () => {
    await setup({ "GET /api/cookies": json([]) });
    expect(await screen.findByText("No cookies yet")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Delete all" })).toBeNull();
  });

  it("deletes the one cookie its button names", async () => {
    const f = await setup();
    fireEvent.click(await screen.findByRole("button", { name: "Delete cookie theme" }));
    await waitFor(() => expect(deletes(f)).toEqual(["/api/cookies?domain=acme.dev&path=%2Fapp&name=theme"]));
  });

  it("deletes all only after the confirmation", async () => {
    const f = await setup();
    fireEvent.click(await screen.findByRole("button", { name: "Delete all" }));
    expect(deletes(f)).toEqual([]);
    fireEvent.click(await screen.findByRole("button", { name: "OK" }));
    await waitFor(() => expect(deletes(f)).toEqual(["/api/cookies?"]));
  });

  it("says so when a delete fails", async () => {
    await setup({ "DELETE /api/cookies": json({ error: "read-only" }, 403) });
    fireEvent.click(await screen.findByRole("button", { name: "Delete cookie sid" }));
    expect(await screen.findByText(/Couldn't delete.*read-only/)).toBeTruthy();
  });

  it("says so when the cookies can't be loaded, not that there are none, and tries again", async () => {
    let calls = 0;
    await setup({ "GET /api/cookies": () => (calls++ ? json(jar) : json({ error: "database is down" }, 500)) });
    expect(await screen.findByText("Couldn't load your cookies")).toBeTruthy();
    expect(screen.getByText("database is down")).toBeTruthy();
    expect(screen.queryByText("No cookies yet")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect((await screen.findAllByText(jar[0].domain)).length).toBeGreaterThan(0);
    expect(screen.queryByText("Couldn't load your cookies")).toBeNull();
  });
});
