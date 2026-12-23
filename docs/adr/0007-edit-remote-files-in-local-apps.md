# 7. Edit remote files in local apps

- Status: accepted
- Date: 2026-12-14

## Context

People want to change a file on a server with the editor they already use, and have each save reach the server
without uploading it by hand. Apps only open local files, so the desktop app needs a local copy that it keeps in
step with the server. Meanwhile someone else may change the same file on the server, and that change must not be
overwritten unseen.

## Decision

Opening a remote file downloads it through the connection's transfer queue into a folder of its own in the app's
cache folder (`edits/<time>/<name>`): the file keeps its name, so apps choose their mode by its extension, and nothing
else shares the folder. Once the download finishes the file opens in the app the system uses for it.

The app watches that folder, not the file, because many editors save by renaming a new file over the old one. Events
are debounced by 500 ms. A save is noticed by comparing the copy's size and modification time with the state it was
in when it last matched the server.

Before each upload the app compares the server's size and modification time with the state it recorded when it
downloaded or last uploaded the file. If they differ, the save is not uploaded: the app asks whether to replace the server's copy, keep both as they are (the next save asks again), or open the server's version while keeping the edited copy on disk. It never decides alone.
Uploads go through the transfer queue like any other, so they show in the transfer list, obey the bandwidth limit and
can be retried. A save during an upload is uploaded once that upload is done.

When the connection closes, watching stops. A copy whose last save reached the server is deleted with its folder; any
other copy is kept and the activity log names where it is.

Everything here uses the `Backend` trait (`stat` and the transfer queue), so it works for every protocol.

## Consequences

- Size and modification time can miss a change that keeps both, for example on a server with a coarse clock. A
  checksum would need a capability most protocols lack, so this is accepted.
- Copies kept after a failed upload stay in the cache folder until someone deletes them.
- Disconnecting asks while files are open, because later saves would no longer be uploaded.
- The choice of app follows separately.
