// SPDX-License-Identifier: GPL-3.0-or-later
//! Virtual extended monitor management on Windows: locates or attaches a
//! secondary / Indirect Display (IddCx) monitor at a custom resolution
//! (up to 3840x2160) positioned as an extended display, and restores it
//! when the session ends.

use windows::{
    Win32::{
        Foundation::POINTL,
        Graphics::Gdi::{
            CDS_NORESET, CDS_RESET, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW,
            DISP_CHANGE_SUCCESSFUL, DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW,
            DM_BITSPERPEL, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION, ENUM_CURRENT_SETTINGS,
            ENUM_DISPLAY_SETTINGS_FLAGS, EnumDisplayDevicesW, EnumDisplaySettingsExW,
        },
    },
    core::PCWSTR,
};

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use super::desktop_input::{ScreenRect, primary_monitor};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The Virtual Display Driver (MIT, signed by SignPath Foundation), the driver
/// package only. Its "x86" build is the 64-bit one.
const DRIVER_URL: &str = "https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/download/25.7.23/VirtualDisplayDriver-x86.Driver.Only.zip";
const DRIVER_SHA256: &str = "E24210692B442B39AF763536330CE78B423F19342B7A7792C26DE3944E418B3A";
const SETUP_SCRIPT: &str = include_str!("virtual_display_setup.ps1");
const TASK_ON: &str = "\\Noddy\\Display on";
const TASK_OFF: &str = "\\Noddy\\Display off";
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// A virtual or secondary extended monitor attached for an extended display session.
pub struct VirtualMonitor {
    device_name: Vec<u16>,
    rect: ScreenRect,
    attached_by_us: bool,
    /// The driver's monitor was switched on for this session, so it is switched off after.
    enabled_by_us: bool,
}

impl VirtualMonitor {
    /// Returns the monitor's rectangle in virtual desktop physical pixels.
    pub fn rect(&self) -> ScreenRect {
        self.rect
    }

    /// Resizes this virtual monitor to `width` x `height` (clamped to `320..=3840` x `240..=2160`).
    pub fn resize(&mut self, width: u32, height: u32) -> Result<ScreenRect, String> {
        let w = width.clamp(320, 3840);
        let h = height.clamp(240, 2160);
        let rect = apply_mode(&self.device_name, w, h, self.rect.left, self.rect.top)?;
        self.rect = rect;
        Ok(rect)
    }
}

impl Drop for VirtualMonitor {
    fn drop(&mut self) {
        if self.attached_by_us {
            // Detach the virtual display from the desktop when the session ends.
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_POSITION,
                dmPelsWidth: 0,
                dmPelsHeight: 0,
                ..Default::default()
            };
            // SAFETY: `device_name` is NUL-terminated UTF-16 and `dm` is properly sized.
            unsafe {
                let _ = ChangeDisplaySettingsExW(
                    PCWSTR(self.device_name.as_ptr()),
                    Some(&raw mut dm),
                    None,
                    CDS_UPDATEREGISTRY | CDS_NORESET,
                    None,
                );
                let _ = ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_RESET, None);
            }
        }
        if self.enabled_by_us {
            let _ = switch(false);
        }
    }
}

/// Returns `true` if this PC can give an extended display: a virtual or
/// secondary monitor is there, or the virtual display driver is installed
/// (it is switched on for the session).
pub fn is_available() -> bool {
    find_extended_device().is_some() || driver_installed()
}

