import { expect, test } from "./app";

test("opens a folder in a new tab and keeps the tabs apart", async ({ app, backend, page }) => {
  await app.connect();
  await app.remote.file("website").click({ button: "right" });
  await app.menuItem("Open in New Tab").click();

  await expect(page.getByRole("tab")).toHaveText(["ada", "website"]);
  await expect(app.remote.file("index.html")).toBeVisible();
  await page.getByRole("tab", { name: "ada" }).click();
  await expect(app.remote.file("notes.txt")).toBeVisible();
  // Both tabs share one connection, so nobody has to sign in again.
  expect(backend.callsOf("connect")).toHaveLength(1);

  await page.getByRole("button", { name: "Close tab ada" }).click();
  await expect(page.getByRole("tab")).toHaveCount(0);
  await expect(app.remote.file("index.html")).toBeVisible();
  expect(backend.openSessions).toHaveLength(1);
});

test("asks before the last tab stops a running transfer", async ({ app, backend, page }) => {
  await app.connect();
  await app.remote.file("photo 2.jpg").dblclick();
  await expect(app.transfer("photo 2.jpg")).toBeVisible();
  // ⌘W arrives from the menu bar on macOS.
  await backend.emit("menu", "close-tab");

  const dialog = page.getByRole("alertdialog", { name: "Disconnect from “Web server”?" });
  await expect(dialog).toContainText("1 transfer would stop");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  expect(backend.openSessions).toHaveLength(1);

  await backend.emit("menu", "close-tab");
  await dialog.getByRole("button", { name: "Disconnect" }).click();
  await expect(page.getByRole("heading", { name: "Servers" })).toBeVisible();
  expect(backend.openSessions).toEqual([]);
});

test("connects to a second server from the sidebar", async ({ app, backend, page }) => {
  backend.servers = [
    ...backend.servers,
    { id: "nas", name: "Storage", host: "nas.example.com", port: 22, username: "ada", auth: "password" },
  ];
  backend.knownHosts.set("nas.example.com", backend.fingerprint);
  await app.connect();
  await page.getByRole("button", { name: "Storage", exact: true }).dblclick();

  // No password is saved for it, so the popover asks.
  await page.getByRole("textbox", { name: "Password" }).fill("correct horse");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Storage", level: 1 })).toBeVisible();

  await page
    .getByRole("navigation", { name: "Open connections" })
    .getByRole("button", { name: /^Web server/ })
    .click();
  await expect(page.getByRole("heading", { name: "Web server", level: 1 })).toBeVisible();
});

test.describe("on Windows", () => {
  test.use({
    userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/140.0.0.0 Safari/537.36",
  });

  test("uses Ctrl for shortcuts", async ({ app, page }) => {
    await app.connect();
    await page.keyboard.press("Control+l");
    await expect(app.local.file("invoice.pdf")).toBeVisible();
    await expect(page.getByRole("button", { name: "Hide local files (Ctrl+L)" })).toBeVisible();

    await app.remote.file("notes.txt").click();
    await page.keyboard.press("Delete");
    await expect(page.getByRole("alertdialog", { name: "Delete “notes.txt”?" })).toBeVisible();
  });
});
