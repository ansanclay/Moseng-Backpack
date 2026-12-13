//! Updates from GitHub Releases: Moseng's Backpack itself (the portable exe,
//! or the setup for an installed copy) and Moseng's Hassan (the Houdini
//! plugin's folder).
//!
//! A release is tagged `vMAJOR.MINOR.PATCH` and carries its files plus
//! `SHA256SUMS.txt` (`<sha256>  <file name>` per line):
//!
//! ```text
//! ansanclay/Moseng-Backpack       v0.2.0  MosengBackpack-0.2.0-windows-x64.exe  MosengBackpack-0.2.0-setup.exe  SHA256SUMS.txt
//! ansanclay/Backpack-for-Houdini  v0.2.0  MosengsHassan-0.2.0.zip               SHA256SUMS.txt
//! ```
//!
//! Only the latest stable release of the configured repo is followed (GitHub's
//! `/releases/latest` skips drafts and pre-releases). A file is fetched only
//! from that repo's own download URL, and is used only once its SHA-256
//! matches `SHA256SUMS.txt` (and GitHub's `digest` of the asset, when the API
//! gives one). Everything here blocks: callers run it on worker threads.
//!
//! Installing never touches the library, `settings.json`, the app's
//! `app.ron`, sidecars or previews: the exe is swapped beside itself (the
//! running one renamed aside, which Windows allows) — an installed one is
//! left to its setup — and Hassan's folder is
//! unpacked next to the old one and swapped by renaming (the previous
//! version stays as `.<folder>.old` until the next update).

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// GitHub's API.
pub const API: &str = "https://api.github.com";
/// Where GitHub serves release files for the default API.
const WEB: &str = "https://github.com";
/// The default repos.
pub const BACKPACK_REPO: &str = "ansanclay/Moseng-Backpack";
pub const HASSAN_REPO: &str = "ansanclay/Backpack-for-Houdini";
/// The checksum file every release carries.
pub const SUMS: &str = "SHA256SUMS.txt";
/// Largest file fetched (the exe is ~30 MB, Hassan a few MB).
const MAX_DOWNLOAD: u64 = 1 << 30;
const MAX_SUMS: u64 = 64 << 10;

// ── Versions ────────────────────────────────────────────────────────────────

/// A semantic version (`v` prefix and `+build` ignored).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// The pre-release part (`beta.1`), empty for a release.
    pub pre: String,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let t = text.trim();
        let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
        let t = t.split('+').next().unwrap_or(t);
        let (core, pre) = match t.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, p),
            Some(_) => return None,
            None => (t, ""),
        };
        let nums: Vec<u64> = core.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        let ok_pre = pre.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()));
        if !(2..=3).contains(&nums.len()) || (!pre.is_empty() && !ok_pre) {
            return None;
        }
        Some(Version { major: nums[0], minor: nums[1], patch: nums.get(2).copied().unwrap_or(0), pre: pre.into() })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre)?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        let core = (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if core != Ordering::Equal {
            return core;
        }
        // A release is newer than its pre-releases; identifiers compare as
        // numbers when both are, numbers before words, more after fewer.
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        let (a, b): (Vec<&str>, Vec<&str>) = (self.pre.split('.').collect(), other.pre.split('.').collect());
        for (x, y) in a.iter().zip(&b) {
            let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(m), Ok(n)) => m.cmp(&n),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                _ => x.cmp(y),
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        a.len().cmp(&b.len())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

// ── Releases ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    /// `browser_download_url`.
    pub url: String,
    pub size: u64,
    /// GitHub's `digest` (`sha256:<hex>`), when the API gives one.
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub name: String,
    /// The release notes (Markdown, shown as text).
    pub notes: String,
    /// The release's page on GitHub.
    pub page: String,
    pub assets: Vec<Asset>,
}

