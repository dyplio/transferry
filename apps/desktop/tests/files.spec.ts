import { expect, test } from "./app";
import { fail } from "./fileTree";

test.beforeEach(({ app }) => app.connect());

test("lists folders first and sorts names with numbers the way people do", async ({ app, page }) => {
  await expect(app.remote.files).toHaveText([/^backups/, /^website/, /^notes\.txt/, /^photo 2\.jpg/, /^photo 10\.jpg/]);
  await expect(app.remote.file("photo 2.jpg")).toHaveText(/2\.4 MB.*Mar 4, 2024.*-rw-r--r--/);

  await page.getByRole("button", { name: "Sort by Size" }).click();
  await expect(app.remote.files).toHaveText([/^backups/, /^website/, /^photo 10\.jpg/, /^photo 2\.jpg/, /^notes\.txt/]);
});

test("opens folders and goes back and forward", async ({ app, page }) => {
  await app.remote.file("website").dblclick();
  await expect(app.remote.files).toHaveText([/^css/, /^index\.html/]);
  await expect(page.getByRole("navigation", { name: "Path" })).toHaveText("Web server/home/ada/website");

  await page.getByRole("button", { name: "Back" }).click();
  await expect(app.remote.file("notes.txt")).toBeVisible();
  await page.getByRole("button", { name: "Forward" }).click();
  await expect(app.remote.file("index.html")).toBeVisible();

  await page.getByRole("navigation", { name: "Path" }).getByRole("button", { name: "home" }).click();
  await expect(app.remote.files).toHaveText([/^ada/]);
});

test("filters the files shown", async ({ app, page }) => {
  await page.getByLabel("Filter files").fill("PHOTO");
  await expect(app.remote.files).toHaveCount(2);
  await expect(app.remote.root).toContainText("2 of 5 items");

  await page.getByLabel("Filter files").fill("nothing like this");
  await expect(app.remote.root).toContainText("No files match the filter.");
});

test("selects ranges and single files", async ({ app }) => {
  await app.remote.file("notes.txt").click();
  await app.remote.file("photo 10.jpg").click({ modifiers: ["Shift"] });
  await expect(app.remote.root).toContainText("3 of 5 selected");

  await app.remote.file("photo 2.jpg").click({ modifiers: ["Meta"] });
  await expect(app.remote.root).toContainText("2 of 5 selected");
  await expect(app.remote.file("photo 2.jpg")).toHaveAttribute("aria-selected", "false");
});

test("creates a folder and selects it", async ({ app, backend, page }) => {
  await page.getByRole("button", { name: "New folder" }).click();
  const dialog = page.getByRole("dialog", { name: "New Folder" });
  await dialog.getByLabel("Name").fill("backups");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("/home/ada/backups already exists");

  await dialog.getByLabel("Name").fill("releases");
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  await expect(app.remote.file("releases")).toHaveAttribute("aria-selected", "true");
  expect(backend.remote.has("/home/ada/releases")).toBe(true);
});

test("renames with F2, keeping the extension out of the selection", async ({ app, backend, page }) => {
  await app.remote.file("notes.txt").click();
  await page.keyboard.press("F2");
  await expect(page.getByRole("dialog", { name: "Rename “notes.txt”" })).toBeVisible();
  await page.keyboard.type("todo");
  await page.keyboard.press("Enter");

  await expect(app.remote.file("todo.txt")).toHaveAttribute("aria-selected", "true");
  expect(backend.callsOf("rename_remote")).toMatchObject([{ path: "/home/ada/notes.txt", newName: "todo.txt" }]);
});

test("deletes on the server only after a confirmation, and Enter does not confirm", async ({ app, backend, page }) => {
  const dialog = page.getByRole("alertdialog", { name: "Delete “website”?" });
  await app.remote.file("website").click();
  await page.keyboard.press("Meta+Backspace");
  await expect(dialog).toContainText("Folders are deleted with everything inside them.");
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  expect(backend.callsOf("delete_remote")).toEqual([]);

  await app.remote.file("website").click({ button: "right" });
  await app.menuItem("Delete…").click();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(app.remote.file("website")).toHaveCount(0);
  expect(backend.remote.has("/home/ada/website/index.html")).toBe(false);
});

test("shows why something failed until it is dismissed", async ({ app, backend, page }) => {
  backend.failures.set("delete_remote", fail("permission_denied", "Permission denied: /home/ada/notes.txt"));
  await app.remote.file("notes.txt").click();
  await page.keyboard.press("Meta+Backspace");
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();

  await expect(page.getByRole("alert")).toContainText("Permission denied: /home/ada/notes.txt");
  await page.getByRole("button", { name: "Dismiss" }).click();
  await expect(page.getByRole("alert")).toBeHidden();
  await expect(app.remote.file("notes.txt")).toBeVisible();
});

test("moves files by dragging them onto a folder", async ({ app, backend }) => {
  await app.remote.file("notes.txt").dragTo(app.remote.file("backups"));

  await expect(app.remote.file("notes.txt")).toHaveCount(0);
  expect(backend.remote.names("/home/ada/backups")).toEqual(["monday.tar.gz", "notes.txt"]);
});

test("moves local files to the Trash without asking, but asks before deleting them for good", async ({
  app,
  backend,
  page,
}) => {
  await app.showLocal();
  await app.local.file("invoice.pdf").click({ button: "right" });
  await app.menuItem("Move to Trash").click();
  await expect(app.local.file("invoice.pdf")).toHaveCount(0);
  expect(backend.callsOf("trash_local")).toEqual([{ paths: ["/Users/ada/invoice.pdf"] }]);

  await app.local.file("notes.txt").click();
  await page.keyboard.press("Alt+Meta+Backspace");
  const dialog = page.getByRole("alertdialog", { name: "Delete “notes.txt” immediately?" });
  await expect(dialog).toBeVisible();
  expect(backend.callsOf("delete_local")).toEqual([]);
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(app.local.file("notes.txt")).toHaveCount(0);
});
