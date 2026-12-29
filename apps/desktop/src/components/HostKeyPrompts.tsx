import { type ReactNode, useEffect, useRef } from "react";
import type { CommandError } from "../lib/api";
import { ShieldIcon, WarningIcon } from "./Icons";

// Host keys are only ever trusted or replaced after the user confirmed one of these prompts.

function PromptCard({
  danger = false,
  onCancel,
  children,
}: {
  danger?: boolean;
  onCancel: () => void;
  children: ReactNode;
}) {
  return (
    <div className="fixed inset-0 z-20 flex items-center justify-center bg-black/20 p-6">
      <section
        role="dialog"
        aria-modal="true"
        aria-labelledby="prompt-title"
        onKeyDown={(event) => event.key === "Escape" && onCancel()}
        className={`card flex w-[380px] flex-col gap-3 rounded-(--radius-dialog) p-[22px] ${danger ? "border-red-700/35" : ""}`}
      >
        {children}
      </section>
    </div>
  );
}

export function UnknownHostPrompt({
  host,
  fingerprint,
  onTrust,
  onCancel,
}: {
  host: string;
  fingerprint?: string;
  onTrust: () => void;
  onCancel: () => void;
}) {
  return (
    <PromptCard onCancel={onCancel}>
      <ShieldIcon className="text-(--accent)" />
      <h2 id="prompt-title" className="text-[17px] font-semibold">
        First connection to this server
      </h2>
      <p className="text-[13px] leading-normal text-(--muted)">
        You have never connected to <strong className="text-(--text)">{host}</strong> before. Compare this fingerprint
        with the one your server administrator gave you before you continue.
      </p>
      <div className="rounded-(--radius-item) bg-(--hover) px-3 py-2.5">
        <div className="mb-1 text-[11px] font-semibold text-(--muted)">Key fingerprint</div>
        <div className="font-mono text-xs break-all select-text">{fingerprint}</div>
      </div>
      <p className="text-xs text-(--muted)">
        Trusted servers are saved to ~/.ssh/known_hosts and shared with the ssh command.
      </p>
      <div className="mt-1 flex justify-end gap-2">
        <button type="button" onClick={onCancel} className="pill h-[30px] bg-(--hover) hover:bg-(--line)">
          Cancel
        </button>
        <button
          type="button"
          onClick={onTrust}
          className="pill h-[30px] bg-(--accent) text-(--on-accent) hover:bg-(--accent-hover)"
        >
          Trust and connect
        </button>
      </div>
    </PromptCard>
  );
}

export function ChangedHostKeyPrompt({
  host,
  error,
  onReplace,
  onCancel,
}: {
  host: string;
  error: CommandError;
  onReplace: () => void;
  onCancel: () => void;
}) {
  // Cancel is the safe choice, so it gets the focus and Enter cannot replace the key by accident.
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => cancelRef.current?.focus(), []);

  return (
    <PromptCard danger onCancel={onCancel}>
      <WarningIcon className="text-(--danger)" />
      <h2 id="prompt-title" role="alert" className="text-[17px] font-semibold text-(--danger)">
        The server's identity has changed
      </h2>
      <p className="text-[13px] leading-normal text-(--muted)">
        <strong className="text-(--text)">{host}</strong> presents a different key than the one you trusted. This is
        expected after a server is reinstalled or a container is recreated. It can also mean someone is intercepting the
        connection.
      </p>
      <dl className="flex flex-col gap-2 rounded-(--radius-item) bg-(--danger-soft)/60 px-3 py-2.5">
        <div>
          <dt className="text-[11px] font-semibold text-(--muted)">Trusted key</dt>
          <dd className="text-xs wrap-anywhere select-text">{error.trustedAt}</dd>
        </div>
        <div>
          <dt className="text-[11px] font-semibold text-(--muted)">New key fingerprint</dt>
          <dd className="font-mono text-xs break-all select-text">{error.fingerprint}</dd>
        </div>
      </dl>
      <div className="mt-1 flex justify-end gap-2">
        <button
          type="button"
          onClick={onReplace}
          className="pill h-[30px] border border-(--danger-line) text-(--danger) hover:bg-(--danger-soft)"
        >
          Replace key and connect
        </button>
        <button
          ref={cancelRef}
          type="button"
          onClick={onCancel}
          className="pill h-[30px] bg-(--accent) text-(--on-accent) hover:bg-(--accent-hover)"
        >
          Cancel
        </button>
      </div>
    </PromptCard>
  );
}