/// Attaches (or reuses) a virtual or secondary monitor at `width` x `height`
/// positioned immediately to the right of the primary monitor.
pub fn acquire(width: u32, height: u32) -> Result<VirtualMonitor, String> {
    let w = width.clamp(320, 3840);
    let h = height.clamp(240, 2160);
    let mut enabled_by_us = false;
    let (device_name, was_active) = match find_extended_device() {
        Some(found) => found,
        None => {
            if !driver_installed() {
                return Err(
                    "This computer has no virtual display yet. Noddy is setting one up: approve the Windows prompt, then start the extended display again."
                        .to_owned(),
                );
            }
            // The driver's monitor is off between sessions: switch it on and wait for Windows to list it.
            switch(true)?;
            enabled_by_us = true;
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(found) = find_extended_device() {
                    break found;
                }
                if Instant::now() > until {
                    let _ = switch(false);
                    return Err(
                        "The virtual display didn't appear. Try again, or restart this computer.".to_owned()
                    );
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    };
    let primary = primary_monitor();
    let origin_x = primary.left + primary.width;
    let origin_y = primary.top;
    let rect = match apply_mode(&device_name, w, h, origin_x, origin_y) {
        Ok(rect) => rect,
        Err(e) => {
            if enabled_by_us {
                let _ = switch(false);
            }
            return Err(e);
        }
    };
    Ok(VirtualMonitor { device_name, rect, attached_by_us: !was_active, enabled_by_us })
}

fn powershell() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
    root.join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
}

fn schtasks() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
    root.join("System32\\schtasks.exe")
}

/// Whether the virtual display driver and the tasks that switch it are there.
fn driver_installed() -> bool {
    let device = Command::new(powershell())
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\\MttVDD' } | Select-Object -First 1).Status",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|out| !String::from_utf8_lossy(&out.stdout).trim().is_empty());
    device
        && Command::new(schtasks())
            .args(["/query", "/tn", TASK_ON])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|out| out.status.success())
}

/// Switches the driver's monitor on or off through its scheduled task (no prompt).
fn switch(on: bool) -> Result<(), String> {
    let status = Command::new(schtasks())
        .args(["/run", "/tn", if on { TASK_ON } else { TASK_OFF }])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err("couldn't switch the virtual display".to_owned()) }
}

/// Installs the virtual display driver (one Windows administrator prompt):
/// downloads the pinned driver package, and an elevated script checks its
/// checksum and signature, adds the device, leaves it off and adds the two
/// tasks that switch it. Blocks until it is done.
pub fn install_driver() -> Result<(), String> {
    if cfg!(target_arch = "aarch64") {
        return Err("Windows on ARM accepts only Microsoft-signed display drivers, so a virtual display can't be added here.".into());
    }
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("The virtual display is already being set up.".into());
    }
    let result = install_inner();
    INSTALLING.store(false, Ordering::SeqCst);
    result
}

