import { expect, test } from "./app";
import { fail } from "./fileTree";

test.use({ windowLabel: "settings", viewport: { width: 640, height: 480 } });

test.beforeEach(({ app }) => app.open());

test("saves every change at once", async ({ backend, page }) => {
  await page.getByRole("button", { name: "Transfers" }).click();
  await page.getByLabel("Upload limit").fill("500");
  await expect.poll(() => backend.settings.uploadLimit).toBe(500);

  await page.getByRole("button", { name: "Appearance" }).click();
  await page.getByRole("radio", { name: "Dark" }).click();
  await expect(page.getByRole("radio", { name: "Dark" })).toBeChecked();
  expect(backend.settings).toMatchObject({ theme: "dark", uploadLimit: 500 });
});

test("ignores numbers out of range", async ({ backend, page }) => {
  await page.getByRole("button", { name: "Transfers" }).click();
  const field = page.getByLabel("Simultaneous transfers");
  await field.fill("50");
  await field.blur();

  await expect(field).toHaveValue("3");
  expect(backend.callsOf("update_settings")).toEqual([]);
});

test("goes back to the saved value when saving fails", async ({ backend, page }) => {
  backend.failures.set("update_settings", fail("other", "settings.json is read-only"));
  await page.getByRole("button", { name: "Appearance" }).click();
  await page.getByRole("radio", { name: "Dark" }).click();

  await expect(page.getByRole("alert")).toHaveText("settings.json is read-only");
  await expect(page.getByRole("radio", { name: "System" })).toBeChecked();
});
