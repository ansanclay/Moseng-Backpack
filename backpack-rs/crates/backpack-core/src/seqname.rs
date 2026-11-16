//! Batch-renaming of image sequences (the Sequence Namer panel).
//!
//! A sequence is a run of frame files in one folder that share everything
//! but their frame number: `<prefix><digits>.<ext>`, e.g.
//! `261109_Sequence_in_fin_00123.exr`. A [`Rule`] rewrites the prefix — and,
//! if asked, the name of the folder holding the frames — by dropping whole
//! tokens (`261109`, `fin`) and/or replacing a piece of text; frame numbers
//! and extensions are never touched.
//!
//! Renaming is planned first ([`plan`]) so every problem — a name that is
//! already taken, two sequences ending up with the same name — is known
//! before a single file moves, and [`apply`] undoes what it did if a rename
//! fails half-way.
//!
//! No Python counterpart: this feature exists only in the Rust app.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// File types that count as frames.
pub const FRAME_EXTENSIONS: &[&str] = &["png", "exr"];

/// A name needs at least this many frames to be listed as a sequence.
pub const MIN_FRAMES: usize = 2;

const SEPARATORS: &[char] = &['_', '-', '.', ' '];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sequence {
    pub dir: PathBuf,
    /// Everything before the frame number, separators included (`shot_fin_`).
    pub prefix: String,
    /// Extension as written on disk, without the dot.
    pub ext: String,
    /// The frame numbers as written (`00123`), in ascending order.
    pub frames: Vec<String>,
}

impl Sequence {
    pub fn file_name(&self, frame: &str) -> String {
        format!("{}{frame}.{}", self.prefix, self.ext)
    }

    /// `prefix#####.ext` — one `#` per digit of the first frame.
    pub fn pattern(&self) -> String {
        let pad = self.frames.first().map_or(4, |f| f.len());
        format!("{}{}.{}", self.prefix, "#".repeat(pad), self.ext)
    }

    /// `1001–1240`
    pub fn range(&self) -> String {
        match (self.frames.first(), self.frames.last()) {
            (Some(a), Some(b)) if a != b => format!("{a}–{b}"),
            (Some(a), _) => a.clone(),
            _ => String::new(),
        }
    }
}

/// What to change in a name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    /// Tokens to drop, wherever they occur (compared exactly).
    pub remove: Vec<String>,
    /// Text to replace after the tokens are dropped (empty = nothing).
    pub find: String,
    pub replace: String,
}

/// `261109_Sequence_in_` → `[("261109","_"), ("Sequence","_"), ("in","_")]`:
/// each token with the separators that follow it. Leading separators come
/// back as a token with empty text.
pub fn tokens(name: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut in_sep = false;
    for c in name.chars() {
        let sep = SEPARATORS.contains(&c);
        match out.last_mut() {
            Some(last) if sep => {
                last.1.push(c);
                in_sep = true;
            }
            Some(last) if !in_sep => last.0.push(c),
            _ if sep => {
                out.push((String::new(), c.to_string()));
                in_sep = true;
            }
            _ => {
                out.push((c.to_string(), String::new()));
                in_sep = false;
            }
        }
    }
    out
}

impl Rule {
    pub fn is_noop(&self) -> bool {
        self.remove.is_empty() && self.find.is_empty()
    }

    /// Apply to a sequence prefix or a folder name.
    pub fn apply(&self, name: &str) -> String {
        let mut out = String::new();
        for (text, sep) in tokens(name) {
            if text.is_empty() || !self.remove.contains(&text) {
                out.push_str(&text);
                out.push_str(&sep);
            }
        }
        if self.find.is_empty() { out } else { out.replace(&self.find, &self.replace) }
    }
}

/// `name_0012` → (`name_`, `0012`); `None` without a trailing number.
fn split_frame(stem: &str) -> Option<(&str, &str)> {
    let digits = stem.chars().rev().take_while(char::is_ascii_digit).count();
    (digits > 0).then(|| stem.split_at(stem.len() - digits))
}

fn sequences_in(dir: &Path, out: &mut Vec<Sequence>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    // (prefix, lower-case extension) → (extension as written, frames)
    let mut groups: BTreeMap<(String, String), (String, Vec<String>)> = BTreeMap::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((stem, ext)) = name.rsplit_once('.') else { continue };
        if !FRAME_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
            continue;
        }
        let Some((prefix, frame)) = split_frame(stem) else { continue };
        let group = groups
            .entry((prefix.to_string(), ext.to_ascii_lowercase()))
            .or_insert_with(|| (ext.to_string(), Vec::new()));
        // Mixed-case extensions within one sequence can't be rebuilt from a
        // single `ext`; such stray files are left alone.
        if group.0 == ext {
            group.1.push(frame.to_string());
        }
    }
    for ((prefix, _), (ext, mut frames)) in groups {
        if frames.len() < MIN_FRAMES {
            continue;
        }
        frames.sort_by(|a, b| (a.trim_start_matches('0').len(), a).cmp(&(b.trim_start_matches('0').len(), b)));
        out.push(Sequence { dir: dir.to_path_buf(), prefix, ext, frames });
    }
}

