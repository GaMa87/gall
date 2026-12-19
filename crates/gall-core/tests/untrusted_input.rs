//! Randomized robustness tests for input Gall does not control: damaged or hostile archives (tar,
//! zip, RAR) and
//! desktop-entry `Exec` lines with hostile file names. A fixed seed per case keeps every run the
//! same, so a failure names the case that reproduces it. `GALL_FUZZ_CASES` raises the count and
//! `GALL_FUZZ_SEED` explores other inputs; coverage-guided targets are in `fuzz/`.

use gall_core::fs::archive::{self, ExtractMode};
use gall_core::fs::archive_view;
use gall_core::util::openwith::expand_exec;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// xorshift64*: small, deterministic, good enough to vary inputs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Added to every case's seed; 0 unless `GALL_FUZZ_SEED` says otherwise.
fn seed() -> u64 {
    std::env::var("GALL_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn cases() -> u64 {
    std::env::var("GALL_FUZZ_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(150)
}

/// Names that try to leave the destination or confuse a parser.
const HOSTILE_NAMES: &[&str] = &[
    "../escape.txt",
    "/abs/escape.txt",
    "a/../../escape.txt",
    "./ok/file.txt",
    "dir/",
    "dir/inner.txt",
    "ünïcødé/名前.txt",
    "-rf",
    "a\\..\\..\\win.txt",
    "x$(touch pwned).txt",
    "",
];

fn tar_seed(rng: &mut Rng) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for _ in 0..1 + rng.below(4) {
        let name = HOSTILE_NAMES[rng.below(HOSTILE_NAMES.len())];
        let data = vec![b'x'; rng.below(2000)];
        let mut h = tar::Header::new_gnu();
        match rng.below(4) {
            0 => {
                h.set_entry_type(tar::EntryType::Symlink);
                let _ = h.set_link_name(HOSTILE_NAMES[rng.below(HOSTILE_NAMES.len())]);
                h.set_size(0);
            }
            1 => {
                h.set_entry_type(tar::EntryType::Link);
                let _ = h.set_link_name(HOSTILE_NAMES[rng.below(HOSTILE_NAMES.len())]);
                h.set_size(0);
            }
            _ => h.set_size(data.len() as u64),
        }
        h.set_mode(0o644);
        // Write the raw name bytes so that names the builder would refuse still get in.
        let bytes = name.as_bytes();
        let n = bytes.len().min(99);
        h.as_old_mut().name[..n].copy_from_slice(&bytes[..n]);
        h.set_cksum();
        let body: &[u8] = if h.entry_type().is_file() { &data } else { &[] };
        b.append(&h, body).unwrap();
    }
    b.into_inner().unwrap()
}

fn zip_seed(rng: &mut Rng) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for _ in 0..1 + rng.below(4) {
        let name = HOSTILE_NAMES[rng.below(HOSTILE_NAMES.len())];
        let opts = zip::write::SimpleFileOptions::default();
        if w.start_file(name, opts).is_ok() {
            let _ = w.write_all(&vec![b'z'; rng.below(2000)]);
        }
    }
    w.finish().unwrap().into_inner()
}

fn rar_seed(rng: &mut Rng) -> Vec<u8> {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("seed.rar");
    let mut w = rar_rs::ArchiveWriter::create(&path).unwrap();
    for _ in 0..1 + rng.below(5) {
        let name = HOSTILE_NAMES[rng.below(HOSTILE_NAMES.len())];
        let target = HOSTILE_NAMES[rng.below(HOSTILE_NAMES.len())];
        let _ = match rng.below(4) {
            0 => w.add_redirect(name, 1, target),
            1 => w.add_redirect(name, 1 + rng.below(5) as u64, ".."),
            _ => w.add_bytes(name, &vec![b'r'; rng.below(2000)], Default::default()),
        };
    }
    let _ = w.finish();
    std::fs::read(&path).unwrap_or_default()
}

/// Flips, deletes or repeats a few bytes, as a damaged download would.
fn damage(rng: &mut Rng, mut bytes: Vec<u8>) -> Vec<u8> {
    for _ in 0..rng.below(6) {
        if bytes.is_empty() {
            break;
        }
        let at = rng.below(bytes.len());
        match rng.below(3) {
            0 => bytes[at] ^= 1 << rng.below(8),
            1 => {
                bytes.remove(at);
            }
            _ => {
                let b = bytes[at];
                bytes.insert(at, b);
            }
        }
    }
    bytes
}

