//! Windows helpers: the drive list for Settings (port of
//! `platform_utils.get_available_drives`) and the local clock for log lines.

use std::path::Path;

pub struct DriveInfo {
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
        format!("{}:{label} - {:.1}GB free{db}", self.letter, self.free_gb)
    }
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

#[cfg(not(windows))]
pub fn available_drives() -> Vec<DriveInfo> {
    Vec::new()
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

#[cfg(not(windows))]
pub fn local_hms() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{:02}:{:02}:{:02}", secs / 3600 % 24, secs / 60 % 60, secs % 60)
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

#[cfg(not(windows))]
pub fn local_civil() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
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

#[cfg(not(windows))]
pub fn local_datetime(epoch: f64) -> String {
    format!("{epoch:.0}")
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

#[cfg(not(windows))]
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