/// The sequences in `root` and, with `subfolders`, in the folders directly
/// inside it (hidden folders are skipped).
pub fn find_sequences(root: &Path, subfolders: bool) -> Vec<Sequence> {
    let mut out = Vec::new();
    sequences_in(root, &mut out);
    if subfolders && let Ok(entries) = fs::read_dir(root) {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| e.path())
            .collect();
        dirs.sort();
        for dir in dirs {
            sequences_in(&dir, &mut out);
        }
    }
    out
}

/// Renames to carry out, and why they can't be (if they can't).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// (from, to) for every frame whose name changes.
    pub files: Vec<(PathBuf, PathBuf)>,
    /// (from, to) for folders, to be renamed after their files.
    pub folders: Vec<(PathBuf, PathBuf)>,
    /// Anything listed here blocks [`apply`].
    pub problems: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.folders.is_empty()
    }

    pub fn can_apply(&self) -> bool {
        !self.is_empty() && self.problems.is_empty()
    }
}

fn invalid_name(name: &str) -> bool {
    name.is_empty()
        || name.ends_with([' ', '.'])
        || name.chars().any(|c| c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

/// Work out what `rule` does to `sequences` (and, with `rename_folders`, to
/// the folders they are in). Nothing on disk is touched.
pub fn plan(sequences: &[&Sequence], rule: &Rule, rename_folders: bool) -> Plan {
    let mut plan = Plan::default();
    if rule.is_noop() {
        return plan;
    }
    let sources: HashSet<String> =
        sequences.iter().flat_map(|s| s.frames.iter().map(|f| key(&s.dir.join(s.file_name(f))))).collect();
    let mut targets: HashSet<String> = HashSet::new();
    for seq in sequences {
        let prefix = rule.apply(&seq.prefix);
        if prefix == seq.prefix {
            continue;
        }
        let renamed = Sequence { prefix, ..(*seq).clone() };
        if renamed.frames.first().is_some_and(|f| invalid_name(&renamed.file_name(f))) {
            plan.problems.push(format!("“{}” is not a valid file name", renamed.pattern()));
            continue;
        }
        let mut clash = false;
        for frame in &seq.frames {
            let (from, to) = (seq.dir.join(seq.file_name(frame)), seq.dir.join(renamed.file_name(frame)));
            // A new name is taken if another planned file gets it, or a file
            // that stays where it is already has it.
            clash |= !targets.insert(key(&to)) || (to.exists() && !sources.contains(&key(&to)));
            plan.files.push((from, to));
        }
        if clash {
            plan.problems.push(format!("“{}” already exists in {}", renamed.pattern(), seq.dir.display()));
        }
    }
    if rename_folders {
        let mut dirs: Vec<&Path> = sequences.iter().map(|s| s.dir.as_path()).collect();
        dirs.sort();
        dirs.dedup();
        // Deepest first, so a parent's rename never invalidates a child's path.
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for dir in dirs {
            let Some(name) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            let new_name = rule.apply(&name);
            // A folder name has no frame number after it: no dangling separator.
            let new_name = new_name.trim_end_matches(SEPARATORS).to_string();
            if new_name == name {
                continue;
            }
            let to = dir.with_file_name(&new_name);
            if invalid_name(&new_name) {
                plan.problems.push(format!("Folder “{name}” would get an invalid name"));
            } else if to.exists() && key(&to) != key(dir) {
                plan.problems
                    .push(format!("Folder “{new_name}” already exists in {}", to.parent().unwrap_or(dir).display()));
            } else {
                plan.folders.push((dir.to_path_buf(), to));
            }
        }
    }
    plan
}

/// Carry out a plan: files first, then folders. `progress(done, total)` is
/// called as it goes. If a rename fails, everything already renamed is put
/// back and the error is returned; on success, the number of renames.
pub fn apply(plan: &Plan, progress: &mut dyn FnMut(usize, usize)) -> Result<usize, String> {
    if !plan.problems.is_empty() {
        return Err(plan.problems.join("; "));
    }
    let all: Vec<&(PathBuf, PathBuf)> = plan.files.iter().chain(&plan.folders).collect();
    for (i, (from, to)) in all.iter().enumerate() {
        // Checked again at the last moment: the folder may have changed since planning.
        let taken = to.exists() && key(to) != key(from);
        let result = if taken {
            Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "the new name is taken"))
        } else {
            fs::rename(from, to)
        };
        if let Err(e) = result {
            for (from, to) in all[..i].iter().rev() {
                let _ = fs::rename(to, from);
            }
            return Err(format!("{}: {e} — nothing was renamed", from.display()));
        }
        progress(i + 1, all.len());
    }
    Ok(all.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, names: &[&str]) {
        fs::create_dir_all(dir).unwrap();
        for n in names {
            fs::write(dir.join(n), b"x").unwrap();
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    fn rule(remove: &[&str]) -> Rule {
        Rule { remove: remove.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn dropping_tokens_keeps_the_rest_and_the_frame_number() {
        let r = rule(&["261109", "fin"]);
        assert_eq!(r.apply("261109_Sequence_in_fin_"), "Sequence_in_");
        assert_eq!(r.apply("261109_Sequence_in_fin"), "Sequence_in_");
        assert_eq!(r.apply("shot-fin.v2."), "shot-v2.");
        // Whole tokens only.
        assert_eq!(r.apply("final_fine_"), "final_fine_");
        let swap = Rule { find: "_in_".into(), replace: "_out_".into(), ..Default::default() };
        assert_eq!(swap.apply("Sequence_in_"), "Sequence_out_");
        assert_eq!(tokens("__a_b"), vec![("".into(), "__".into()), ("a".into(), "_".into()), ("b".into(), "".into())]);
    }

    #[test]
    fn finds_sequences_and_ignores_everything_else() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        touch(root, &["a_0002.exr", "a_0001.exr", "a_0010.exr", "b.0001.PNG", "b.0002.PNG", "single_01.png"]);
        touch(root, &["notes.txt", "a_0001.jpg", "a_0002.jpg", "noframe.exr"]);
        touch(&root.join("sub"), &["c1.png", "c2.png", "c10.png"]);
        touch(&root.join(".hidden"), &["d1.png", "d2.png"]);

        let top = find_sequences(root, false);
        assert_eq!(top.len(), 2);
        assert_eq!(
            (top[0].prefix.as_str(), top[0].frames.as_slice()),
            ("a_", &["0001".into(), "0002".into(), "0010".into()][..])
        );
        assert_eq!((top[0].pattern(), top[0].range()), ("a_####.exr".to_string(), "0001–0010".to_string()));
        assert_eq!((top[1].prefix.as_str(), top[1].ext.as_str()), ("b.", "PNG"));

        let all = find_sequences(root, true);
        assert_eq!(all.len(), 3);
        // Unpadded numbers sort by value.
        assert_eq!(all[2].frames, vec!["1", "2", "10"]);
    }

    #[test]
    fn renames_files_and_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("261109_Sequence_in_fin");
        touch(&dir, &["261109_Sequence_in_fin_00123.exr", "261109_Sequence_in_fin_00124.exr", "readme.txt"]);
        let seqs = find_sequences(&dir, false);
        let p = plan(&seqs.iter().collect::<Vec<_>>(), &rule(&["261109", "fin"]), true);
        assert!(p.can_apply(), "{:?}", p.problems);
        assert_eq!((p.files.len(), p.folders.len()), (2, 1));
        let mut seen = Vec::new();
        assert_eq!(apply(&p, &mut |d, t| seen.push((d, t))), Ok(3));
        assert_eq!(seen.last(), Some(&(3, 3)));
        let new_dir = tmp.path().join("Sequence_in");
        assert_eq!(names(&new_dir), vec!["Sequence_in_00123.exr", "Sequence_in_00124.exr", "readme.txt"]);
        assert!(!dir.exists());
    }

    #[test]
    fn refuses_names_that_are_taken() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Dropping "fin" would land on the other sequence's files.
        touch(dir, &["shot_fin_01.png", "shot_fin_02.png", "shot_01.png", "shot_02.png"]);
        let seqs = find_sequences(dir, false);
        let fin: Vec<&Sequence> = seqs.iter().filter(|s| s.prefix == "shot_fin_").collect();
        let p = plan(&fin, &rule(&["fin"]), false);
        assert!(!p.can_apply());
        assert!(apply(&p, &mut |_, _| {}).is_err());
        assert_eq!(names(dir).len(), 4);
        assert!(dir.join("shot_fin_01.png").exists());

        // Two sequences collapsing into one name clash as well.
        touch(dir, &["x_a_1.exr", "x_a_2.exr", "x_b_1.exr", "x_b_2.exr"]);
        let seqs = find_sequences(dir, false);
        let xs: Vec<&Sequence> = seqs.iter().filter(|s| s.prefix.starts_with("x_")).collect();
        assert!(!plan(&xs, &rule(&["a", "b"]), false).can_apply());

        // Nothing to do is not an error, just an empty plan.
        assert!(plan(&xs, &Rule::default(), true).is_empty());
        assert!(plan(&xs, &rule(&["zzz"]), true).is_empty());
        // Characters Windows rejects are caught while planning.
        let bad = Rule { find: "x".into(), replace: "x:y".into(), ..Default::default() };
        assert!(!plan(&xs, &bad, false).can_apply());
    }

    #[test]
    fn a_failed_rename_is_rolled_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        touch(dir, &["s_fin_1.png", "s_fin_2.png"]);
        let seqs = find_sequences(dir, false);
        let p = plan(&seqs.iter().collect::<Vec<_>>(), &rule(&["fin"]), false);
        assert!(p.can_apply());
        // The second frame's new name gets taken after planning.
        touch(dir, &["s_2.png"]);
        assert!(apply(&p, &mut |_, _| {}).is_err());
        assert_eq!(names(dir), vec!["s_2.png", "s_fin_1.png", "s_fin_2.png"]);
    }
}
