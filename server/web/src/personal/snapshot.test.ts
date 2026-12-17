import { expect, it } from "vitest";
import { handle, snapshot } from "./backend";

const send = async (method: string, path: string, body?: unknown) => {
  const r = await handle(method, path, body);
  expect(r.status).toBeLessThan(300);
  return r.data as any;
};

it("gives each collection with its settings and requests in order, and only loose requests as scratch", async () => {
  const { id } = await send("POST", "/api/collections", { name: "Orders" });
  await send("PUT", `/api/collections/${id}/settings`, { name: "Orders", description: "d", variables: [{ key: "v", value: "1", enabled: true }], auth: { type: "bearer", token: "t" }, preScript: "// pre", postScript: "// post" });
  await send("POST", "/api/requests", { name: "First", method: "GET", collectionId: id, folder: "" });
  await send("POST", "/api/requests", { name: "Live", method: "GET", kind: "websocket", collectionId: id, folder: "" });
  const s = await snapshot();
  expect(s.collections).toHaveLength(1);
  expect(s.collections[0]).toMatchObject({ id, name: "Orders", description: "d", variables: [{ key: "v", value: "1" }], auth: { type: "bearer", token: "t" }, preScript: "// pre", postScript: "// post" });
  expect(s.collections[0].requests.map((r) => r.name)).toEqual(["First", "Live"]);
  expect(s.scratch.map((r) => r.name)).toEqual(["Example request"]);
});
