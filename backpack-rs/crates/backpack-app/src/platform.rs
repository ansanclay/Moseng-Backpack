//! OS helpers: the drive list for Settings (port of
//! `platform_utils.get_available_drives`), the local clock, the Recycle Bin /
//! Trash. On Windows a "drive" is a letter (`D`); on Linux it is a mount
//! point (`/run/media/me/PLAY`). Settings keep it in `drive_letter` either way.

use std::path::{Path, PathBuf};

pub struct DriveInfo {
    /// The drive letter (Windows) or mount point (Linux).
    pub letter: String,
    pub label: String,
    pub free_gb: f64,
    pub has_library: bool,
}

impl DriveInfo {
    /// `D: [Label] - 812.4GB free (DB)` — the Python dialog's wording.
    pub fn display_name(&self) -> String {
        let label = if self.label.is_empty() { String::new() } else { format!(" [{}]", self.label) };
        let db = if self.has_library { " (DB)" } else { "" };
        format!("{}{label} - {:.1}GB free{db}", drive_text(&self.letter), self.free_gb)
    }
}

/// A drive as Settings stores it, for display: `D:` or `/mnt/library`.
pub fn drive_text(drive: &str) -> String {
    if cfg!(windows) { format!("{drive}:") } else { drive.to_string() }
}

/// The drive as typed / stored, cleaned: `D:` → `D`; a path keeps its form.
pub fn normalize_drive(drive: &str) -> String {
    let d = drive.trim();
    if cfg!(windows) { d.trim_end_matches(':').to_string() } else { d.to_string() }
}

/// The library folder on a drive: `D:\BACKPACK`, or `<mount>/BACKPACK`.
pub fn library_root(drive: &str) -> PathBuf {
    if cfg!(windows) { PathBuf::from(format!("{drive}:\\BACKPACK")) } else { Path::new(drive).join("BACKPACK") }
}

/// Fixed, removable and network drives, A–Z.
#[cfg(windows)]
pub fn available_drives() -> Vec<DriveInfo> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    const REMOTE: u32 = 4;
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for (i, letter) in ('A'..='Z').enumerate() {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{letter}:\\");
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the calls;
        // the out-pointers refer to live locals / a buffer of the stated size.
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if ![REMOVABLE, FIXED, REMOTE].contains(&kind) {
            continue;
        }
        let (mut total, mut free) = (0u64, 0u64);
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), std::ptr::null_mut(), &mut total, &mut free) };
        let mut name = [0u16; 256];
        let ok = unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        out.push(DriveInfo {
            letter: letter.to_string(),
            label: if ok != 0 { String::from_utf16_lossy(&name[..len]) } else { String::new() },
            free_gb: free as f64 / (1024.0 * 1024.0 * 1024.0),
            has_library: Path::new(&root).join("BACKPACK").is_dir(),
        });
    }
    out
}

/// Mount points that can hold a library: `/`, `/home`, removable media
/// (`/run/media`, `/media`), `/mnt/*` and network shares — no pseudo or
/// system file systems.
#[cfg(unix)]
pub fn available_drives() -> Vec<DriveInfo> {
    let Ok(mounts) = std::fs::read_to_string("/proc/self/mounts") else { return Vec::new() };
    let mut out: Vec<DriveInfo> = Vec::new();
    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let (Some(_dev), Some(point), Some(fs)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let point = unescape_mount(point);
        if !is_storage_mount(&point, fs) || out.iter().any(|d| d.letter == point) {
            continue;
        }
        let path = Path::new(&point);
        let Some(free) = free_bytes(path) else { continue };
        out.push(DriveInfo {
            label: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            free_gb: free as f64 / (1024.0 * 1024.0 * 1024.0),
            has_library: path.join("BACKPACK").is_dir(),
            letter: point,
        });
    }
    out.sort_by(|a, b| a.letter.cmp(&b.letter));
    out
}

/// `/proc/mounts` writes spaces, tabs and backslashes as octal `\040` etc.
#[cfg(unix)]
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(unix)]
fn is_storage_mount(point: &str, fs: &str) -> bool {
    const NETWORK: &[&str] = &["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs", "fuse.rclone", "9p"];
    const PSEUDO: &[&str] = &[
        "proc",
        "sysfs",
        "devtmpfs",
        "devpts",
        "tmpfs",
        "cgroup",
        "cgroup2",
        "securityfs",
        "pstore",
        "bpf",
        "debugfs",
        "tracefs",
        "configfs",
        "fusectl",
        "mqueue",
        "hugetlbfs",
        "autofs",
        "efivarfs",
        "binfmt_misc",
        "ramfs",
        "squashfs",
        "overlay",
        "nsfs",
        "fuse.portal",
        "fuse.gvfsd-fuse",
    ];
    if PSEUDO.contains(&fs) {
        return false;
    }
    let user =
        point == "/" || point == "/home" || ["/run/media/", "/media/", "/mnt/"].iter().any(|p| point.starts_with(p));
    user || NETWORK.contains(&fs)
}

