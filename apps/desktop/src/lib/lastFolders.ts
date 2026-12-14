/**
 * The folders each saved server was last left in, so reconnecting picks up where the user stopped.
 * Connections without a saved server share the last local folder used anywhere.
 */
export interface Folders {
  local?: string;
  remote?: string;
}

interface Stored {
  /** The last local folder of any connection. */
  local?: string;
  servers: Record<string, Folders>;
}

const STORAGE_KEY = "transferry.lastFolders";

function read(): Stored {
  try {
    const stored = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    if (typeof stored === "object" && stored !== null && typeof stored.servers === "object") return stored;
  } catch {}
  return { servers: {} };
}

function write(stored: Stored) {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(stored));
}

/** Where to open a new connection. A saved server without its own local folder yet gets the global one. */
export function lastFolders(serverId: string | null): Folders {
  const stored = read();
  const server = serverId === null ? undefined : stored.servers[serverId];
  return { local: server?.local ?? stored.local, remote: server?.remote };
}

export function rememberLocalFolder(serverId: string | null, path: string) {
  const stored = read();
  stored.local = path;
  if (serverId !== null) stored.servers[serverId] = { ...stored.servers[serverId], local: path };
  write(stored);
}

export function rememberRemoteFolder(serverId: string, path: string) {
  const stored = read();
  stored.servers[serverId] = { ...stored.servers[serverId], remote: path };
  write(stored);
}

export function forgetServerFolders(serverId: string) {
  const stored = read();
  delete stored.servers[serverId];
  write(stored);
}
