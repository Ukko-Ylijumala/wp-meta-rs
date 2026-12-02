// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Paths in a report: serde's own `Path` serializer fails on a name that is
not UTF-8, and a hostile site may have one. These write the path
lossily instead, for `#[serde(serialize_with = "...")]`.
*/

use std::path::{Path, PathBuf};

use serde::Serializer;

/// A path as a string, with any invalid UTF-8 replaced.
pub fn lossy_path<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&path.to_string_lossy())
}

/// As [lossy_path], for an optional path (absent ones are skipped by the field attribute).
pub fn lossy_opt_path<S: Serializer>(path: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
    match path {
        Some(p) => lossy_path(p, s),
        None => s.serialize_none(),
    }
}

/// As [lossy_path], for a list of paths.
pub fn lossy_paths<S: Serializer>(paths: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(paths.iter().map(|p| p.to_string_lossy()))
}