fn install_inner() -> Result<(), String> {
    let dir = std::env::temp_dir().join("noddy-vdd");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let zip = dir.join("driver.zip");
    let _ = std::fs::remove_file(&zip);
    super::http::download(DRIVER_URL, &zip, 64 << 20, |_, _| {})?;

    let quote = |text: &str| text.replace('\'', "''");
    let mut script = format!(
        "$Download = '{}'\n$Sha256 = '{}'\n$UserSid = '{}'\n",
        quote(&zip.to_string_lossy()),
        DRIVER_SHA256,
        quote(&user_sid()?)
    );
    script.push_str(SETUP_SCRIPT);
    // The script travels in the command line, not as a file the user could change
    // before the elevated PowerShell reads it.
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let params = format!("-NoProfile -ExecutionPolicy Bypass -EncodedCommand {}", base64(&utf16));

    let process = match super::elevated::start(&powershell(), &params) {
        Ok(process) => process,
        Err(super::elevated::Error::Declined) => {
            let _ = std::fs::remove_file(&zip);
            return Err("The Windows administrator prompt was declined.".into());
        }
        Err(super::elevated::Error::Other(e)) => return Err(e),
    };
    let until = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if let Some(code) = process.exit_code() {
            break code;
        }
        if Instant::now() > until {
            return Err("Setting up the virtual display took too long.".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let _ = std::fs::remove_file(&zip);
    let result = result_file();
    let text = std::fs::read_to_string(&result).unwrap_or_default();
    if code == 0 && text.trim() == "ok" {
        Ok(())
    } else {
        let why = text.trim().strip_prefix("error: ").unwrap_or(text.trim()).to_owned();
        Err(if why.is_empty() { format!("the setup stopped (code {code})") } else { why })
    }
}

fn result_file() -> PathBuf {
    let data =
        std::env::var_os("ProgramData").map_or_else(|| PathBuf::from("C:\\ProgramData"), PathBuf::from);
    data.join("Noddy").join("vdd").join("result.txt")
}

/// This account's security id, which the setup lets start the two tasks.
fn user_sid() -> Result<String, String> {
    let out = Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let sid = text.trim().rsplit(',').next().unwrap_or("").trim().trim_matches('"').to_owned();
    if sid.starts_with("S-1-") && sid.chars().all(|c| c.is_ascii_digit() || c == '-' || c == 'S') {
        Ok(sid)
    } else {
        Err("couldn't read this account's id".into())
    }
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ABC[(n >> 18) as usize & 63] as char);
        out.push(ABC[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ABC[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ABC[n as usize & 63] as char } else { '=' });
    }
    out
}

/// A virtual monitor (preferred), or an active secondary one. Never a
/// disconnected output: it can't be given a mode, which is what failed before.
fn find_extended_device() -> Option<(Vec<u16>, bool)> {
    let mut fallback_active: Option<(Vec<u16>, bool)> = None;

    for i in 0..32u32 {
        let mut dev =
            DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: `dev` is initialized with `cb` set to its byte size.
        let ok = unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut dev, 0).as_bool() };
        if !ok {
            break;
        }
        if (dev.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE).0 != 0 {
            continue;
        }
        let is_active = (dev.StateFlags & DISPLAY_DEVICE_ACTIVE).0 != 0;
        let name_len = dev.DeviceName.iter().position(|&c| c == 0).unwrap_or(dev.DeviceName.len());
        let mut name = dev.DeviceName[..name_len].to_vec();
        name.push(0);

        let desc_len = dev.DeviceString.iter().position(|&c| c == 0).unwrap_or(dev.DeviceString.len());
        let desc = String::from_utf16_lossy(&dev.DeviceString[..desc_len]).to_ascii_lowercase();
        let is_virtual = desc.contains("virtual display driver")
            || desc.contains("indirect")
            || desc.contains("virtual")
            || desc.contains("parsec")
            || desc.contains("noddy");

        if is_virtual {
            return Some((name, is_active));
        }
        if is_active && fallback_active.is_none() {
            fallback_active = Some((name, true));
        }
    }

    fallback_active
}

/// The modes the device lists, as (width, height).
fn supported_modes(device_name: &[u16]) -> Vec<(u32, u32)> {
    let mut modes = Vec::new();
    for i in 0..4096u32 {
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: `device_name` is NUL-terminated UTF-16 and `dm` is properly sized.
        let ok = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(device_name.as_ptr()),
                windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(i),
                &mut dm,
                ENUM_DISPLAY_SETTINGS_FLAGS(0),
            )
            .as_bool()
        };
        if !ok {
            break;
        }
        let mode = (dm.dmPelsWidth, dm.dmPelsHeight);
        if !modes.contains(&mode) {
            modes.push(mode);
        }
    }
    modes
}

/// The listed mode closest in size to what was asked for.
fn nearest_mode(modes: &[(u32, u32)], width: u32, height: u32) -> Option<(u32, u32)> {
    modes.iter().copied().min_by_key(|&(w, h)| {
        let dw = i64::from(w) - i64::from(width);
        let dh = i64::from(h) - i64::from(height);
        dw * dw + dh * dh
    })
}