/// Every path below `root`, without following links.
fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(p.clone());
            }
            out.push(p);
        }
    }
    out
}

#[test]
fn damaged_and_hostile_archives_never_escape_the_destination_or_panic() {
    let (mut extracted_ok, mut links) = (0, 0);
    for case in 0..cases() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (case + 1 + seed()));
        let (ext, bytes) = match case % 3 {
            0 => ("tar", tar_seed(&mut rng)),
            1 => ("zip", zip_seed(&mut rng)),
            _ => ("rar", rar_seed(&mut rng)),
        };
        let bytes = if (case / 3) % 2 == 0 {
            bytes
        } else {
            damage(&mut rng, bytes)
        };
        let t = tempfile::tempdir().unwrap();
        let outside = t.path().join("outside");
        let dest = outside.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let file = t.path().join(format!("case{case}.{ext}"));
        std::fs::write(&file, &bytes).unwrap();

        let listed = std::panic::catch_unwind(|| archive_view::list(&file, ""));
        assert!(listed.is_ok(), "case {case}: listing panicked");
        let extracted = std::panic::catch_unwind(|| {
            archive::extract(
                &file,
                &dest,
                ExtractMode::Smart,
                &AtomicBool::new(false),
                &mut |_| {},
            )
        });
        assert!(extracted.is_ok(), "case {case}: extracting panicked");
        extracted_ok += usize::from(extracted.unwrap().is_ok());

        // Only the destination may have changed next to the archive.
        let beside: Vec<_> = std::fs::read_dir(&outside)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(
            beside,
            ["dest"],
            "case {case}: wrote beside the destination"
        );
        let real_dest = std::fs::canonicalize(&dest).unwrap();
        for p in walk(&dest) {
            let meta = std::fs::symlink_metadata(&p).unwrap();
            if meta.file_type().is_symlink() {
                links += 1;
                // A link stays inside: where it resolves, if it resolves, is below the destination.
                if let Ok(target) = std::fs::canonicalize(&p) {
                    assert!(
                        target.starts_with(&real_dest),
                        "case {case}: {} points to {}",
                        p.display(),
                        target.display()
                    );
                }
            }
            assert!(
                !p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".gall-"),
                "case {case}: staging left behind: {}",
                p.display()
            );
        }
    }
    // The inputs reach the extractor, not only its first refusal.
    assert!(
        extracted_ok > 0 && links > 0,
        "{extracted_ok} extracted, {links} links"
    );
}

#[test]
fn hostile_file_names_stay_one_word_in_quoted_shell_commands() {
    const PIECES: &[&str] = &[
        "$(", ")", "`", "'", "\"", ";", "&", "|", "\\", " ", "\n", "*", "~", "$HOME", "%f", "%%",
        "-", "a", "é", "名",
    ];
    for case in 0..cases() * 4 {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03 ^ (case + 1 + seed()));
        let name: String = (0..1 + rng.below(12))
            .map(|_| PIECES[rng.below(PIECES.len())])
            .collect();
        let path = PathBuf::from(format!("/tmp/{name}"));
        let argv = expand_exec(r#"sh -c "viewer %f""#, &path);
        assert_eq!(argv.len(), 3, "case {case}: {argv:?}");
        // POSIX sh reads the single-quoted word back as exactly the path.
        let quoted = argv[2].strip_prefix("viewer ").expect("command kept");
        assert_eq!(
            unquote_single(quoted),
            path.to_string_lossy(),
            "case {case}"
        );
        // Unquoted, an embedded code stays one raw argument.
        let argv = expand_exec("app --file=%f", &path);
        assert_eq!(
            argv,
            ["app".to_string(), format!("--file={}", path.display())]
        );
    }
}

/// Reads a word made only of single-quoted parts and `\'`, as POSIX sh does.
fn unquote_single(word: &str) -> String {
    let mut out = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    out.push(q);
                }
            }
            '\\' => out.extend(chars.next()),
            other => panic!("unquoted {other:?} in {word:?}"),
        }
    }
    out
}
