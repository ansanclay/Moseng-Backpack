//! Filesystem/path helpers that reproduce the Python app's `pathlib` / `os`
//! semantics exactly, so names, sub-types and ordering match the original
//! scanner byte-for-byte (the on-disk library is shared between both apps).

use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Hard stop for recursive walks. Python had none; this only guards against
/// junction/symlink cycles — real libraries are nowhere near this deep.
pub const MAX_WALK_DEPTH: usize = 64;

thread_local! {
    static SCANDIR_CALLS: Cell<usize> = const { Cell::new(0) };
}

/// Number of directory listings performed on the current thread (the Rust
/// stand-in for the harness' `os.scandir` monkeypatch counter).
pub fn scandir_calls() -> usize {
    SCANDIR_CALLS.with(|c| c.get())
}

fn count_listing() {
    SCANDIR_CALLS.with(|c| c.set(c.get() + 1));
}

/// `PurePath.name`
pub fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `PurePath.suffix` for a bare file name: the last `.ext`, but never for a
/// leading dot (`.hidden`) or a trailing dot (`name.`).
pub fn suffix_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

/// `PurePath.stem` for a bare file name (see `suffix_of`).
pub fn stem_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[..i],
        _ => name,
    }
}

pub fn stem(p: &Path) -> String {
    stem_of(&file_name(p)).to_string()
}

/// `Path.suffix.lower()`
pub fn ext_lower(p: &Path) -> String {
    suffix_of(&file_name(p)).to_lowercase()
}

/// Final component of a path-ish string, like `Path(s).name`.
pub fn last_component(s: &str) -> &str {
    let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    s.rsplit(is_sep).next().unwrap_or(s)
}

/// `os.path.normcase` applied to a single name.
pub fn normcase(s: &str) -> String {
    if cfg!(windows) { s.to_lowercase() } else { s.to_string() }
}

/// Sort key reproducing Python's `sorted(paths)` (component-wise, and
/// case-folded on Windows like `PureWindowsPath`).
pub fn path_key(p: &Path) -> Vec<String> {
    p.components().map(|c| normcase(&c.as_os_str().to_string_lossy())).collect()
}

/// `str(p.relative_to(root)).replace("\\", "/")` (falls back to the full
/// path instead of raising when `p` is not below `root`).
pub fn rel_str(p: &Path, root: &Path) -> String {
    match strip_prefix_ci(p, root) {
        Some(r) => r.to_string_lossy().replace('\\', "/"),
        None => p.to_string_lossy().replace('\\', "/"),
    }
}

/// `p.relative_to(base)` with Windows' case-insensitive component matching.
pub fn strip_prefix_ci(p: &Path, base: &Path) -> Option<PathBuf> {
    let mut pc = p.components();
    for bc in base.components() {
        let a = pc.next()?;
        if normcase(&a.as_os_str().to_string_lossy()) != normcase(&bc.as_os_str().to_string_lossy()) {
            return None;
        }
    }
    Some(pc.as_path().to_path_buf())
}

/// Same path (case-insensitive on Windows), like PureWindowsPath equality.
pub fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// `str(Path(p)).replace("\\", "/")` — the canonical key the SQLite index uses.
pub fn norm_str(p: &Path) -> String {
    p.components().collect::<PathBuf>().to_string_lossy().replace('\\', "/")
}

/// Inverse of `norm_str` for display/IO (`Path(d["path"])`).
pub fn from_norm(s: &str) -> PathBuf {
    if cfg!(windows) { PathBuf::from(s.replace('/', "\\")) } else { PathBuf::from(s) }
}

/// `os.DirEntry` equivalent: is_dir/is_file follow symlinks/junctions,
/// mirroring `DirEntry.is_dir()` / `is_file()`.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_file: bool,
    /// Symlink *or junction* (Rust reports both as name-surrogate reparse
    /// points; Python's `is_symlink()` only the former).
    pub is_symlink: bool,
}

impl Entry {
    pub fn ext_lower(&self) -> String {
        suffix_of(&self.name).to_lowercase()
    }
}

