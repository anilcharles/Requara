// Sharing: a workspace's owner invites a second person, who then sees its collections.
import { addRequest, expect, inSidebar, newCollection, newWorkspace, openCollections, signedInAs, signIn, switchWorkspace, test, unique, USERS } from "./support";

test("a collection in a shared workspace is visible to the person it was shared with", async ({ page, browser }) => {
  await signIn(page, "alex");
  const workspace = await newWorkspace(page, "E2E sharing");
  const collection = unique("Shared");
  await newCollection(page, collection);
  await addRequest(page, collection, { name: "Shared request", url: `${new URL(page.url()).origin}/api/version` });

  await page.getByRole("button", { name: "Share", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: `Share ${workspace}` });
  await dialog.getByPlaceholder("Add people by email").fill(USERS.priya.email);
  await dialog.getByRole("button", { name: "Invite", exact: true }).click();
  await expect(dialog.getByText(USERS.priya.email).first()).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();

  // The second person, in their own browser session.
  const other = await signedInAs(browser, "priya");
  try {
    await switchWorkspace(other.page, workspace);
    await openCollections(other.page);
    await expect(inSidebar(other.page, collection)).toBeVisible();
    await inSidebar(other.page, "Shared request").click();
    await expect(other.page.getByRole("textbox", { name: "Request name" })).toHaveValue("Shared request");
    // They were invited as "Can edit", and it is listed for both.
    await other.page.getByRole("button", { name: "Share", exact: true }).click();
    const theirs = other.page.getByRole("dialog", { name: `Share ${workspace}` });
    await expect(theirs.getByText(USERS.alex.email)).toBeVisible();
    await expect(theirs.getByText(USERS.priya.email)).toBeVisible();
  } finally {
    await other.context.close();
  }
});

test("someone who was not invited does not see the workspace", async ({ page, browser }) => {
  await signIn(page, "alex");
  const workspace = await newWorkspace(page, "E2E private");

  const other = await signedInAs(browser, "priya");
  try {
    await other.page.getByRole("button", { name: "Workspace", exact: true }).click();
    await expect(other.page.getByRole("menuitem", { name: "My workspace" })).toBeVisible();
    await expect(other.page.getByRole("menuitem", { name: workspace })).toHaveCount(0);
  } finally {
    await other.context.close();
  }
});
