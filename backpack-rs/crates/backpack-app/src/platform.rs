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
