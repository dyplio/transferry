# 6. Several sessions share one connection

- Status: accepted
- Date: 2026-12-14

## Context

People want to work in two folders of the same server at once, for example a web root and its logs, and browsing
should not stall while a large transfer runs. Both need more than one session on a server. A new connection per
session would mean another login each time: another passphrase prompt, another approval in an SSH agent such as
1Password, later another second factor, and a series of logins that fail2ban or `MaxStartups` may take for an attack.

## Decision

`Backend::open_session` opens another session on the connection and login of an existing one. Sessions work
independently and are closed independently; the connection ends when the last one is closed or dropped. The
default implementation returns `Error::Unsupported`, which callers handle like a server that allows no more sessions.

For SFTP every session is an SFTP channel of its own on the shared SSH connection, which costs one round trip instead
of a handshake and a login. Each channel has its own flow-control window, so the sessions do not wait for each other.
OpenSSH allows 10 channels per connection (`MaxSessions`) and hardened servers sometimes only 1. A refused channel is
reported as `Error::Unsupported`; the backend never opens a second connection on its own, because only the app can
ask for a missing secret.

A protocol without channels can implement `open_session` with a new connection from the credentials it kept, an
object store by sharing its client.

## Consequences

- The desktop app runs each connection's transfers on a session of their own, so listing a folder no longer waits
  behind a running download. If the server refuses, transfers share the browsing session as before, and the activity
  log says so.
- Tabs on the same server (planned) open sessions the same way. Where the server refuses, the app opens a second
  connection itself and asks for a secret only if none is saved.
- A dropped connection takes all of its sessions with it; they have to reconnect together.
- All sessions share one TCP connection and its bandwidth. Several connections could be faster on very fast links;
  that is a question for the transfer engine, not for sessions.