impl Release {
    /// A release from GitHub's JSON; `None` for drafts, pre-releases and tags
    /// that aren't versions.
    pub fn from_json(v: &Value) -> Option<Release> {
        if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
            return None;
        }
        let tag = v["tag_name"].as_str()?.to_string();
        let version = Version::parse(&tag)?;
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let assets = v["assets"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|a| {
                        Some(Asset {
                            name: a["name"].as_str()?.to_string(),
                            url: a["browser_download_url"].as_str()?.to_string(),
                            size: a["size"].as_u64().unwrap_or(0),
                            digest: a["digest"].as_str().map(str::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Release { tag, version, name: text("name"), notes: text("body"), page: text("html_url"), assets })
    }

    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

/// The Backpack exe a release carries for this platform (`None`: no build
/// for it).
pub fn backpack_asset(v: &Version) -> Option<String> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some(format!("MosengBackpack-{v}-windows-x64.exe"))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(format!("MosengBackpack-{v}-linux-x64"))
    } else {
        None
    }
}

/// The setup a release carries for an installed Backpack (`None`: no
/// installer for this platform).
pub fn setup_asset(v: &Version) -> Option<String> {
    if cfg!(all(windows, target_arch = "x86_64")) { Some(format!("MosengBackpack-{v}-setup.exe")) } else { None }
}

/// The Hassan zip a release carries.
pub fn hassan_asset(v: &Version) -> String {
    format!("MosengsHassan-{v}.zip")
}

/// `<sha256>  <name>` lines (sha256sum's text or `*binary` form) → name → hex.
pub fn parse_sums(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (hash, name) = line.trim().split_once(char::is_whitespace)?;
            let name = name.trim_start().trim_start_matches('*').trim();
            let ok = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) && !name.is_empty();
            ok.then(|| (name.to_string(), hash.to_ascii_lowercase()))
        })
        .collect()
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// `Ok` when `path`'s SHA-256 is `expected` (hex, any case).
pub fn verify(path: &Path, expected: &str) -> Result<(), String> {
    let got = sha256_file(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    if got.eq_ignore_ascii_case(expected.trim()) {
        Ok(())
    } else {
        Err(format!("checksum mismatch for {} (expected {expected}, got {got})", file_name(path)))
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// ── Fetching ────────────────────────────────────────────────────────────────

/// A repo's releases, from GitHub or (tests) another server with GitHub's
/// routes.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// `https://api.github.com`, or a test server's address.
    pub api: String,
    /// `owner/name`.
    pub repo: String,
}

impl Source {
    pub fn new(api: &str, repo: &str) -> Source {
        Source { api: api.trim().trim_end_matches('/').to_string(), repo: repo.trim().trim_matches('/').to_string() }
    }

    fn latest_url(&self) -> String {
        format!("{}/repos/{}/releases/latest", self.api, self.repo)
    }

    /// The only URL a release file may come from: the repo's own download
    /// link (GitHub then redirects to its file storage).
    pub fn download_url(&self, tag: &str, name: &str) -> String {
        let web = if self.api == API { WEB } else { self.api.as_str() };
        format!("{web}/{}/releases/download/{tag}/{name}", self.repo)
    }
}

/// `owner/name` as GitHub allows them.
pub fn valid_repo(repo: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    matches!(repo.split_once('/'), Some((owner, name)) if ok(owner) && ok(name) && name != "." && name != "..")
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .user_agent(concat!("MosengBackpack-updater/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn get(url: &str, accept: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    agent().get(url).header("Accept", accept).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => "not found (404)".to_string(),
        ureq::Error::StatusCode(403) => "GitHub refused (403: rate limit?) — try again later".to_string(),
        e => e.to_string(),
    })
}

/// The latest stable release of `src`'s repo.
pub fn latest(src: &Source) -> Result<Release, String> {
    if !valid_repo(&src.repo) {
        return Err(format!("“{}” is not a GitHub repo (owner/name)", src.repo));
    }
    let mut resp = get(&src.latest_url(), "application/vnd.github+json")
        .map_err(|e| if e.starts_with("not found") { format!("{} has no release yet", src.repo) } else { e })?;
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("GitHub's answer: {e}"))?;
    let tag = v["tag_name"].as_str().unwrap_or("?").to_string();
    Release::from_json(&v).ok_or_else(|| format!("the latest release ({tag}) is not tagged vMAJOR.MINOR.PATCH"))
}

/// Download `asset` of `release` to `dest` (only from the repo's download
/// URL); returns its SHA-256. `progress(done, total)` follows along.
pub fn download(
    src: &Source,
    release: &Release,
    asset: &Asset,
    dest: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<String, String> {
    let expected = src.download_url(&release.tag, &asset.name);
    if asset.url != expected {
        return Err(format!("{} is not served from {} — not downloaded", asset.name, src.repo));
    }
    let resp = get(&asset.url, "application/octet-stream")?;
    let total = asset.size;
    if total > MAX_DOWNLOAD {
        return Err(format!("{} is too large ({total} bytes)", asset.name));
    }
    let mut reader = resp.into_body().into_reader();
    let mut write = |dest: &Path| -> io::Result<(String, u64)> {
        let mut out = io::BufWriter::new(fs::File::create(dest)?);
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > MAX_DOWNLOAD || (total > 0 && done > total) {
                return Err(io::Error::other("the download is larger than announced"));
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            progress(done, total);
        }
        out.flush()?;
        Ok((format!("{:x}", hasher.finalize()), done))
    };
    match write(dest) {
        Ok((_, done)) if total > 0 && done != total => {
            let _ = fs::remove_file(dest);
            Err(format!("{} ended early ({done} of {total} bytes)", asset.name))
        }
        Ok((hash, _)) => Ok(hash),
        Err(e) => {
            let _ = fs::remove_file(dest);
            Err(format!("downloading {}: {e}", asset.name))
        }
    }
}

/// Download the release's `name` to `dest` and check it against the
/// release's `SHA256SUMS.txt` (and GitHub's digest). On any failure `dest`
/// is removed.
pub fn fetch_verified(
    src: &Source,
    release: &Release,
    name: &str,
    dest: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<(), String> {
    let asset = release.asset(name).ok_or_else(|| format!("release {} has no {name}", release.tag))?;
    let sums_asset =
        release.asset(SUMS).ok_or_else(|| format!("release {} has no {SUMS}: not verified", release.tag))?;
    if sums_asset.url != src.download_url(&release.tag, SUMS) {
        return Err(format!("{SUMS} is not served from {}", src.repo));
    }
    let mut resp = get(&sums_asset.url, "application/octet-stream")?;
    let text = resp.body_mut().with_config().limit(MAX_SUMS).read_to_string().map_err(|e| format!("{SUMS}: {e}"))?;
    let sums = parse_sums(&text);
    let expected = sums.get(name).ok_or_else(|| format!("{SUMS} has no line for {name}"))?.clone();
    if let Some(digest) = &asset.digest
        && let Some(hex) = digest.strip_prefix("sha256:")
        && !hex.eq_ignore_ascii_case(&expected)
    {
        return Err(format!("{SUMS} and GitHub disagree about {name}"));
    }
    let got = download(src, release, asset, dest, progress)?;
    if got.eq_ignore_ascii_case(&expected) {
        Ok(())
    } else {
        let _ = fs::remove_file(dest);
        Err(format!("checksum mismatch for {name} (expected {expected}, got {got}) — not installed"))
    }
}

// ── Swapping the Backpack exe ───────────────────────────────────────────────

/// True for an exe inside a cargo target folder (a development build: it is
/// told about releases but never replaced).
pub fn is_dev_build(exe: &Path) -> bool {
    exe.ancestors().skip(1).take(4).any(|d| d.join("CACHEDIR.TAG").is_file() || d.join(".rustc_info.json").is_file())
}

/// True for an exe the setup installed (its uninstaller beside it): it is
/// updated by running a newer setup, not by swapping the exe (Program Files
/// is not writable without administrator rights).
pub fn is_installed(exe: &Path) -> bool {
    exe.parent().is_some_and(|d| d.join("unins000.exe").is_file())
}

/// True for a binary the system package manager installed (`/usr/bin`, the
/// Arch package of `installer/linux/arch`): the package updates it, Backpack
/// never replaces it.
pub fn is_system_package(exe: &Path) -> bool {
    cfg!(unix) && exe.starts_with("/usr/")
}

/// Where a new exe is downloaded to: beside the running one (one volume, so
/// the swap is a rename).
pub fn staged_exe(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("{}.download", file_name(exe)))
}

fn old_exe(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("{}.old", file_name(exe)))
}

/// Put `new` in place of `exe`. The running exe is renamed aside to
/// `<exe>.old` (deleted at the next start); if the new one can't be moved in,
/// the old one goes back. On Unix the new file gets the old one's
/// permissions (a download is not executable).
pub fn swap_exe(exe: &Path, new: &Path) -> io::Result<()> {
    if !new.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is missing", new.display())));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(exe).map(|m| m.permissions().mode()).unwrap_or(0o755) | 0o111;
        fs::set_permissions(new, fs::Permissions::from_mode(mode))?;
    }
    let mut old = old_exe(exe);
    if old.exists() && fs::remove_file(&old).is_err() {
        // Still in use (an older copy still running): another name.
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        old = exe.with_file_name(format!("{}.old{}", file_name(exe), stamp.as_millis()));
    }
    fs::rename(exe, &old)?;
    if let Err(e) = fs::rename(new, exe) {
        fs::rename(&old, exe)?;
        return Err(e);
    }
    Ok(())
}