/// `list(os.scandir(folder))` — OS order; `[]` if the folder can't be listed.
pub fn scandir(folder: &Path) -> Vec<Entry> {
    count_listing();
    let Ok(rd) = fs::read_dir(folder) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let (is_dir, is_file, is_symlink) = match e.file_type() {
            Ok(ft) if ft.is_symlink() => match fs::metadata(&path) {
                Ok(m) => (m.is_dir(), m.is_file(), true),
                Err(_) => (false, false, true),
            },
            Ok(ft) => (ft.is_dir(), ft.is_file(), false),
            Err(_) => (false, false, false),
        };
        out.push(Entry { name, path, is_dir, is_file, is_symlink });
    }
    out
}

/// `sorted(entries, key=lambda e: os.path.normcase(e.name))` (stable).
pub fn sort_normcase(entries: &mut [Entry]) {
    entries.sort_by_cached_key(|e| normcase(&e.name));
}

/// `{p.name for p in folder.iterdir()}`; empty on error.
pub fn read_dir_names(folder: &Path) -> HashSet<String> {
    count_listing();
    match fs::read_dir(folder) {
        Ok(rd) => rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(_) => HashSet::new(),
    }
}

/// `[f for f in root.rglob("*") if f.is_file()]` in walk order. Like
/// pathlib, symlinked directories are listed but not descended into.
pub fn rglob_files_unsorted(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > MAX_WALK_DEPTH {
            return;
        }
        for e in scandir(dir) {
            if e.is_file {
                out.push(e.path);
            } else if e.is_dir && !e.is_symlink {
                walk(&e.path, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out
}

/// `sorted(f for f in root.rglob("*") if f.is_file())`
pub fn rglob_files(root: &Path) -> Vec<PathBuf> {
    let mut out = rglob_files_unsorted(root);
    out.sort_by_cached_key(|p| path_key(p));
    out
}

/// Every directory below `root` that `os.walk(root)` would report, after
/// pruning names for which `prune` is true. Symlinked dirs are reported but
/// not descended into (`followlinks=False`).
pub fn walk_subdirs(root: &Path, prune: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, prune: &dyn Fn(&str) -> bool, out: &mut Vec<PathBuf>) {
        if depth > MAX_WALK_DEPTH {
            return;
        }
        for e in scandir(dir) {
            if !e.is_dir || prune(&e.name) {
                continue;
            }
            out.push(e.path.clone());
            if !e.is_symlink {
                walk(&e.path, depth + 1, prune, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, prune, &mut out);
    out
}

/// `walk_subdirs` with sibling subtrees listed in parallel (order differs).
pub fn par_walk_subdirs(root: &Path, prune: &(dyn Fn(&str) -> bool + Sync)) -> Vec<PathBuf> {
    use rayon::prelude::*;
    fn walk(dir: &Path, depth: usize, prune: &(dyn Fn(&str) -> bool + Sync)) -> Vec<PathBuf> {
        if depth > MAX_WALK_DEPTH {
            return Vec::new();
        }
        let subs: Vec<Entry> = scandir(dir).into_iter().filter(|e| e.is_dir && !prune(&e.name)).collect();
        let mut out: Vec<PathBuf> = subs.iter().map(|e| e.path.clone()).collect();
        let nested: Vec<Vec<PathBuf>> =
            subs.par_iter().filter(|e| !e.is_symlink).map(|e| walk(&e.path, depth + 1, prune)).collect();
        out.extend(nested.into_iter().flatten());
        out
    }
    walk(root, 0, prune)
}

/// Every non-directory entry `os.walk(root)` yields as a filename.
pub fn walk_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > MAX_WALK_DEPTH {
            return;
        }
        for e in scandir(dir) {
            if e.is_dir {
                if !e.is_symlink {
                    walk(&e.path, depth + 1, out);
                }
            } else {
                out.push(e.path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out
}

/// True if any component of `p` equals `name` (like `name in p.parts`).
pub fn has_part(p: &Path, name: &str) -> bool {
    p.components().any(|c| c.as_os_str() == name)
}

/// Python's `os.stat(p).st_mtime` float, computed the same way CPython does
/// (`sec + nsec * 1e-9`) so index rows written by either app compare equal.
pub fn mtime_f64(meta: &fs::Metadata) -> f64 {
    match meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(d) => d.as_secs() as f64 + d.subsec_nanos() as f64 * 1e-9,
        None => 0.0,
    }
}

/// `os.stat(p).st_mtime`, or None when the path can't be stat'ed.
pub fn stat_mtime(p: &Path) -> Option<f64> {
    fs::metadata(p).ok().map(|m| mtime_f64(&m))
}
