import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type Collection } from "../api";
import { App } from "../ui/kit";
import { downloadCollection, ImportModal, NewCollectionModal, runOrder, useDeleteCollection, useNewRequest } from "./CollectionActions";

// Signed in to a team workspace; `answer` is the server.
type Call = { method: string; path: string; body: any };
async function server(answer: (c: Call) => Response | Promise<Response>) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit = {}) => {
    if (url === "/api/me") return Response.json({ id: "u1", workspaceId: "w1", prefs: {} });
    const c = { method: init.method ?? "GET", path: String(url), body: init.body ? JSON.parse(String(init.body)) : undefined };
    calls.push(c);
    return answer(c);
  });
  await api("/api/me");
  return calls;
}
const show = (el: React.ReactNode) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <App>{el}</App>
      </MemoryRouter>
    </QueryClientProvider>,
  );
const orders: Collection = { id: "c1", kind: "collection", name: "Orders", version: "", status: "", folders: [] };
const refuse = (error: string, status = 403) => () => Response.json({ error }, { status });

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("runs HTTP requests in sidebar order", () => {
  const r = (id: string, method = "GET") => ({ id, name: id, method, operationKey: "" });
  expect(runOrder({ ...orders, folders: [{ name: "b", requests: [r("1"), r("2", "WS")] }, { name: "a", requests: [r("3")] }] }).map((x) => x.id)).toEqual(["1", "3"]);
});

describe("new collection", () => {
  it("is made once, however often Enter is pressed", async () => {
    let done = (_: Response) => {};
    const calls = await server(() => new Promise<Response>((r) => (done = r)));
    const onCreated = vi.fn();
    show(<NewCollectionModal open onClose={() => {}} onCreated={onCreated} />);
    const name = screen.getByPlaceholderText("Orders");
    fireEvent.change(name, { target: { value: "Invoices" } });
    fireEvent.keyDown(name, { key: "Enter" });
    await waitFor(() => expect(calls).toHaveLength(1));
    fireEvent.keyDown(name, { key: "Enter" });
    await act(async () => done(Response.json({ id: "new" }, { status: 201 })));
    await waitFor(() => expect(onCreated).toHaveBeenCalledWith("new"));
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(1);
  });
});

describe("a refused action says so", () => {
  function Act({ what }: { what: "delete" | "request" }) {
    const del = useDeleteCollection();
    const add = useNewRequest();
    return <button onClick={() => (what === "delete" ? del(orders) : add.mutate({ collectionId: "c1" }))}>go</button>;
  }
  it("deleting a collection", async () => {
    await server(refuse("Viewers can't delete"));
    show(<Act what="delete" />);
    fireEvent.click(screen.getByText("go"));
    fireEvent.click(await screen.findByRole("button", { name: "Delete" }));
    expect(await screen.findByText("Viewers can't delete")).toBeTruthy();
  });
  it("adding a request", async () => {
    await server(refuse("Viewers can't add"));
    show(<Act what="request" />);
    fireEvent.click(screen.getByText("go"));
    expect(await screen.findByText("Viewers can't add")).toBeTruthy();
  });
  it("exporting a collection", async () => {
    await server(refuse("Can't export that", 404));
    show(<button onClick={() => downloadCollection("c1")}>go</button>);
    fireEvent.click(screen.getByText("go"));
    expect(await screen.findByText("Can't export that")).toBeTruthy();
  });
});

it("names the status when an export fails without a message", async () => {
  await server(() => new Response("<html>Bad gateway</html>", { status: 502 }));
  show(<div />);
  await act(() => downloadCollection("c1"));
  expect(await screen.findByText("The server answered 502")).toBeTruthy();
});

it("exports under the server's file name", async () => {
  const calls = await server(() => new Response("zip", { headers: { "Content-Disposition": 'attachment; filename="orders.zip"' } }));
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:x", revokeObjectURL: () => {} }));
  let name = "";
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    name = this.download;
  });
  await downloadCollection("c1", "files");
  expect(calls[0].path).toBe("/api/collections/c1/export?format=files");
  expect(name).toBe("orders.zip");
});

it("says what an export leaves out", async () => {
  const left = "Left out: the settings of 1 request.";
  await server(() => new Response("{}", { headers: { "X-Requara-Left-Out": left } }));
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:x", revokeObjectURL: () => {} }));
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  show(<div />);
  await act(() => downloadCollection("c1"));
  expect(await screen.findByText(left)).toBeTruthy();
});

describe("import", () => {
  const zip = () => {
    const f = new File(["PK"], "old.zip");
    fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [f] } });
    return screen.findByText("old.zip");
  };
  const button = () => screen.getByRole("button", { name: "Import" }) as HTMLButtonElement;

  it("sends what was pasted after a zip was chosen", async () => {
    const calls = await server(() => Response.json({ id: "c9", name: "Pasted", requests: 1 }));
    show(<ImportModal open onClose={() => {}} />);
    await zip();
    fireEvent.change(screen.getByPlaceholderText("…or paste the collection’s JSON or YAML"), { target: { value: "{}" } });
    fireEvent.click(button());
    await waitFor(() => expect(calls.some((c) => c.method === "POST")).toBe(true));
    expect(calls.find((c) => c.method === "POST")!.body).toEqual({ format: "postman", data: "{}" });
  });

  it("doesn't offer to import an empty cURL command because a zip was chosen", async () => {
    await server(() => Response.json({}));
    show(<ImportModal open onClose={() => {}} />);
    await zip();
    fireEvent.click(screen.getByRole("tab", { name: "cURL command" }));
    expect(button().disabled).toBe(true);
  });

  it("lists what an import left out", async () => {
    await server(() => Response.json({ id: "c9", name: "Shop", requests: 2, environments: 1, leftOut: ["gRPC requests: Watch"] }));
    show(<ImportModal open onClose={() => {}} />);
    fireEvent.change(screen.getByPlaceholderText("…or paste the collection’s JSON or YAML"), { target: { value: "{}" } });
    fireEvent.click(button());
    await screen.findByText("gRPC requests: Watch");
    expect(screen.getByText("Imported Shop with 2 requests and 1 environment")).toBeTruthy();
    // The dialog is shared by the app: closed here, or the next test would find it.
    fireEvent.click(screen.getByRole("button", { name: "OK" }));
  });

  it("shows why an import failed, until the dialog is closed", async () => {
    await server(refuse("That isn't a Postman collection", 400));
    const onClose = vi.fn();
    show(<ImportModal open onClose={onClose} />);
    fireEvent.change(screen.getByPlaceholderText("…or paste the collection’s JSON or YAML"), { target: { value: "x" } });
    fireEvent.click(button());
    await screen.findByText("That isn't a Postman collection");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(screen.queryByText("That isn't a Postman collection")).toBeNull();
  });
});
