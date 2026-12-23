import { expect, test } from "./app";
import { fail } from "./fileTree";

test.beforeEach(({ app }) => app.connect());

test("downloads to the download folder and shows the progress", async ({ app, backend, page }) => {
  await app.remote.file("photo 2.jpg").click();
  await page.getByRole("button", { name: "Download", exact: true }).click();
  const transfer = app.transfer("photo 2.jpg");
  await expect(transfer).toContainText("0 B of 2.4 MB");
  expect(backend.callsOf("download")).toMatchObject([
    { remoteFiles: [{ path: "/home/ada/photo 2.jpg", size: 2_400_000 }], localDir: null, onConflict: "keepBoth" },
  ]);

  await backend.updateTransfer("photo 2.jpg", { type: "progress", transferred: 1_200_000, total: 2_400_000 });
  await expect(transfer).toContainText("1.2 MB of 2.4 MB");
  await backend.finishTransfer("photo 2.jpg");
  await expect(transfer).toContainText("2.4 MB · Downloaded");
  await expect(app.transfers).toContainText("All done");
});

test("uploads chosen files and shows them once they arrived", async ({ app, backend, page }) => {
  backend.pickedFiles = ["/Users/ada/invoice.pdf"];
  await page.getByRole("button", { name: "Upload", exact: true }).click();
  await expect(app.transfer("invoice.pdf")).toBeVisible();
  await expect(app.remote.file("invoice.pdf")).toHaveCount(0);

  await backend.finishTransfer("invoice.pdf");
  await expect(app.remote.file("invoice.pdf")).toBeVisible();
});

test("downloads by dragging to the local side", async ({ app, backend }) => {
  await app.showLocal();
  await app.remote.file("photo 2.jpg").dragTo(app.local.root);
  await expect(app.transfer("photo 2.jpg")).toBeVisible();
  expect(backend.callsOf("download")).toMatchObject([{ localDir: "/Users/ada", onConflict: "overwrite" }]);

  await backend.finishTransfer("photo 2.jpg");
  await expect(app.local.file("photo 2.jpg")).toBeVisible();
});

test("asks before replacing an existing file", async ({ app, backend, page }) => {
  await app.showLocal();
  await app.local.file("notes.txt").click();
  const upload = page.getByRole("button", { name: "Upload selection" });
  const dialog = page.getByRole("alertdialog", { name: "Replace “notes.txt”?" });

  await upload.click();
  await expect(dialog).toContainText("/home/ada");
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  expect(backend.callsOf("upload")).toEqual([]);

  // Enter takes the choice that loses nothing.
  await upload.click();
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(app.transfer("notes.txt")).toContainText("Skipped, it already exists");

  await upload.click();
  await dialog.getByRole("button", { name: "Replace" }).click();
  await expect(app.transfer("notes.txt")).toHaveCount(2);
  expect(backend.callsOf("upload")).toMatchObject([{ onConflict: "skip" }, { onConflict: "overwrite" }]);
});

test("pauses, resumes and cancels a transfer", async ({ app, backend, page }) => {
  await app.remote.file("photo 2.jpg").dblclick();
  const transfer = app.transfer("photo 2.jpg");
  await transfer.getByRole("button", { name: "Pause" }).click();
  await expect(transfer).toContainText("Paused");
  await transfer.getByRole("button", { name: "Resume" }).click();
  await expect(transfer).toContainText("Waiting");
  await transfer.getByRole("button", { name: "Cancel photo 2.jpg" }).click();
  await expect(transfer).toContainText("Cancelled");

  await page.getByRole("button", { name: "Clear finished" }).click();
  await expect(app.transfers).toBeHidden();
  expect(backend.callsOf("cancel_transfer")).toHaveLength(1);
});

test("shows why a transfer failed and retries it", async ({ app, backend }) => {
  await app.remote.file("photo 2.jpg").dblclick();
  const { error } = fail("connection", "The connection was lost");
  await backend.updateTransfer("photo 2.jpg", { type: "failed", error });
  await expect(app.transfer("photo 2.jpg")).toContainText("The connection was lost");
  await expect(app.transfers).toContainText("1 failed");

  await app.transfer("photo 2.jpg").getByRole("button", { name: "Retry" }).click();
  await expect(app.transfer("photo 2.jpg")).toContainText("0 B of 2.4 MB");
  expect(backend.callsOf("retry_transfer")).toMatchObject([
    { transfer: { direction: "download", remote: "/home/ada/photo 2.jpg", size: 2_400_000 } },
  ]);
});
