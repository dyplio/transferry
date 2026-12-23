# 10. A folder is one transfer

- Status: accepted
- Date: 2026-12-23

## Context

Folders have to be uploaded and downloaded with everything inside them. The queue so far knew single files only, each
with its own id, events, pause and cancel. The transfer list should show a folder as one line with its overall progress,
and a folder of many small files is only fast if several of them move at once.

Two designs were considered: queueing every file on its own and grouping them in the UI, or making the folder a transfer
that takes care of its files. With the first one, every app has to add up progress, and pausing or cancelling a folder
means finding all of its files, including those that are not listed yet.

## Decision

`Transfers::enqueue_recursive` queues a folder as one transfer with one id. Its events carry the sums over all files, and
pause, resume and cancel apply to all of it. `TransferEvent::Item` names what happened to each entry, for logs.

- **Concurrency:** a folder runs in one slot of the queue and borrows idle ones for further files. When a file is done and
  another transfer waits, that one gets the borrowed slot. So a folder is as fast as the limit allows, but a single file
  added later does not wait for all of it.
- **Total size:** folders are listed before files are copied, and the total is unknown until that is done.
- **Conflicts:** an existing destination folder is merged and never emptied. `OnConflict` applies to each file.
- **Failures:** an entry that fails does not stop the others. The transfer then ends as `Incomplete` with their number. Only
  a lost connection ends it at once.
- **Links:** symlinks and special files inside the folder are left out and reported. Following links could copy files from
  outside the folder or never end. The folder itself may be a link, because that one was picked on purpose.
- **Names:** a name from the server that is not a plain file name on this computer fails instead of leaving the folder.

## Consequences

- Apps decide what to ask before a folder is queued. Replacing a folder means removing it first; the queue never does that.
- A paused folder remembers what is left. After a cancel or a restart, queueing it again with `OnConflict::Resume` lists it
  again and continues, at the cost of a few round trips for every file that is already there.
- Names that differ only in case end up in the same file on the usual macOS and Windows file systems.
- Permissions and modification times are not kept yet, as with single files.
