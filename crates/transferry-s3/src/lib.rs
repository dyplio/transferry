//! S3 backend for Transferry, for Amazon S3 and the many object stores that speak its API.
//!
//! An object store has no directories, only keys. This crate presents them as the tree people expect: buckets at the
//! top, and a directory for every `/` in a key. See ADR 0008 for the details.

mod backend;
mod connect;
mod error;
mod location;
mod upload;

pub use backend::S3Backend;
pub use connect::S3Config;
