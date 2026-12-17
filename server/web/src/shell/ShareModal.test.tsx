import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { callsTo, json, stubFetch } from "../test/helpers";
import ShareModal from "./ShareModal";
import { ownerMe, renderShell, twoWorkspaces } from "./testing";

const members = [
  { userId: "u1", name: "Alex Morgan", email: "alex@example.com", role: "owner", pending: false },
  { userId: "u2", name: "Sam Lee", email: "sam@example.com", role: "editor", pending: false },
  { userId: "", name: "", email: "new@example.com", role: "viewer", pending: true },
];

type Routes = Parameters<typeof stubFetch>[0];
async function setup(over: Routes = {}) {
  const fetchMock = stubFetch({
    "GET /api/me": ownerMe(),
    "GET /api/workspaces": twoWorkspaces(),
    "GET /api/members": json(members),
    "POST /api/members/invite": json({}),
    "DELETE /api/members/invite": new Response(null, { status: 204 }),
    "DELETE /api/members/u2": new Response(null, { status: 204 }),
    "PATCH /api/members/u2": json({}),
    ...over,
  });
  await renderShell(<ShareModal open onClose={() => {}} />);
  return fetchMock;
}
const email = () => screen.getByPlaceholderText("Add people by email") as HTMLInputElement;
const type = (v: string) => fireEvent.change(email(), { target: { value: v } });
const pick = async (trigger: HTMLElement, item: string) => {
  fireEvent.keyDown(trigger, { key: "Enter" });
  fireEvent.click(await screen.findByRole("menuitem", { name: item }));
};

describe("sharing a workspace", () => {
  it("names the workspace and lists people, with invites marked", async () => {
    await setup();
    expect(await screen.findByRole("dialog", { name: "Share Payments team" })).toBeTruthy();
    expect(await screen.findByText("Sam Lee")).toBeTruthy();
    expect(screen.getByText("Invited")).toBeTruthy();
  });

  it("invites the trimmed address with the chosen role, once, and clears the field", async () => {
    let answer: (r: Response) => void = () => {};
    const f = await setup({ "POST /api/members/invite": () => new Promise<Response>((r) => (answer = r)) });
    await waitFor(() => expect(email().disabled).toBe(false));
    type("  kim@example.com ");
    fireEvent.keyDown(email(), { key: "Enter" });
    await waitFor(() => expect(callsTo(f, "/api/members/invite")).toHaveLength(1));
    fireEvent.keyDown(email(), { key: "Enter" }); // still sending: a second Enter must not invite again
    await new Promise((r) => setTimeout(r, 20));
    expect(callsTo(f, "/api/members/invite").map((c) => c.body)).toEqual([{ email: "kim@example.com", role: "editor" }]);
    answer(json({}));
    await screen.findByText("Invite sent to kim@example.com");
    expect(email().value).toBe("");
  });

  it("does not invite a blank address", async () => {
    const f = await setup();
    await waitFor(() => expect(email().disabled).toBe(false));
    type("   ");
    expect((screen.getByRole("button", { name: "Invite" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.keyDown(email(), { key: "Enter" });
    await new Promise((r) => setTimeout(r, 20));
    expect(callsTo(f, "/api/members/invite")).toHaveLength(0);
  });

  it("names each role picker by the person it changes", async () => {
    const f = await setup();
    expect(await screen.findByRole("button", { name: "Role for new@example.com Can view" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Role for new people Can edit" })).toBeTruthy();
    await pick(screen.getByRole("button", { name: "Role for Sam Lee Can edit" }), "Can view");
    await waitFor(() => expect(callsTo(f, "/api/members/u2")[0]?.body).toEqual({ role: "viewer" }));
  });

  it("removes a member, and cancels a pending invite by its address", async () => {
    const f = await setup();
    await pick(await screen.findByRole("button", { name: /Sam Lee/ }), "Remove");
    await waitFor(() => expect(callsTo(f, "/api/members/u2")[0]?.init.method).toBe("DELETE"));
    await pick(screen.getByRole("button", { name: /new@example.com/ }), "Cancel invite");
    await waitFor(() => expect(callsTo(f, "/api/members/invite")[0]?.url).toBe("/api/members/invite?email=new%40example.com"));
  });

  it("lets only owners invite or change roles", async () => {
    await setup({ "GET /api/me": ownerMe({ memberRole: "editor" }) });
    expect(await screen.findByText("Sam Lee")).toBeTruthy();
    expect((screen.getByPlaceholderText("Only workspace owners can invite") as HTMLInputElement).disabled).toBe(true);
    expect(screen.queryByRole("button", { name: /Sam Lee/ })).toBeNull();
  });

  it("says so when the people can't be loaded, instead of showing an empty list", async () => {
    let calls = 0;
    await setup({ "GET /api/members": () => (calls++ ? json(members) : json({ error: "database is down" }, 500)) });
    expect(await screen.findByText("Couldn't load the people with access")).toBeTruthy();
    expect(screen.getByText("database is down")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Sam Lee")).toBeTruthy();
  });

  it("says the link was copied only when it was", async () => {
    await setup();
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn().mockRejectedValue(new Error("denied")) } });
    fireEvent.click(await screen.findByRole("button", { name: "Copy link" }));
    expect(await screen.findByText(/Couldn't copy the link/)).toBeTruthy();
    expect(screen.queryByText("Link copied")).toBeNull();
  });
});
