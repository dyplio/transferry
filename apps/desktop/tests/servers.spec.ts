import { expect, test } from "./app";
import { CommandFailure } from "./fileTree";

test("connects to a saved server with the password from the keychain", async ({ app, backend, page }) => {
  await app.connect();

  await expect(page.getByRole("heading", { name: "Web server" })).toBeVisible();
  expect(backend.callsOf("connect")).toEqual([
    { request: { host: "web.example.com", port: 22, username: "ada", serverId: "web", auth: "password" } },
  ]);
});

test("saves a new server only once connecting worked", async ({ app, backend, page }) => {
  backend.servers = [];
  backend.knownHosts.set("files.example.com", backend.fingerprint);
  await app.open();
  await page.getByLabel("Host").fill("files.example.com");
  await page.getByLabel("Username").fill("grace");
  await page.getByRole("textbox", { name: "Password" }).fill("wrong");
  await page.getByRole("button", { name: "Connect" }).click();

  await expect(page.getByRole("alert")).toHaveText("The server rejected the username or password.");
  expect(backend.servers).toEqual([]);

  await page.getByRole("textbox", { name: "Password" }).fill("correct horse");
  await page.getByRole("button", { name: "Connect" }).click();

  await expect(app.remote.file("notes.txt")).toBeVisible();
  expect(backend.servers).toMatchObject([{ host: "files.example.com", port: 22, username: "grace" }]);
  // Saving the password is opt-in.
  expect(backend.servers[0].passwordSaved).toBeFalsy();
  expect(backend.callsOf("save_secret")).toEqual([]);
});

test("puts the password in the keychain when asked to, never in the server list", async ({ app, backend, page }) => {
  backend.servers = [];
  backend.knownHosts.set("files.example.com", backend.fingerprint);
  await app.open();
  await page.getByLabel("Host").fill("files.example.com");
  await page.getByLabel("Username").fill("grace");
  await page.getByRole("textbox", { name: "Password" }).fill("correct horse");
  await page.getByLabel("Save password in Keychain").check();
  await page.getByRole("button", { name: "Connect" }).click();

  await expect(app.remote.file("notes.txt")).toBeVisible();
  const [server] = backend.servers;
  expect(server.passwordSaved).toBe(true);
  expect(backend.keychain.get(`${server.id}/password`)).toBe("correct horse");
  expect(JSON.stringify(backend.callsOf("save_servers"))).not.toContain("correct horse");
});

test("asks before trusting an unknown host key", async ({ app, backend, page }) => {
  backend.knownHosts.clear();
  await app.open();
  await page.getByRole("button", { name: "Web server" }).dblclick();

  await expect(page.getByRole("heading", { name: "First connection to this server" })).toBeVisible();
  await expect(page.getByText("SHA256:server-key")).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  expect(backend.openSessions).toEqual([]);
  expect(backend.knownHosts.size).toBe(0);

  await page.getByRole("button", { name: "Connect" }).click();
  await page.getByRole("button", { name: "Trust and connect" }).click();

  await expect(app.remote.file("notes.txt")).toBeVisible();
  expect(backend.callsOf("connect").at(-1)).toMatchObject({ request: { trustedFingerprint: "SHA256:server-key" } });
});

test("warns about a changed host key, and Enter does not accept it", async ({ app, backend, page }) => {
  backend.knownHosts.set("web.example.com", "SHA256:old-key");
  await app.open();
  await page.getByRole("button", { name: "Web server" }).dblclick();

  const warning = page.getByRole("heading", { name: "The server's identity has changed" });
  await expect(page.getByText("The server's identity has changed")).toBeVisible();
  await expect(page.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(warning).toBeHidden();
  expect(backend.openSessions).toEqual([]);
  expect(backend.knownHosts.get("web.example.com")).toBe("SHA256:old-key");

  await page.getByRole("button", { name: "Connect" }).click();
  await page.getByRole("button", { name: "Replace key and connect" }).click();

  await expect(app.remote.file("notes.txt")).toBeVisible();
  expect(backend.callsOf("connect").at(-1)).toMatchObject({ request: { replaceFingerprint: "SHA256:server-key" } });
});

test("offers the hosts of ~/.ssh/config as new servers", async ({ app, backend, page }) => {
  backend.sshHosts = [
    {
      alias: "staging",
      hostName: "staging.example.com",
      user: "deploy",
      port: 2222,
      identityFile: "~/.ssh/id_ed25519",
      identityAgent: null,
    },
  ];
  await app.open();
  await page.getByRole("button", { name: "staging" }).click();

  await expect(page.getByLabel("Host")).toHaveValue("staging.example.com");
  await expect(page.getByLabel("Port")).toHaveValue("2222");
  await expect(page.getByLabel("Username")).toHaveValue("deploy");
  await expect(page.getByRole("textbox", { name: "Key file" })).toHaveValue("~/.ssh/id_ed25519");
});

test("removes a saved server with its password after a confirmation", async ({ app, backend, page }) => {
  await app.open();
  await page.getByRole("button", { name: "Remove" }).click();
  await page.getByRole("button", { name: "Remove “Web server”" }).click();

  await expect(page.getByRole("heading", { name: "New server" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Web server" })).toHaveCount(0);
  expect(backend.servers).toEqual([]);
  expect(backend.keychain.size).toBe(0);
});

test("says so when the server list cannot be read", async ({ app, backend, page }) => {
  backend.failures.set("list_servers", new CommandFailure({ kind: "other", message: "servers.json is damaged" }));
  await app.open();

  await expect(page.getByRole("alert")).toHaveText("servers.json is damaged");
});
