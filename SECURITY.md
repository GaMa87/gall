# Security policy

Gall manipulates files on your computer, so security reports are taken seriously.

## Reporting a vulnerability

Please **do not open a public issue**. Use GitHub's
[private vulnerability reporting](https://github.com/GaMa87/gall/security/advisories/new).
You will get an acknowledgement within 7 days.

Useful details: affected version, platform, steps to reproduce, and impact
(e.g. path traversal, data loss, code execution via crafted file names or previews).

## Supported versions

Only the latest release receives fixes while the project is pre-1.0.

## Threat model

Gall runs with the rights of the user who starts it and is meant to act on
that user's files. What it guards against is content that the user did not
write and opens or browses: file names, archives, documents, previews,
repositories, and devices on the same network. A program already running as
the same user is outside the model; it can read the files without Gall.

| Surface | Untrusted input | Protection |
| --- | --- | --- |
| Opening files with other programs | File names | Programs are started with an argument list. A file name is never pasted into a shell command unquoted: where a shell or terminal needs one command line, every argument is single-quoted, and the bundled actions pass names as separate arguments (`sh -c '…' _ "$@"`). A desktop entry that puts the file inside a quoted shell command (`sh -c "viewer %f"`) gets it quoted, as GLib does. A name starting with `-` is opened as `./-name`, so it cannot read as an option. |
| Archives | Member names, links, sizes | Members are written to a private staging folder and published without replacing anything. Absolute paths and `..` are refused. Links may only point inside the extracted tree, and are made after every file. Extraction stops before the drive is full. |
| Local media server | HTTP requests from the same computer | Bound to `127.0.0.1` with a random 192-bit token in every URL and an exact `Host` check against DNS rebinding. Serves only regular files, at most 64 connections at a time, with a deadline for each request head. |
| Archives opened from a URL | The remote server's answers | Only range requests of the size asked for are read; a longer or misplaced answer is refused. |
| Drop Portal (sharing on the local network) | Other devices | Each Gall device has its own key, made on first start and kept in Gall's private data folder (`drop-portal-identity.pkcs8`, readable only by the user). Its pairing code (`gall1-…`) is the full SHA-256 of the public key. A device is trusted only after the user enters or confirms the other device's code; there is no trust on first use. Every connection is mutual TLS 1.3 with raw public keys pinned to saved codes, and older TLS versions are refused. DNS-SD answers are only candidate addresses until that handshake succeeds. A peer only reads files of the offer made to it: received names are checked as single path parts and written without replacing anything. A Quick Share transfer from a phone is received only after the user accepts it in Gall. |
| Git repositories one did not create | `.git/config`, `.gitattributes`, hooks | Every Git command switches off the repository's file system monitor (set once, where Git commands are built). What Gall runs on its own while browsing (status badges, branch, history, diffs) also switches off clean filters, external diff programs and hooks, takes no optional locks and does not enter submodules, so a downloaded project cannot run a command by being opened. |
| Markdown and document previews | Document content | Markdown is sanitized with DOMPurify (no scripts, forms, embedded media or `xlink:href`). The page's content security policy allows scripts only from the app itself (`script-src 'self'`) and no plugins. Links to local files ask before they open, and warn about programs. |
| Updates | Downloaded archives | Every download and the unpacked binary are checked against Gall's Minisign key, the version must be newer, and the new binary must start and report the expected version before it replaces the running one. |

The webview may read any local file through Tauri's asset protocol
(`assetProtocol.scope` is `**` in `src-tauri/tauri.conf.json`). This is
deliberate: previews, thumbnails and media playback show files anywhere the
user browses, and the Rust side already reads any path the interface asks for.
The limit is therefore the webview itself: only Gall's own scripts run there,
and no file content is ever inserted as HTML without sanitizing.

The first installation trusts GitHub's TLS: the install scripts check each download against the
release's `SHA256SUMS`, which comes from the same release, so this catches damage but not a
forged release. From then on, every update is checked against Gall's Minisign key.

Outside the model: a device whose pairing code the user saved by mistake (it is
then trusted like any other until forgotten in Settings), and what an observer
on the network can learn from traffic size and timing. Git commands the user starts
(commit, pull, rebase) run the user's own `git` with the repository's hooks and
configuration, as they would in a terminal.

Defects that break one of these protections are security issues; please report
them privately as described above.
