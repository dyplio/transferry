# 8. S3 as a tree of directories

- Status: accepted
- Date: 2026-12-23

## Context

S3 is the first protocol without a file system behind it. A bucket is a flat list of keys: there are no directories, no
rename, no append, and an object appears only once it is complete. The `Backend` trait and the apps think in
directories. On top, "S3" is an API with many implementations (Cloudflare R2, Backblaze B2, Hetzner, Wasabi, Garage and
others) that each leave out something else.

## Decision

`transferry-s3` implements `Backend` with the official `aws-sdk-s3`. `object_store` cannot list buckets and is made for
data access rather than for a file manager; smaller clients would leave error handling, retries and the less common
requests to us.

**Paths.** `/` lists the buckets, `/bucket/key` is an object. A session can start in one bucket, and shows only that one
at the top if its key may not list the others. Buckets cannot be created, renamed or deleted: that belongs in the
provider's console, and "delete" on a folder must never take a whole bucket with it.

**Directories.** Every `/` in a key makes a directory. Creating one writes an empty object `name/`, the marker that the
AWS console uses as well. When the last object is taken out of a directory without a marker, the backend adds one, so
that deleting a file never makes the folder around it disappear. If an object `a` and a directory `a/` both exist, the
object wins. Keys that make no valid path (`a//b`, `../a`) are left out of listings, but deleting a directory removes
them too.

**Writing.** Up to 16 MiB go in one request, more as a multipart upload with four parts at a time. The object appears
when the writer is shut down; dropping the writer aborts the upload and leaves an existing object as it was.
`WriteMode::CreateNew` sends `If-None-Match: *`, so a file that appeared meanwhile is not replaced. Services that answer
`501 Not Implemented` to that (Backblaze B2) only get the check before the upload.

**Renaming.** Every object is copied, then the originals are deleted. If a copy fails, the copies are removed again. The
storage class is kept. Access rules of single objects (ACLs) are not, because S3 never copies them.

**Compatibility.** The checksums that AWS added to its SDKs in 2025 are switched off, because many services reject them.
Every request is still signed together with a hash of its data. Objects are deleted one by one with 16 requests in
flight instead of with `DeleteObjects`, which some services lack or want checksums for that the SDK no longer sends.

**Tests.** The suite runs against Versity Gateway. MinIO, the usual choice, is no longer maintained as open source.

## Consequences

- `resume_upload` is false. The transfer engine closes the writer when a transfer is paused, which would publish half a
  file on S3. It has to abandon or keep open such an upload before the desktop app may offer S3.
- Files are limited to 156 GiB (10,000 parts of 16 MiB), and an upload needs up to about 100 MiB of memory. Larger parts
  for larger files need the size in advance, which `open_write` does not get yet. Parts that grow during the upload are
  no way out, because R2 wants them all to have the same size.
- The progress of an upload runs ahead of the network by what waits in memory.
- Moving objects larger than 5 GiB is refused until copying in parts is implemented.
- A bucket on Amazon S3 in another region than the configured one fails with an error that names the right region.
- An app that is killed during a large upload leaves invisible parts behind, which cost money. Only a lifecycle rule on
  the bucket removes those.
