//! Tauri commands: a thin, typed adapter over `gall-core`.
//! Every command returns `Result<T, String>` so errors surface as rejected
//! promises in the UI and become notifications.

use crate::state::{AppState, FileClipboard};
use gall_core::fs::index::FileIndex;
use gall_core::fs::ops::{self, ConflictPolicy, TaskKind, TaskRequest};
use gall_core::fs::{archive_view, drives, grep, listing, search, FileEntry, ListOptions};
use gall_core::handoff::{self, Outcome};
use gall_core::nav::path::{self as npath, PathFormat};
use gall_core::nav::session::Layout;
use gall_core::nav::Session;
use gall_core::preview::{self, PreviewInfo};
use gall_core::storage::db::{FolderPrefs, ResolvedPrefs, Tagged};
use gall_core::storage::{Favorites, Marks, Settings};
use gall_core::util::sync::{LockExt, RwLockExt};
use gall_core::util::{clipname, notes, templates, terminal};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

pub(crate) type R<T> = Result<T, String>;

pub(crate) fn e<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

/// Holds off application replacement until a synchronous mutation finishes.
pub(crate) fn mutation_guard() -> std::sync::MutexGuard<'static, ()> {
    crate::updates::INSTALL_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

mod actions;
mod clipboard;
mod compare;
mod diagnostics;
mod favorites;
mod file_ops;
mod folder_sizes;
mod folders;
mod git;
mod index;
mod keyboard;
mod network_mounts;
mod notes_templates;
mod open_with;
mod paths;
mod previews;
mod searching;
mod selftest;
mod session;
mod settings;
mod startup;
mod tags;
mod watching;
pub(crate) use actions::*;
pub(crate) use clipboard::*;
pub(crate) use compare::*;
pub(crate) use diagnostics::*;
pub(crate) use favorites::*;
pub(crate) use file_ops::*;
pub(crate) use folder_sizes::*;
pub(crate) use folders::*;
pub(crate) use git::*;
pub(crate) use index::*;
pub(crate) use keyboard::*;
pub(crate) use network_mounts::*;
pub(crate) use notes_templates::*;
pub(crate) use open_with::*;
pub(crate) use paths::*;
pub(crate) use previews::*;
pub(crate) use searching::*;
pub(crate) use selftest::*;
pub(crate) use session::*;
pub(crate) use settings::*;
pub(crate) use startup::*;
pub(crate) use tags::*;
pub(crate) use watching::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod remote_tag_job_tests;
