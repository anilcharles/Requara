// Query parameters: what is in the URL and what is in the Params table are sent together, once.
import { addRow, expect, newRequest, openApp, send, TARGET, test } from "./support/app";

test("a parameter that is in the URL and in Params with the same value is sent once", async ({ page, target }) => {
  // #57: it used to be sent twice.
  await openApp(page);
  await newRequest(page, { name: "Search users", url: `${TARGET}/v1/users?page=1&role=admin` });
  await addRow(page, "page", "1");
  await addRow(page, "role", "admin");
  await send(page);

  const sent = target.last.url.searchParams;
  expect(sent.getAll("page")).toEqual(["1"]);
  expect(sent.getAll("role")).toEqual(["admin"]);
});

test("a key repeated with different values is sent with both", async ({ page, target }) => {
  await openApp(page);
  await newRequest(page, { name: "Tagged users", url: `${TARGET}/v1/users?tag=a` });
  await addRow(page, "tag", "b");
  await send(page);

  expect(target.last.url.searchParams.getAll("tag").sort()).toEqual(["a", "b"]);
});

test("a parameter that is switched off is not sent", async ({ page, target }) => {
  await openApp(page);
  await newRequest(page, { name: "Paged users", url: `${TARGET}/v1/users` });
  await addRow(page, "limit", "20");
  await addRow(page, "cursor", "c_20");
  await page.getByRole("checkbox", { name: "Send cursor" }).uncheck();
  await send(page);

  expect(target.last.url.search).toBe("?limit=20");
});
