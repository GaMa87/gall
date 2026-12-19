# Architecture

## Decision summary

| Topic | Decision | Reason |
|-------|----------|--------|
| Shell | **Tauri v2** | Small native binary and system webview (WebKitGTK, WebView2, WKWebView). Cross-platform. |
| UI | **React 19 + TypeScript + Vite** | Mature component model. Virtualised lists in the DOM handle folders with 100k+ entries. |
| Core | **Rust** workspace crate `gall-core`, with no Tauri dependency | Business logic is unit-testable without a UI and reusable for a CLI. |
| Portable models | `gall-compare`, without file system or OS | The comparison and merge models run both in the app and in a browser worker (`wasm32-unknown-unknown`). |
| IPC | Typed Tauri commands (request/response) plus events (push) | `ui/src/api/types.ts` mirrors the Rust DTOs and `ui/src/api/ipc.ts` wraps each command, so calls are typed on both sides. |
| Storage | SQLite (`rusqlite`, bundled) for per-folder preferences, history and tags. JSON for settings, favourites and session. | Per-folder data needs indexed lookups with ancestor inheritance. User-editable config stays human-readable. |
| Settings safety | Atomic write (temp file + rename) that keeps `settings.backup.json`. Corrupt file → backup → defaults. | Matches observed behaviour C-02 and improves on it with atomic writes. |
| File ops | Task manager: a queue of jobs on worker threads, with progress events, cancellation, conflict policy and an **undo journal** | O-15, O-16 |
| Watcher | `notify` with debouncing, one watcher per visible folder, plus a storm detector | F-11 |
| Trash | `trash` crate (freedesktop Trash on Linux, Recycle Bin on Windows) | O-06 |
| Git | The `git` program, run with an argument list and a deadline, never a Git library | Same results as the user's own `git`, including hooks, credentials and configuration. |
| Shared state | `Mutex`/`RwLock` through `gall_core::util::sync` | A command that panics does not poison the state for every later command. |

## Crates and folders

| Path | What it holds |
|------|---------------|
| `crates/gall-core` | Everything that does not need the window: file system, Git, archives, previews, search index, comparisons, storage, updater, Drop Portal protocol. |
| `crates/gall-compare` | Comparison and merge models shared with the browser worker (re-exported by `gall-core`). |
| `crates/gall-portal` | `xdg-desktop-portal-gall`, the FileChooser backend that shows Gall's picker to other programs. |
| `src-tauri` | The app shell: Tauri commands, events, windows, the local media server, platform integration (clipboard, drag and drop, Windows shell, macOS services). |
| `ui` | The React interface. `api/` talks to the shell, `state/` holds the store and the actions, `core/` holds pure helpers with unit tests, `components/` the views. |

## Layers

```
┌─────────────────────────── ui/ (React + TS) ────────────────────────────┐
│ App ─ Sidebar(Drives, Favorites, History, MainToolbar)                   │
│     ─ Browser×2 ─ TabBar ─ NavPane(Miller | Breadcrumbs) ─ FolderPane    │
│                                                   ─ DetailsPane(Preview) │
│     ─ Overlays: Quick Open, Search, Find in Files, Settings, Trash,      │
│                 Compare (files, folders, documents), Merge, Git windows  │
│ state: store.ts (windows → browsers → tabs), actions.ts, keymap          │
│ core:  pure helpers (diff rows, sync plans, rename rules, …)             │
└──────── api/ipc.ts + api/types.ts ⇅ invoke("cmd") / listen("event") ─────┘
┌──────────────────────── src-tauri/ (app shell) ──────────────────────────┐
│ commands/ (one file per area; DTO in/out, error → string)                │
│ events: fs-changed, task-*                                               │
│ AppState { settings, watchers, task manager, compare slots, … }          │
│ media_server.rs (loopback HTTP for media), drop_portal/, updates.rs      │
└───────────────────────────────────┬──────────────────────────────────────┘
┌───────────────────── crates/gall-core (pure Rust) ──────────────────────┐
│ fs::      listing, entry, drives, watcher, search index, ops (tasks,     │
│           undo), archives, folder comparison and sync, git* (Git)        │
│ nav::     history, session, path ancestors (Miller), path formats        │
│ view::    sort, quick filter, age heat                                   │
│ preview:: classify, text excerpt, image dims, video, archive list        │
│ storage:: settings (json), favorites (json), folder prefs (sqlite)       │
│ compare, merge, doc_compare, semantic_compare: comparisons               │
│ drop_portal:: offers, mutual TLS transfer, receiving                     │
│ updater:: signed update download, verification and install              │
│ util::    open with, terminals, templates, processes, locks, disk space  │
└──────────────────────────────────────────────────────────────────────────┘
```

## Data flow examples

- **Navigate:** UI → `list_dir(path, show_hidden)` → `Vec<EntryDto>`. Sorting and filtering run in the UI for responsiveness; the same algorithms exist in core and are tested there. `get_folder_prefs(path)` returns the inherited sort/view. `watch(path)` → `fs-changed {path}` events → UI reloads.
- **Copy:** UI → `start_task({kind:"copy", sources, dest})` → id. The core worker emits `task-progress` and `task-done`. Completed jobs push inverse operations onto the undo journal. `undo()` pops and runs the inverse.
- **Preview:** `preview_info(path)` → kind, metadata, text excerpt, archive listing. Images load through Tauri's asset protocol (`convertFileSrc`); video and audio through the loopback media server, which also transcodes formats the webview cannot play. PDFs render in the webview with pdf.js.

## Git safety model

All Git runs through `gall_core::fs::gitexec::command`, which switches off the repository's
file system monitor for every call. Background calls (status badges, history, diffs) also point
hooks at the null device, blank or refuse filter drivers (only standard Git LFS is allowed),
pass `--no-ext-diff --no-textconv` to anything that prints a patch or compares content (blame, line history, content search), take no optional locks and do
not enter submodules. Commands the user starts run with the repository's own configuration, as
in a terminal, except for hooks: those run only in repositories the user allowed
(`gall_core::fs::githooks`; the choice is in Gall's settings, never in the repository).

Security boundaries between these layers are described in
[SECURITY.md](../SECURITY.md#threat-model).

## Observed vs hypothesis

All behaviour requirements come from `01-feature-inventory.md` ([Observed]).
The internal design here is **our own**. Nothing about OneCommander's internals is
known or assumed, beyond the dependency names listed in the inventory.

## Platform mapping

| Windows concept (reference) | Gall |
|-----------------------------|-----------|
| Drive letters | Mount points (Linux/macOS), drive letters (Windows) through `sysinfo` |
| Recycle Bin | `trash` crate |
| Shell context menu | Built-in menu plus user actions (`actions.json`) |
| CMD/PowerShell F10 | Configurable terminal command (auto-detected: `$TERMINAL`, gnome-terminal, konsole, xterm) |
| Hidden attribute | Leading dot (Unix) or the hidden attribute (Windows) |
| `%USERPROFILE%` | `~`, `$HOME`, `%VAR%`, `$VAR` expansion |