/// The display's own listing of `width` x `height` at 32 bits, preferring up to 60 Hz.
fn listed_mode(device_name: &[u16], width: u32, height: u32) -> Option<DEVMODEW> {
    let mut best: Option<DEVMODEW> = None;
    for i in 0..4096u32 {
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: `device_name` is NUL-terminated UTF-16 and `dm` is properly sized.
        let ok = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(device_name.as_ptr()),
                windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(i),
                &mut dm,
                ENUM_DISPLAY_SETTINGS_FLAGS(0),
            )
            .as_bool()
        };
        if !ok {
            break;
        }
        if dm.dmPelsWidth != width || dm.dmPelsHeight != height || dm.dmBitsPerPel != 32 {
            continue;
        }
        let hz = dm.dmDisplayFrequency;
        let better = match &best {
            None => true,
            Some(b) => {
                let bh = b.dmDisplayFrequency;
                (hz <= 60 && (bh > 60 || hz > bh)) || (hz > 60 && bh > 60 && hz < bh)
            }
        };
        if better {
            best = Some(dm);
        }
    }
    best
}

fn try_mode(
    device_name: &[u16],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
) -> windows::Win32::Graphics::Gdi::DISP_CHANGE {
    // Start from the mode the display itself lists for this size, so every field
    // (frequency, flags, orientation) is one the driver accepts. A display that isn't
    // on the desktop yet has no "current" mode to copy.
    let mut dm = listed_mode(device_name, width, height).unwrap_or_else(|| {
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: `device_name` is NUL-terminated UTF-16 and `dm` is properly sized.
        let has_current = unsafe {
            EnumDisplaySettingsExW(
                PCWSTR(device_name.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut dm,
                ENUM_DISPLAY_SETTINGS_FLAGS(0),
            )
            .as_bool()
        };
        if !has_current {
            dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        }
        dm
    });
    dm.dmFields |= DM_PELSWIDTH | DM_PELSHEIGHT | DM_POSITION | DM_BITSPERPEL;
    dm.dmBitsPerPel = 32;
    dm.dmPelsWidth = width;
    dm.dmPelsHeight = height;
    dm.Anonymous1.Anonymous2.dmPosition = POINTL { x, y };

    // SAFETY: `device_name` is NUL-terminated UTF-16 and `dm` is properly initialized.
    unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(device_name.as_ptr()),
            Some(&raw mut dm),
            None,
            CDS_UPDATEREGISTRY | CDS_NORESET,
            None,
        )
    }
}

fn apply_mode(device_name: &[u16], width: u32, height: u32, x: i32, y: i32) -> Result<ScreenRect, String> {
    let (mut width, mut height) = (width, height);
    let mut res = try_mode(device_name, width, height, x, y);
    if res != DISP_CHANGE_SUCCESSFUL {
        // The display may not list this exact size: use the closest one it does.
        let modes = supported_modes(device_name);
        if let Some((w, h)) = nearest_mode(&modes, width, height)
            && (w, h) != (width, height)
        {
            tracing::warn!(width, height, w, h, "display doesn't list the asked size; trying the closest");
            let retry = try_mode(device_name, w, h, x, y);
            if retry == DISP_CHANGE_SUCCESSFUL {
                (width, height) = (w, h);
                res = retry;
            }
        }
        if res != DISP_CHANGE_SUCCESSFUL {
            let name = String::from_utf16_lossy(&device_name[..device_name.len().saturating_sub(1)]);
            return Err(format!(
                "display mode {width}x{height} rejected by {name} (code {}, {} modes listed)",
                res.0,
                modes.len()
            ));
        }
    }
    // SAFETY: commits pending display layout changes.
    let commit = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_RESET, None) };
    if commit != DISP_CHANGE_SUCCESSFUL {
        return Err(format!("could not apply extended display layout (code {})", commit.0));
    }
    Ok(ScreenRect { left: x, top: y, width: width as i32, height: height as i32 })
}

#[cfg(test)]
mod tests {
    use super::{base64, find_extended_device};

    #[test]
    fn base64_matches_the_standard_encoding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn looking_for_a_monitor_never_panics() {
        let _ = find_extended_device();
    }
}