/// Remove what updates leave beside `exe` (`<exe>.old*`, a stale
/// `<exe>.download`). Files still in use stay for next time.
pub fn clean_after_update(exe: &Path) {
    let (Some(dir), name) = (exe.parent(), file_name(exe)) else { return };
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with(&format!("{name}.old")) || n == format!("{name}.download") {
            let _ = fs::remove_file(e.path());
        }
    }
}

// ── Installing Moseng's Hassan ──────────────────────────────────────────────

/// The version in a Hassan folder's `package.json`.
pub fn hassan_version(folder: &Path) -> Option<Version> {
    let text = fs::read_to_string(folder.join("package.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    Version::parse(v["version"].as_str()?)
}

/// A git working tree (updated with git, never by unpacking over it).
pub fn is_git_checkout(folder: &Path) -> bool {
    folder.join(".git").exists()
}

fn looks_like_hassan(folder: &Path) -> bool {
    folder.join("package.json").is_file() && folder.join("python3.11libs").join("hassan_hou").is_dir()
}

/// What Backpack knows about a Hassan folder.
#[derive(Clone, Debug, PartialEq)]
pub enum HassanFolder {
    /// Not set in the settings.
    Unset,
    /// Doesn't exist yet: the update installs it.
    Missing,
    /// Exists but isn't a Hassan install (nothing is written there).
    Foreign,
    /// A git checkout of Hassan (notified only).
    Git(Option<Version>),
    Installed(Option<Version>),
}

pub fn probe_hassan(folder: &Path) -> HassanFolder {
    if folder.as_os_str().is_empty() {
        HassanFolder::Unset
    } else if !folder.exists() || fs::read_dir(folder).map(|mut d| d.next().is_none()).unwrap_or(false) {
        HassanFolder::Missing
    } else if is_git_checkout(folder) {
        HassanFolder::Git(hassan_version(folder))
    } else if looks_like_hassan(folder) {
        HassanFolder::Installed(hassan_version(folder))
    } else {
        HassanFolder::Foreign
    }
}

/// Unpack `zip` (zip-slip safe) into `into`.
fn unzip(zip: &Path, into: &Path) -> Result<(), String> {
    let file = fs::File::open(zip).map_err(|e| format!("opening {}: {e}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|e| format!("reading the zip: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("reading the zip: {e}"))?;
        let rel = entry.enclosed_name().ok_or_else(|| "the zip has a path outside its folder".to_string())?;
        let out = into.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut f = fs::File::create(&out).map_err(|e| format!("writing {}: {e}", out.display()))?;
        io::copy(&mut entry, &mut f).map_err(|e| format!("writing {}: {e}", out.display()))?;
    }
    Ok(())
}

/// Install the release zip into `folder` (the folder Houdini's package file
/// points to). It is unpacked beside it (`.<folder>.new`), checked (a Hassan
/// of version `expected`), and swapped in by renaming; the previous version
/// is kept as `.<folder>.old`. A git checkout or a folder that isn't Hassan
/// is left alone.
pub fn install_hassan(zip: &Path, folder: &Path, expected: &Version) -> Result<(), String> {
    match probe_hassan(folder) {
        HassanFolder::Unset => return Err("no Hassan folder is set".into()),
        HassanFolder::Git(_) => {
            return Err(format!("{} is a git checkout — update it with git pull", folder.display()));
        }
        HassanFolder::Foreign => {
            return Err(format!("{} is not a Moseng's Hassan folder — nothing was changed", folder.display()));
        }
        HassanFolder::Missing | HassanFolder::Installed(_) => {}
    }
    let parent = folder.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("the Hassan folder has no parent")?;
    let name = file_name(folder);
    fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    let staging = parent.join(format!(".{name}.new"));
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|e| format!("removing {}: {e}", staging.display()))?;
    }
    let result = (|| {
        unzip(zip, &staging)?;
        // The zip has one top folder (`Moseng_Hassan/…`) or the files themselves.
        let children: Vec<PathBuf> =
            fs::read_dir(&staging).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
        let root = match children.as_slice() {
            [only] if only.is_dir() && !looks_like_hassan(&staging) => only.clone(),
            _ => staging.clone(),
        };
        match hassan_version(&root) {
            Some(v) if v == *expected && looks_like_hassan(&root) => {}
            Some(v) => return Err(format!("the zip holds Hassan {v}, not {expected} — nothing was changed")),
            None => return Err("the zip is not a Moseng's Hassan release — nothing was changed".into()),
        }
        swap_folder(&root, folder)
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

/// Move `new` to `folder`, the old `folder` (if any) to `.<folder>.old`,
/// putting it back if the move fails.
fn swap_folder(new: &Path, folder: &Path) -> Result<(), String> {
    let busy =
        |e: io::Error| format!("{e} — close Houdini (or what has files open in {}) and try again", folder.display());
    if !folder.exists() {
        return fs::rename(new, folder).map_err(busy);
    }
    if fs::read_dir(folder).map(|mut d| d.next().is_none()).unwrap_or(false) {
        fs::remove_dir(folder).map_err(busy)?;
        return fs::rename(new, folder).map_err(busy);
    }
    let parent = folder.parent().unwrap_or(Path::new("."));
    let mut old = parent.join(format!(".{}.old", file_name(folder)));
    if old.exists() && fs::remove_dir_all(&old).is_err() {
        old = parent.join(format!(".{}.old{}", file_name(folder), std::process::id()));
    }
    fs::rename(folder, &old).map_err(busy)?;
    if let Err(e) = fs::rename(new, folder) {
        let _ = fs::rename(&old, folder);
        return Err(busy(e));
    }
    Ok(())
}

/// What Backpack tells Moseng's Hassan in Houdini after updating it.
pub fn hassan_updated_payload(version: &Version, folder: &Path) -> Value {
    json!({
        "version": 1,
        "action": "hassan_updated",
        "hassan_version": version.to_string(),
        "path": folder.to_string_lossy().replace('\\', "/"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(v("v0.2.0"), Version { major: 0, minor: 2, patch: 0, pre: String::new() });
        assert_eq!(v("1.4"), v("1.4.0"));
        assert_eq!(v("V1.2.3+build.7"), v("1.2.3"));
        assert_eq!(v("0.2.0-beta.1").to_string(), "0.2.0-beta.1");
        for bad in ["", "beta-1", "v1", "1.2.3.4", "1.x.0", "1.2.3-", "1.2.3-be ta", "1.2.3-a..b"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        let order = [
            "0.1.0",
            "0.1.1",
            "0.2.0-alpha",
            "0.2.0-alpha.1",
            "0.2.0-alpha.beta",
            "0.2.0-beta.2",
            "0.2.0-beta.11",
            "0.2.0-rc.1",
            "0.2.0",
            "0.10.0",
            "1.0.0",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert!(v("v0.2.0") > v("0.1.9"));
        assert_eq!(v("v0.2.0").cmp(&v("0.2.0")), std::cmp::Ordering::Equal);
    }

    fn release_json(tag: &str, base: &str, repo: &str, names: &[&str]) -> Value {
        let assets: Vec<Value> = names
            .iter()
            .map(|n| json!({"name": n, "size": 0, "browser_download_url": format!("{base}/{repo}/releases/download/{tag}/{n}")}))
            .collect();
        json!({"tag_name": tag, "name": format!("Release {tag}"), "body": "notes", "draft": false,
               "prerelease": false, "html_url": format!("{base}/{repo}/releases/tag/{tag}"), "assets": assets})
    }

    #[test]
    fn releases_and_asset_pick() {
        let j = release_json("v0.2.0", WEB, BACKPACK_REPO, &["MosengBackpack-0.2.0-windows-x64.exe", SUMS]);
        let r = Release::from_json(&j).unwrap();
        assert_eq!(r.version, v("0.2.0"));
        assert_eq!(r.notes, "notes");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(backpack_asset(&r.version).unwrap(), "MosengBackpack-0.2.0-linux-x64");
            assert_eq!(setup_asset(&r.version), None);
        }
        if cfg!(all(windows, target_arch = "x86_64")) {
            let name = backpack_asset(&r.version).unwrap();
            assert_eq!(r.asset(&name).unwrap().url, Source::new(API, BACKPACK_REPO).download_url("v0.2.0", &name));
            // Another version's file is not picked.
            assert!(r.asset(&backpack_asset(&v("0.2.1")).unwrap()).is_none());
        }
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(setup_asset(&v("0.2.0")).unwrap(), "MosengBackpack-0.2.0-setup.exe");
        }
        assert_eq!(hassan_asset(&v("v1.0.0")), "MosengsHassan-1.0.0.zip");
        let mut draft = j.clone();
        draft["draft"] = json!(true);
        assert_eq!(Release::from_json(&draft), None);
        let mut pre = j.clone();
        pre["prerelease"] = json!(true);
        assert_eq!(Release::from_json(&pre), None);
        let mut odd = j;
        odd["tag_name"] = json!("beta-1");
        assert_eq!(Release::from_json(&odd), None);
    }

    #[test]
    fn repos_and_download_urls() {
        assert!(valid_repo("ansanclay/Backpack-for-Houdini"));
        for bad in ["", "ansanclay", "a/b/c", "a/..", "a b/c", "/x", "x/"] {
            assert!(!valid_repo(bad), "{bad}");
        }
        assert_eq!(
            Source::new(API, "o/r").download_url("v1.0.0", "a.zip"),
            "https://github.com/o/r/releases/download/v1.0.0/a.zip"
        );
        assert_eq!(
            Source::new("http://127.0.0.1:9/", "o/r").download_url("v1.0.0", "a.zip"),
            "http://127.0.0.1:9/o/r/releases/download/v1.0.0/a.zip"
        );
    }

    #[test]
    fn sums_and_verification() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("a.bin");
        fs::write(&f, b"hello").unwrap();
        let hex = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert_eq!(sha256_file(&f).unwrap(), hex);
        let sums = parse_sums(&format!("{}  a.bin\r\n{hex} *b.bin\n# comment\nshort c.bin\n\n", hex.to_uppercase()));
        assert_eq!(sums.len(), 2);
        assert_eq!(sums["a.bin"], hex);
        assert_eq!(sums["b.bin"], hex);
        assert!(verify(&f, hex).is_ok());
        assert!(verify(&f, &hex.to_uppercase()).is_ok());
        assert!(verify(&f, &hex.replace('2', "3")).unwrap_err().contains("checksum mismatch"));
    }

    /// GitHub's routes on a loopback port: path → body (404 otherwise).
    fn fake_github(routes: Vec<(String, Vec<u8>)>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(path.clone());
                let (status, body) = match routes.iter().find(|(p, _)| *p == path) {
                    Some((_, body)) => ("200 OK", body.clone()),
                    None => ("404 Not Found", b"{}".to_vec()),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        (base, seen)
    }

    fn serve_release(tag: &str, repo: &str, files: &[(&str, Vec<u8>)], sums: Option<String>) -> (Source, Release) {
        let names: Vec<&str> = files.iter().map(|(n, _)| *n).chain(sums.as_ref().map(|_| SUMS)).collect();
        let mut routes = Vec::new();
        for (n, data) in files {
            routes.push((format!("/{repo}/releases/download/{tag}/{n}"), data.clone()));
        }
        if let Some(s) = &sums {
            routes.push((format!("/{repo}/releases/download/{tag}/{SUMS}"), s.clone().into_bytes()));
        }
        // The release JSON (with sizes) points at the server's address.
        let (files_base, _) = fake_github(routes);
        let mut j = release_json(tag, &files_base, repo, &names);
        for a in j["assets"].as_array_mut().unwrap() {
            let size = files.iter().find(|(n, _)| *n == a["name"]).map(|(_, d)| d.len()).unwrap_or(0);
            a["size"] = json!(size);
        }
        let src = Source::new(&files_base, repo);
        (src, Release::from_json(&j).unwrap())
    }

    #[test]
    fn latest_release_from_a_fake_github() {
        let j = release_json("v0.3.0", "http://x", "o/r", &[SUMS]);
        let (base, seen) = fake_github(vec![("/repos/o/r/releases/latest".into(), j.to_string().into_bytes())]);
        let r = latest(&Source::new(&base, "o/r")).unwrap();
        assert_eq!(r.tag, "v0.3.0");
        assert_eq!(seen.lock().unwrap()[0], "/repos/o/r/releases/latest");
        assert!(latest(&Source::new(&base, "o/none")).unwrap_err().contains("no release yet"));
        assert!(latest(&Source::new(&base, "not a repo")).unwrap_err().contains("not a GitHub repo"));
    }

    #[test]
    fn download_is_verified() {
        let exe = b"new exe bytes".to_vec();
        let name = "MosengBackpack-0.2.0-windows-x64.exe";
        let hex = format!("{:x}", Sha256::digest(&exe));
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("got.download");
        let (src, release) = serve_release("v0.2.0", "o/r", &[(name, exe.clone())], Some(format!("{hex}  {name}\n")));
        let calls = std::sync::atomic::AtomicU64::new(0);
        fetch_verified(&src, &release, name, &dest, &|done, total| {
            assert!(done <= total);
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), exe);
        assert!(calls.load(std::sync::atomic::Ordering::Relaxed) > 0);

        // A wrong checksum: refused, nothing left behind.
        fs::remove_file(&dest).unwrap();
        let bad = hex.replace(&hex[..4], "0000");
        let (src, release) = serve_release("v0.2.0", "o/r", &[(name, exe.clone())], Some(format!("{bad}  {name}\n")));
        assert!(fetch_verified(&src, &release, name, &dest, &|_, _| {}).unwrap_err().contains("checksum mismatch"));
        assert!(!dest.exists());

        // No SHA256SUMS.txt: refused before downloading.
        let (src, release) = serve_release("v0.2.0", "o/r", &[(name, exe.clone())], None);
        assert!(fetch_verified(&src, &release, name, &dest, &|_, _| {}).unwrap_err().contains("not verified"));

        // GitHub's digest disagreeing with the sums file: refused.
        let (src, mut release) =
            serve_release("v0.2.0", "o/r", &[(name, exe.clone())], Some(format!("{hex}  {name}\n")));
        release.assets[0].digest = Some(format!("sha256:{bad}"));
        assert!(fetch_verified(&src, &release, name, &dest, &|_, _| {}).unwrap_err().contains("disagree"));

        // A file from anywhere but the repo's download URL: refused.
        let (src, mut release) = serve_release("v0.2.0", "o/r", &[(name, exe)], Some(format!("{hex}  {name}\n")));
        release.assets[0].url = format!("{}/evil/r/releases/download/v0.2.0/{name}", src.api);
        assert!(fetch_verified(&src, &release, name, &dest, &|_, _| {}).unwrap_err().contains("not served from"));
        assert!(!dest.exists());
    }

    #[test]
    fn exe_swap_and_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("Moseng Backpack.exe");
        fs::write(&exe, b"old").unwrap();
        let new = staged_exe(&exe);
        assert_eq!(file_name(&new), "Moseng Backpack.exe.download");
        fs::write(&new, b"new").unwrap();
        swap_exe(&exe, &new).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(old_exe(&exe)).unwrap(), b"old");
        assert!(!new.exists());
        // Nothing staged: the exe stays.
        assert!(swap_exe(&exe, &new).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        // A second update replaces the leftover .old.
        fs::write(&new, b"newer").unwrap();
        swap_exe(&exe, &new).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"newer");
        fs::write(&new, b"stale").unwrap();
        clean_after_update(&exe);
        let left: Vec<String> =
            fs::read_dir(tmp.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, vec!["Moseng Backpack.exe".to_string()]);
    }

    /// Windows lets a running exe be renamed: swap one while it runs.
    #[cfg(windows)]
    #[test]
    fn exe_swap_while_running() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("app.exe");
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        fs::copy(system.join("System32").join("cmd.exe"), &exe).unwrap();
        let mut child = std::process::Command::new(&exe)
            .args(["/c", "ping", "-n", "4", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none(), "still running");
        let new = staged_exe(&exe);
        fs::write(&new, b"new").unwrap();
        swap_exe(&exe, &new).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        child.wait().unwrap();
        clean_after_update(&exe);
        assert!(!old_exe(&exe).exists());
    }

    /// Linux lets a running binary be renamed too; the new one is executable.
    #[cfg(unix)]
    #[test]
    fn exe_swap_while_running_unix() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("MosengBackpack");
        fs::copy("/bin/sleep", &exe).unwrap();
        let mut child = std::process::Command::new(&exe).arg("1").spawn().unwrap();
        let new = staged_exe(&exe);
        fs::write(&new, b"new").unwrap();
        swap_exe(&exe, &new).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_ne!(fs::metadata(&exe).unwrap().permissions().mode() & 0o111, 0, "executable");
        child.wait().unwrap();
        clean_after_update(&exe);
        assert!(!old_exe(&exe).exists());
    }

    #[test]
    fn dev_builds_are_recognised() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir_all(target.join("release").join("deps")).unwrap();
        fs::write(target.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
        assert!(is_dev_build(&target.join("release").join("backpack-app.exe")));
        assert!(is_dev_build(&target.join("release").join("deps").join("t.exe")));
        assert!(!is_dev_build(&tmp.path().join("Moseng Backpack").join("backpack.exe")));
    }

    #[test]
    fn system_packages_are_recognised() {
        assert_eq!(is_system_package(Path::new("/usr/bin/moseng-backpack")), cfg!(unix));
        assert!(!is_system_package(Path::new("/home/me/.local/bin/moseng-backpack")));
    }

    #[test]
    fn installed_copies_are_recognised() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("MosengBackpack.exe");
        fs::write(&exe, "exe").unwrap();
        assert!(!is_installed(&exe));
        fs::write(tmp.path().join("unins000.exe"), "uninstaller").unwrap();
        assert!(is_installed(&exe));
    }

    fn hassan_zip(path: &Path, version: &str, top: Option<&str>, extra: &[(&str, &str)]) {
        use zip::write::SimpleFileOptions;
        let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let p = |rel: &str| top.map(|t| format!("{t}/{rel}")).unwrap_or(rel.into());
        let files = [
            ("package.json", format!("{{\n    \"label\": \"Moseng's Hassan\",\n    \"version\": \"{version}\"\n}}\n")),
            ("python3.11libs/hassan_hou/__init__.py", "# hassan\n".into()),
            ("otls/hassan_cache.hda", "hda".into()),
        ];
        for (rel, text) in files.iter().map(|(r, t)| (*r, t.as_str())).chain(extra.iter().copied()) {
            w.start_file(p(rel), SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    fn fake_install(folder: &Path, version: &str) {
        fs::create_dir_all(folder.join("python3.11libs").join("hassan_hou")).unwrap();
        fs::write(folder.join("package.json"), format!("{{\"version\": \"{version}\"}}")).unwrap();
        fs::write(folder.join("python3.11libs").join("hassan_hou").join("__init__.py"), "# old").unwrap();
        fs::write(folder.join("local_note.txt"), "mine").unwrap();
    }

    #[test]
    fn hassan_install_and_update() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("MosengsHassan-0.2.0.zip");
        hassan_zip(&zip, "0.2.0", Some("Moseng_Hassan"), &[]);
        let folder = tmp.path().join("HOU").join("Moseng_Hassan");
        assert_eq!(probe_hassan(Path::new("")), HassanFolder::Unset);
        assert_eq!(probe_hassan(&folder), HassanFolder::Missing);

        // A first install.
        install_hassan(&zip, &folder, &v("0.2.0")).unwrap();
        assert_eq!(probe_hassan(&folder), HassanFolder::Installed(Some(v("0.2.0"))));
        assert!(folder.join("otls").join("hassan_cache.hda").is_file());

        // An update over an older install (a zip without a top folder): the
        // previous version is kept beside it, no staging is left.
        fs::remove_dir_all(&folder).unwrap();
        fake_install(&folder, "0.1.0");
        let flat = tmp.path().join("flat.zip");
        hassan_zip(&flat, "0.2.0", None, &[]);
        install_hassan(&flat, &folder, &v("0.2.0")).unwrap();
        assert_eq!(hassan_version(&folder), Some(v("0.2.0")));
        let old = folder.with_file_name(".Moseng_Hassan.old");
        assert_eq!(hassan_version(&old), Some(v("0.1.0")));
        assert!(old.join("local_note.txt").is_file());
        assert!(!folder.with_file_name(".Moseng_Hassan.new").exists());

        // Updating again replaces the kept previous version.
        let next = tmp.path().join("next.zip");
        hassan_zip(&next, "0.3.0", Some("Moseng_Hassan"), &[]);
        install_hassan(&next, &folder, &v("0.3.0")).unwrap();
        assert_eq!(hassan_version(&folder), Some(v("0.3.0")));
        assert_eq!(hassan_version(&old), Some(v("0.2.0")));
    }

    #[test]
    fn hassan_install_refuses_and_leaves_things_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("h.zip");
        hassan_zip(&zip, "0.2.0", Some("Moseng_Hassan"), &[]);

        // A git checkout: only told.
        let git = tmp.path().join("git").join("Moseng_Hassan");
        fake_install(&git, "0.1.0");
        fs::create_dir(git.join(".git")).unwrap();
        assert_eq!(probe_hassan(&git), HassanFolder::Git(Some(v("0.1.0"))));
        assert!(install_hassan(&zip, &git, &v("0.2.0")).unwrap_err().contains("git checkout"));
        assert_eq!(hassan_version(&git), Some(v("0.1.0")));

        // Some other folder: untouched.
        let other = tmp.path().join("Documents");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("letter.txt"), "x").unwrap();
        assert_eq!(probe_hassan(&other), HassanFolder::Foreign);
        assert!(install_hassan(&zip, &other, &v("0.2.0")).is_err());
        assert!(other.join("letter.txt").is_file());
        assert!(!other.join("package.json").exists());

        // The zip holds another version: nothing changes.
        let folder = tmp.path().join("ok").join("Moseng_Hassan");
        fake_install(&folder, "0.1.0");
        assert!(install_hassan(&zip, &folder, &v("0.2.1")).unwrap_err().contains("not 0.2.1"));
        assert_eq!(hassan_version(&folder), Some(v("0.1.0")));
        assert!(!folder.with_file_name(".Moseng_Hassan.new").exists());

        // A zip reaching outside its folder: refused, nothing written outside.
        let evil = tmp.path().join("evil.zip");
        hassan_zip(&evil, "0.2.0", None, &[("../../escaped.txt", "x")]);
        assert!(install_hassan(&evil, &folder, &v("0.2.0")).unwrap_err().contains("outside"));
        assert!(!tmp.path().join("escaped.txt").exists());
        assert_eq!(hassan_version(&folder), Some(v("0.1.0")));
    }

    #[test]
    fn houdini_hears_of_the_update() {
        let p = hassan_updated_payload(&v("0.2.0"), Path::new("J:\\HOU\\Moseng_Hassan"));
        assert_eq!(p["action"], "hassan_updated");
        assert_eq!(p["hassan_version"], "0.2.0");
        assert_eq!(p["path"], "J:/HOU/Moseng_Hassan");
    }
}
