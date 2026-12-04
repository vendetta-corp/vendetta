//! The shared transcript reader (`served::transcripts`) read through omp's
//! records: replies, progress, final references, images and blobs, rewrites,
//! and their bounds, over `Served` in this process and again over a loopback
//! socket.

mod support;
mod transcripts;