#[cfg(unix)]
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c` is a NUL-terminated path; statvfs only writes `st`.
    let st = unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return None;
        }
        st
    };
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

/// Local broken-down time for seconds since 1970.
#[cfg(unix)]
fn local_tm(secs: i64) -> libc::tm {
    let t = secs as libc::time_t;
    // SAFETY: localtime_r only reads `t` and writes `tm`.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

#[cfg(unix)]
fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Local wall-clock time as `HH:MM:SS`.
#[cfg(windows)]
pub fn local_hms() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime only writes the SYSTEMTIME it is given.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

#[cfg(unix)]
pub fn local_hms() -> String {
    let t = local_tm(now_secs());
    format!("{:02}:{:02}:{:02}", t.tm_hour, t.tm_min, t.tm_sec)
}

/// The local wall clock as `deadline::civil` seconds (Deadline's times are
/// local).
#[cfg(windows)]
pub fn local_civil() -> i64 {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime only writes the SYSTEMTIME it is given.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    backpack_core::deadline::civil(
        t.wYear as i64,
        t.wMonth as u32,
        t.wDay as u32,
        t.wHour as u32,
        t.wMinute as u32,
        t.wSecond as u32,
    )
}

#[cfg(unix)]
pub fn local_civil() -> i64 {
    let t = local_tm(now_secs());
    backpack_core::deadline::civil(
        t.tm_year as i64 + 1900,
        t.tm_mon as u32 + 1,
        t.tm_mday as u32,
        t.tm_hour as u32,
        t.tm_min as u32,
        t.tm_sec as u32,
    )
}

/// Seconds since 1970 (UTC) as local `YYYY-MM-DD HH:MM`.
#[cfg(windows)]
pub fn local_datetime(epoch: f64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    if epoch <= 0.0 {
        return String::new();
    }
    // FILETIME counts 100 ns ticks since 1601.
    let ticks = ((epoch + 11_644_473_600.0) * 10_000_000.0) as u64;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    // SAFETY: both calls only write the SYSTEMTIMEs they are given.
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
        {
            return String::new();
        }
        format!("{:04}-{:02}-{:02} {:02}:{:02}", local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute)
    }
}

#[cfg(unix)]
pub fn local_datetime(epoch: f64) -> String {
    if epoch <= 0.0 {
        return String::new();
    }
    let t = local_tm(epoch as i64);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min)
}

/// Move files and folders to the Recycle Bin in one undoable operation.
/// On a drive without a Recycle Bin, Windows asks before deleting for good.
#[cfg(windows)]
pub fn recycle(paths: &[std::path::PathBuf]) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    if paths.is_empty() {
        return Ok(());
    }
    // A double-NUL-terminated list of absolute paths.
    let mut from: Vec<u16> = Vec::new();
    for p in paths {
        let abs = std::path::absolute(p).unwrap_or_else(|_| p.clone());
        from.extend(abs.as_os_str().encode_wide());
        from.push(0);
    }
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    // SAFETY: `op` points at `from`, which outlives the call.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        Err(format!("the shell reported error 0x{code:X}"))
    } else if op.fAnyOperationsAborted != 0 {
        Err("cancelled".into())
    } else {
        Ok(())
    }
}

/// Move files and folders to the desktop's Trash (freedesktop.org spec, the
/// one Dolphin / Nautilus show and restore from).
#[cfg(target_os = "linux")]
pub fn recycle(paths: &[std::path::PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    trash::delete_all(paths).map_err(|e| e.to_string())
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn recycle(paths: &[std::path::PathBuf]) -> Result<(), String> {
    for p in paths {
        let r = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        r.map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// Let whichever process runs the app window take the foreground (the
/// hand-off from a second launch, see `instance.rs`).
#[cfg(windows)]
pub fn allow_foreground() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    // SAFETY: plain Win32 call without pointers.
    unsafe {
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

#[cfg(not(windows))]
pub fn allow_foreground() {}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn mount_points_and_library_roots() {
        assert_eq!(super::unescape_mount(r"/run/media/me/My\040Disk"), "/run/media/me/My Disk");
        assert_eq!(super::unescape_mount(r"/mnt/a\134b"), r"/mnt/a\b");
        assert!(super::is_storage_mount("/run/media/me/PLAY", "ntfs3"));
        assert!(super::is_storage_mount("/srv/share", "cifs"));
        assert!(!super::is_storage_mount("/run/user/1000", "tmpfs"));
        assert!(!super::is_storage_mount("/boot", "vfat"));
        assert_eq!(super::library_root("/mnt/lib"), std::path::Path::new("/mnt/lib/BACKPACK"));
        assert_eq!(super::normalize_drive(" /mnt/lib "), "/mnt/lib");
        assert_eq!(super::local_datetime(0.0), "");
    }

    /// Touches the real Recycle Bin, so it only runs when asked:
    /// `cargo test -p backpack-app recycle -- --ignored`.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn recycle_moves_files_and_folders_off_the_disk() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("backpack-recycle-test.txt");
        let dir = tmp.path().join("backpack-recycle-test-folder");
        std::fs::write(&file, b"test").unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("inside.txt"), b"test").unwrap();
        super::recycle(&[file.clone(), dir.clone()]).unwrap();
        assert!(!file.exists() && !dir.exists());
    }
}
