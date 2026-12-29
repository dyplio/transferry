import { defineConfig, devices } from "@playwright/test";

const port = 1430;
const inCi = Boolean(process.env.CI);

export default defineConfig({
  testDir: "tests",
  fullyParallel: true,
  forbidOnly: inCi,
  reporter: inCi ? [["github"], ["list"], ["html", { open: "never" }]] : "list",
  use: {
    ...devices["Desktop Chrome"],
    baseURL: `http://localhost:${port}`,
    // The app picks shortcuts and wording by user agent, and macOS comes first.
    userAgent: devices["Desktop Safari"].userAgent,
    // The size the main window opens with, see tauri.conf.json.
    viewport: { width: 1100, height: 720 },
    locale: "en-US",
    timezoneId: "UTC",
    trace: "retain-on-failure",
    // For machines that cannot download Playwright's own browser.
    launchOptions: { executablePath: process.env.TRANSFERRY_TEST_CHROMIUM },
  },
  webServer: {
    command: `npx vite --port ${port}`,
    url: `http://localhost:${port}`,
  },
});
