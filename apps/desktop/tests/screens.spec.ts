import { type App, expect, test } from "./app";

// Pictures of the main screens to look at, in `test-results/screens/`. They are not compared with older ones: the
// design still changes often, and fonts differ between systems.
test.use({ deviceScaleFactor: 2 });

for (const colorScheme of ["light", "dark"] as const) {
  test.describe(colorScheme, () => {
    test.use({ colorScheme });

    const capture = ({ page }: App, name: string) =>
      page.screenshot({ path: `test-results/screens/${name}-${colorScheme}.png`, animations: "disabled" });

    test("server manager", async ({ app, page }) => {
      await app.open();
      await expect(page.getByRole("heading", { name: "Web server" })).toBeVisible();
      await capture(app, "server-manager");
    });

    test("main window", async ({ app, backend, page }) => {
      backend.activity = [
        {
          id: 1,
          time: Date.UTC(2024, 2, 4, 9, 30),
          level: "success",
          connection: "ada@web.example.com",
          message: "Connected",
        },
        {
          id: 2,
          time: Date.UTC(2024, 2, 4, 9, 31),
          level: "error",
          message: "Permission denied",
          detail: "/etc/shadow",
        },
      ];
      await app.connect();
      await app.showLocal();
      await page.getByRole("button", { name: "Show activity" }).click();
      await app.remote.file("photo 2.jpg").dblclick();
      await app.remote.file("photo 10.jpg").dblclick();
      await expect(app.transfer("photo 10.jpg")).toBeVisible();
      await backend.finishTransfer("photo 2.jpg");
      await backend.updateTransfer("photo 10.jpg", { type: "progress", transferred: 1_300_000, total: 3_100_000 });
      await expect(app.transfer("photo 10.jpg")).toContainText("1.3 MB");
      await capture(app, "main-window");
    });

    test("context menu and dialog", async ({ app, page }) => {
      await app.connect();
      await app.remote.file("website").click({ button: "right" });
      await capture(app, "context-menu");
      await app.menuItem("Delete…").click();
      await expect(page.getByRole("alertdialog")).toBeVisible();
      await capture(app, "delete-dialog");
    });

    test.describe("settings", () => {
      test.use({ windowLabel: "settings", viewport: { width: 640, height: 480 } });

      test("settings window", async ({ app, page }) => {
        await app.open();
        for (const tab of ["General", "Transfers", "Connections", "Appearance"]) {
          await page.getByRole("button", { name: tab }).click();
          await capture(app, `settings-${tab.toLowerCase()}`);
        }
      });
    });
  });
}
