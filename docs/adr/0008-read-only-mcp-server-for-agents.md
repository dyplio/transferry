# 8. A read-only MCP server for AI agents

- Status: accepted
- Date: 2026-12-23

## Context

People want AI agents to look at files on their servers, such as logs or a deployed site. Giving an agent a shell over
SSH hands it everything the login may do, and often the credentials too. A file transfer client can offer less: only
some folders, only some operations, and no credentials.

The risks are an agent that does more than it was asked to, and files on the server with text that is written to
mislead it.

## Decision

`transferry mcp <URL>...` is an MCP server on standard input and output, which the agent's app starts. It is built on
`rmcp`, the official Rust SDK.

- **Off by default, shared by folder.** The command line names each server and folder. There is no default, a URL
  without a folder is an error, and everything outside the folders is refused before the server is asked.
- **Reading only.** The tools list a folder, describe an entry and read a text file. They work with `SharedServer`,
  which has no method that writes, instead of a `Backend`. Writing will need its own opt-in and confirmations in the
  app, and is not part of this.
- **Links are not followed.** A symbolic link below a shared folder may lead anywhere, and `Backend` cannot resolve
  one, so each step of a path is checked and a link is refused. The shared folder itself may be a link, because the
  user chose it. Names with a backslash, or of only dots and spaces, are refused as well: servers on Windows would
  read them as another folder.
- **No prompts.** Standard input belongs to the protocol. Unknown and changed host keys are therefore always refused,
  and the user confirms them by connecting once themselves. Signing in works with an SSH agent, a key without a
  passphrase, or `TRANSFERRY_PASSWORD` when a single server is shared; with several, that password would reach servers
  it is not for. Passwords in URLs are refused, because the agent's app stores the command as plain text.
- **Everything is logged.** Each request is appended to `agent-activity.jsonl` in the app's config folder with server,
  path and outcome, never with contents. It is logged before the agent gets the answer, and without a log there is no
  answer. The desktop app follows the file and shows it in the activity log. The format lives in
  `transferry-agent-log`, because both programs need it.

## Consequences

- The limits hold for this MCP server, not for the agent: one that can also run commands on the computer can use
  `ssh` or `transferry get` like the user can. People who want the limits must not give the agent a shell.
- Whatever is inside a shared folder is sent to the agent and its provider, including configuration files with
  passwords. The tools tell the agent to treat contents as data, but that is no protection by itself.
- A folder with links inside, like `current -> releases/42`, has to be shared by the link's own path.
- Between checking a path and reading it, someone with write access to the server could put a link in place. Agents
  cannot do that themselves, so this is accepted.
- Saved servers and the passwords in the system keychain cannot be used yet; that code is in the desktop app.
