//! The Windows file clipboard formats, as plain bytes so they are testable everywhere:
//! `CF_HDROP` (a `DROPFILES` header followed by NUL-separated UTF-16 paths) and the
//! `Preferred DropEffect` DWORD that tells Explorer whether the files are copied or cut.
//! Paths are UTF-16 units, as Windows stores them, so names that are not valid Unicode
//! (an unpaired surrogate) survive the round trip.

/// `DROPEFFECT_COPY`.
pub const DROPEFFECT_COPY: u32 = 1;
/// `DROPEFFECT_MOVE`.
pub const DROPEFFECT_MOVE: u32 = 2;

/// Size of the `DROPFILES` header: `pFiles` (u32), `pt` (2 × i32), `fNC` (u32), `fWide` (u32).
const HEADER: usize = 20;

/// The `CF_HDROP` payload for `paths`: wide characters, each path ended by NUL and the list by
/// an extra NUL. Empty paths and paths with an embedded NUL cannot be represented and are skipped.
pub fn build_hdrop<P: AsRef<[u16]>>(paths: &[P]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + paths.len() * 128);
    out.extend_from_slice(&(HEADER as u32).to_le_bytes()); // pFiles
    out.extend_from_slice(&[0u8; 8]); // pt
    out.extend_from_slice(&0u32.to_le_bytes()); // fNC
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for p in paths.iter().map(AsRef::as_ref) {
        if p.is_empty() || p.contains(&0) {
            continue;
        }
        for unit in p {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// The `Preferred DropEffect` value for a copy (`false`) or a cut (`true`).
pub fn drop_effect(cut: bool) -> [u8; 4] {
    (if cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    })
    .to_le_bytes()
}

/// Whether a `Preferred DropEffect` payload asks for a move. A missing or short value is a copy.
pub fn is_cut(effect: Option<&[u8]>) -> bool {
    effect
        .and_then(|b| b.get(..4))
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .is_some_and(|v| v & DROPEFFECT_MOVE != 0 && v & DROPEFFECT_COPY == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// The paths of a wide `CF_HDROP` payload, as `DragQueryFileW` reads them.
    fn parse(data: &[u8]) -> Vec<Vec<u16>> {
        let start = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let units: Vec<u16> = data[start..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        units
            .split(|&u| u == 0)
            .take_while(|p| !p.is_empty())
            .map(<[u16]>::to_vec)
            .collect()
    }

    #[test]
    fn round_trips_unicode_long_and_unpaired_surrogate_paths() {
        let mut odd = wide(r"C:\odd");
        odd.push(0xD800);
        let paths = vec![
            wide(r"C:\Users\Matej\Čšž dokument 日本語 😀.txt"),
            wide(r"\\server\share\mapa\b.txt"),
            wide(&format!(r"C:\{}\datoteka.txt", "a".repeat(300))),
            odd,
        ];
        assert_eq!(parse(&build_hdrop(&paths)), paths);
    }

    #[test]
    fn header_is_a_wide_dropfiles() {
        let d = build_hdrop(&[wide(r"C:\a")]);
        assert_eq!(&d[0..4], &20u32.to_le_bytes());
        assert_eq!(&d[16..20], &1u32.to_le_bytes());
        // "C:\a" + NUL + final NUL, two bytes each.
        assert_eq!(d.len(), 20 + 2 * (4 + 1 + 1));
        assert_eq!(&d[d.len() - 4..], &[0, 0, 0, 0]);
    }

    #[test]
    fn empty_list_is_terminated() {
        let d = build_hdrop::<Vec<u16>>(&[]);
        assert_eq!(d.len(), 20 + 2);
        assert!(parse(&d).is_empty());
    }

    /// An empty path would end the list early and hide the paths after it.
    #[test]
    fn empty_paths_and_paths_with_a_nul_are_skipped() {
        let d = build_hdrop(&[wide("C:\\a\0b"), Vec::new(), wide(r"C:\ok")]);
        assert_eq!(parse(&d), [wide(r"C:\ok")]);
    }

    #[test]
    fn drop_effect_distinguishes_cut_from_copy() {
        assert!(is_cut(Some(&drop_effect(true))));
        assert!(!is_cut(Some(&drop_effect(false))));
        assert!(!is_cut(None));
        assert!(!is_cut(Some(&[2, 0])));
        // Copy and move both offered (what a drag gives): treated as a copy.
        assert!(!is_cut(Some(&3u32.to_le_bytes())));
    }
}
