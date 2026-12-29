import { test as base, expect, type Page } from "@playwright/test";
import { FakeBackend } from "./backend";

export { expect };

interface Fixtures {
  /** The Tauri window the page plays. */
  windowLabel: "main" | "settings";
  backend: FakeBackend;
  app: App;
}

export const test = base.extend<Fixtures>({
  windowLabel: ["main", { option: true }],
  backend: async ({ page, windowLabel }, use) => {
    const problems: string[] = [];
    page.on("pageerror", (error) => problems.push(error.message));
    page.on("console", (message) => {
      // Browsers ask for a favicon, which an app in a webview does not have.
      const favicon = message.location().url.endsWith("/favicon.ico");
      if (message.type() === "error" && !favicon) problems.push(message.text());
    });
    const backend = await FakeBackend.install(page, windowLabel);
    await use(backend);
    expect(problems, "errors in the page").toEqual([]);
    expect(backend.unknown, "commands the fake backend does not answer").toEqual([]);
  },
  // Depends on the backend, so the page never loads without it.
  app: async ({ page, backend: _ }, use) => use(new App(page)),
});

/** The parts of the main window most tests need. */
export class App {
  constructor(readonly page: Page) {}

  /** The files on the server. */
  get remote() {
    return this.pane("remote");
  }

  /** The files on this computer, shown with ⌘L. */
  get local() {
    return this.pane("local");
  }

  get transfers() {
    return this.page.getByRole("region", { name: "Transfers" });
  }

  transfer(name: string) {
    return this.transfers.getByRole("listitem").filter({ hasText: name });
  }

  menuItem(name: string) {
    return this.page.getByRole("menuitem", { name });
  }

  async open() {
    await this.page.goto("/");
  }

  /** Opens the app and connects to the saved server. */
  async connect() {
    await this.open();
    await this.page.getByRole("button", { name: "Web server" }).dblclick();
    await expect(this.remote.file("notes.txt")).toBeVisible();
  }

  async showLocal() {
    await this.page.getByRole("button", { name: "Show local files" }).click();
    await expect(this.local.file("invoice.pdf")).toBeVisible();
  }

  private pane(id: "local" | "remote") {
    // Every tab keeps its panes mounted; only the shown one counts.
    const root = this.page.locator(`[data-pane=${id}]`).filter({ visible: true });
    return {
      root,
      files: root.getByRole("option"),
      file: (name: string) => root.getByRole("option", { name }),
    };
  }
}
