import { homeDir, join } from "@tauri-apps/api/path";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { type ButtonHTMLAttributes, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, errorMessage, type Settings } from "../lib/api";
import { AppearanceIcon, GearIcon, KeyIcon, TransfersIcon } from "./Icons";
import { fileManager, isMac } from "./layout";

const WIDTH = 640;

const TABS = [
  { id: "general", title: "General", icon: GearIcon },
  { id: "transfers", title: "Transfers", icon: TransfersIcon },
  { id: "connections", title: "Connections", icon: KeyIcon },
  { id: "appearance", title: "Appearance", icon: AppearanceIcon },
] as const;

type Tab = (typeof TABS)[number]["id"];

/** The settings window (⌘, or Ctrl+,). Every change is saved at once; there is nothing to confirm. */
export function SettingsWindow() {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [tab, setTab] = useState<Tab>("general");
  const [error, setError] = useState<string | null>(null);
  const [home, setHome] = useState<string | null>(null);
  // The latest settings, so quick changes in a row build on each other.
  const latest = useRef<Settings | null>(null);
  const content = useRef<HTMLDivElement>(null);
  const title = TABS.find((entry) => entry.id === tab)?.title ?? "Settings";

  useEffect(() => {
    const loaded = (next: Settings) => {
      latest.current = next;
      setSettings(next);
    };
    api
      .getSettings()
      .then(loaded)
      .catch((caught) => setError(errorMessage(caught)));
    const unlisten = api.onSettingsChanged(loaded);
    homeDir()
      .then(setHome)
      .catch(() => setHome(null));
    return () => void unlisten.then((stop) => stop());
  }, []);

  useEffect(() => {
    void getCurrentWindow().setTitle(title);
  }, [title]);

  // Like native settings windows, the window takes the height of the tab it shows.
  useLayoutEffect(() => {
    const element = content.current;
    if (!element) return;
    const resize = () => void getCurrentWindow().setSize(new LogicalSize(WIDTH, Math.ceil(element.offsetHeight)));
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  async function change(patch: Partial<Settings>) {
    if (!latest.current) return;
    const next = { ...latest.current, ...patch };
    latest.current = next;
    setSettings(next);
    try {
      const saved = await api.updateSettings(next);
      latest.current = saved;
      setSettings(saved);
      setError(null);
    } catch (caught) {
      setError(errorMessage(caught));
      api
        .getSettings()
        .then((current) => {
          latest.current = current;
          setSettings(current);
        })
        .catch(() => {});
    }
  }

  const tilde = (path: string) => (home && path.startsWith(home) ? `~${path.slice(home.length)}` : path);

  return (
    <div ref={content} className="text-[13px]">
      <header data-tauri-drag-region className={`border-b border-(--line) pb-2 ${isMac ? "pt-2.5" : "pt-3"}`}>
        {/* Windows and Linux show the title in their own title bar. */}
        {isMac && (
          <h1 data-tauri-drag-region className="mb-1.5 text-center text-[13px] font-semibold">
            {title}
          </h1>
        )}
        <nav aria-label="Settings sections" data-tauri-drag-region className="flex justify-center gap-1">
          {TABS.map(({ id, title: label, icon: TabIcon }) => (
            <button
              key={id}
              type="button"
              aria-pressed={tab === id}
              onClick={() => setTab(id)}
              className={`flex w-21 flex-col items-center gap-0.75 rounded-[9px] pt-1.5 pb-1.25 text-[11px] ${
                tab === id ? "bg-(--accent-soft) text-(--accent)" : "text-(--muted) hover:bg-(--hover)"
              }`}
            >
              <TabIcon size={22} strokeWidth={1.6} />
              {label}
            </button>
          ))}
        </nav>
      </header>

      <div className="flex flex-col gap-4.5 px-5.5 pt-4.5 pb-5.5">
        {error && (
          <p role="alert" className="rounded-[10px] bg-(--hover) px-3 py-2 text-(--danger)">
            {error}
          </p>
        )}
        {settings && tab === "general" && (
          <Group title="Downloads">
            <Row label="Download to" sub="Where downloads go while the local side is hidden.">
              <span className="truncate font-mono text-xs text-(--muted)" title={settings.downloadFolder ?? undefined}>
                {settings.downloadFolder ? tilde(settings.downloadFolder) : "Downloads"}
              </span>
              {settings.downloadFolder && (
                <SmallButton onClick={() => void change({ downloadFolder: null })}>Use Downloads</SmallButton>
              )}
              <SmallButton
                onClick={async () => {
                  const folder = await pickFolder({
                    directory: true,
                    defaultPath: settings.downloadFolder ?? undefined,
                    title: "Download To",
                  });
                  if (typeof folder === "string") void change({ downloadFolder: folder });
                }}
              >
                Choose…
              </SmallButton>
            </Row>
          </Group>
        )}
        {settings && tab === "transfers" && (
          <>
            <Group>
              <Row label="Simultaneous transfers" sub="Per connection. Applies to connections you open afterwards.">
                <NumberField
                  label="Simultaneous transfers"
                  value={settings.concurrentTransfers}
                  min={1}
                  max={10}
                  onChange={(concurrentTransfers) => void change({ concurrentTransfers })}
                />
              </Row>
              <Row
                label="Ask before uploading dropped files"
                sub="Shows the server and folder before files dropped onto the server side are uploaded."
              >
                <Switch
                  label="Ask before uploading dropped files"
                  checked={settings.confirmDroppedUploads}
                  onChange={(confirmDroppedUploads) => void change({ confirmDroppedUploads })}
                />
              </Row>
            </Group>
            <Group
              title="Bandwidth"
              footnote="0 means no limit. A limit holds for all connections together and applies at once, also to running transfers."
            >
              <Row label="Limit downloads to">
                <NumberField
                  label="Download limit"
                  value={settings.downloadLimit}
                  min={0}
                  max={MAX_LIMIT}
                  unit="KB/s"
                  wide
                  onChange={(downloadLimit) => void change({ downloadLimit })}
                />
              </Row>
              <Row label="Limit uploads to">
                <NumberField
                  label="Upload limit"
                  value={settings.uploadLimit}
                  min={0}
                  max={MAX_LIMIT}
                  unit="KB/s"
                  wide
                  onChange={(uploadLimit) => void change({ uploadLimit })}
                />
              </Row>
            </Group>
          </>
        )}
        {settings && tab === "connections" && (
          <>
            <Group
              title="Host keys"
              footnote="Shared with the ssh command. Transferry always asks before it trusts an unknown or changed host key; no setting skips that."
            >
              <Row label="Known hosts">
                <span className="font-mono text-xs text-(--muted)">~/.ssh/known_hosts</span>
                <SmallButton
                  disabled={!home}
                  onClick={async () => {
                    if (!home) return;
                    const knownHosts = await join(home, ".ssh", "known_hosts");
                    // Without the file yet, show the folder it will be in.
                    revealItemInDir(knownHosts)
                      .catch(async () => revealItemInDir(await join(home, ".ssh")))
                      .catch((caught) => setError(errorMessage(caught)));
                  }}
                >
                  Show in {fileManager}
                </SmallButton>
              </Row>
            </Group>
            <Group title="Network">
              <Row label="Keep connections alive every" sub="0 turns it off. Applies the next time you connect.">
                <NumberField
                  label="Keep-alive interval"
                  value={settings.keepAliveSeconds}
                  min={0}
                  max={3600}
                  unit="seconds"
                  onChange={(keepAliveSeconds) => void change({ keepAliveSeconds })}
                />
              </Row>
            </Group>
          </>
        )}
        {settings && tab === "appearance" && (
          <Group>
            <Row label="Appearance" sub={`System follows the setting of ${isMac ? "macOS" : "your system"}.`} alignTop>
              <ThemePicker value={settings.theme} onChange={(theme) => void change({ theme })} />
            </Row>
          </Group>
        )}
      </div>
    </div>
  );
}

function Group({ title, footnote, children }: { title?: string; footnote?: string; children: ReactNode }) {
  return (
    <section>
      {title && <h2 className="mx-1 mb-1.5 text-xs font-semibold text-(--muted)">{title}</h2>}
      <div className="glass divide-y divide-(--line) overflow-hidden rounded-xl">{children}</div>
      {footnote && <p className="mx-1 mt-1.5 text-[11.5px] leading-snug text-(--muted)">{footnote}</p>}
    </section>
  );
}

function Row({
  label,
  sub,
  alignTop,
  children,
}: {
  label: string;
  sub?: string;
  alignTop?: boolean;
  children: ReactNode;
}) {
  return (
    <div className={`flex min-h-11 gap-3.5 px-3.5 py-2 ${alignTop ? "items-start py-3.5" : "items-center"}`}>
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span>{label}</span>
        {sub && <span className="text-[11.5px] leading-snug text-(--muted)">{sub}</span>}
      </div>
      {children}
    </div>
  );
}

function SmallButton({ children, ...props }: ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      className="h-6.5 shrink-0 rounded-[7px] border border-(--line) bg-(--card-bg) px-3 whitespace-nowrap hover:bg-(--hover) disabled:opacity-40"
      {...props}
    >
      {children}
    </button>
  );
}

function Switch({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-label={label}
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className={`relative h-5.5 w-9.5 shrink-0 rounded-full transition-colors ${checked ? "bg-(--accent)" : "bg-(--line)"}`}
    >
      <span
        className={`absolute top-0.5 left-0.5 size-4.5 rounded-full bg-white shadow transition-transform ${
          checked ? "translate-x-4" : ""
        }`}
      />
    </button>
  );
}

/** Saves whole numbers within range as they are typed; anything else springs back when the field is left. */
/** 10 GB/s in KB/s, the most the backend accepts. */
const MAX_LIMIT = 10_000_000;

function NumberField({
  label,
  value,
  min,
  max,
  unit,
  wide,
  onChange,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  unit?: string;
  /** For values with more digits, like bandwidth. */
  wide?: boolean;
  onChange: (value: number) => void;
}) {
  const [draft, setDraft] = useState(String(value));
  useEffect(() => setDraft(String(value)), [value]);

  return (
    <span className="flex shrink-0 items-center gap-1.5 whitespace-nowrap">
      <input
        type="number"
        aria-label={label}
        min={min}
        max={max}
        step={1}
        value={draft}
        onChange={(event) => {
          setDraft(event.target.value);
          const parsed = Number(event.target.value);
          if (event.target.value !== "" && Number.isInteger(parsed) && parsed >= min && parsed <= max) onChange(parsed);
        }}
        onBlur={() => setDraft(String(value))}
        className={`h-6.5 ${wide ? "w-24" : "w-16"} rounded-[7px] border border-(--line) bg-(--card-bg) px-2 text-right tabular-nums outline-none focus:border-(--accent)`}
      />
      {unit && <span className="text-(--muted)">{unit}</span>}
    </span>
  );
}

const THEMES = [
  {
    id: "system",
    label: "System",
    background: "linear-gradient(135deg, #e0f2fe 50%, #1e293b 50%)",
    panel: "rgb(255 255 255 / 0.55)",
  },
  {
    id: "light",
    label: "Light",
    background: "linear-gradient(135deg, #e0f2fe, #ede9fe)",
    panel: "rgb(255 255 255 / 0.8)",
  },
  {
    id: "dark",
    label: "Dark",
    background: "linear-gradient(135deg, #0f172a, #312e81)",
    panel: "rgb(255 255 255 / 0.14)",
  },
] as const;

function ThemePicker({ value, onChange }: { value: Settings["theme"]; onChange: (theme: Settings["theme"]) => void }) {
  return (
    <div role="radiogroup" aria-label="Appearance" className="flex shrink-0 gap-3">
      {THEMES.map((theme) => {
        const selected = value === theme.id;
        return (
          // biome-ignore lint/a11y/useSemanticElements: a picture card, not a plain radio button
          <button
            key={theme.id}
            type="button"
            role="radio"
            aria-checked={selected}
            onClick={() => onChange(theme.id)}
            className={`flex flex-col items-center gap-1.5 text-xs ${selected ? "font-semibold text-(--accent)" : "text-(--muted)"}`}
          >
            <span
              className={`relative block h-12.5 w-19 overflow-hidden rounded-lg ${
                selected ? "ring-[2.5px] ring-(--accent)" : "ring-1 ring-(--line)"
              }`}
              style={{ background: theme.background }}
            >
              <span
                className="absolute top-1.5 bottom-1.5 left-1.5 w-4.5 rounded"
                style={{ background: theme.panel }}
              />
              <span
                className="absolute top-1.5 right-1.5 left-7.5 h-1.75 rounded"
                style={{ background: theme.panel }}
              />
              <span
                className="absolute top-4.25 right-1.5 bottom-1.5 left-7.5 rounded"
                style={{ background: theme.panel }}
              />
            </span>
            {theme.label}
          </button>
        );
      })}
    </div>
  );
}
