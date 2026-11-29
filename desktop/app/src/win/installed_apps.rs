// SPDX-License-Identifier: GPL-3.0-or-later
//! The apps installed on this PC, as the Start menu's "All apps" lists them
//! (the shell's Apps folder: desktop programs and Store apps alike), for
//! another computer or a phone to open one here and show its window.
//!
//! An app's ID is `a-` and 16 hex digits from its parsing name. It fits the
//! protocol's `win:` app IDs (`is_app_id`), which are otherwise window handles.

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            GetDIBits, HBITMAP,
        },
        System::Com::{CoTaskMemFree, IBindCtx},
        UI::Shell::{
            BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItemImageFactory,
            KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
            SIIGBF_ICONONLY,
        },
    },
    core::Interface,
};

use super::window_capture::WindowCapture;

/// What starts an installed app's ID (after `win:`).
pub const ID_PREFIX: &str = "a-";
/// Icon size, in pixels.
const ICON_SIZE: i32 = 32;
/// How long one listing spends on icons at most; the rest come with a later one.
const ICON_TIME: Duration = Duration::from_secs(4);
/// How long a listing is reused.
const FRESH: Duration = Duration::from_secs(60);
/// How long an app gets to open its window.
const OPEN_WAIT: Duration = Duration::from_secs(15);
/// After this long, any new window counts as the app's, even if its title doesn't say so.
const ANY_NEW_WINDOW_AFTER: Duration = Duration::from_secs(4);

/// An app in the Start menu.
#[derive(Debug, Clone)]
pub struct InstalledApp {
    /// `a-` and 16 hex digits.
    pub id: String,
    pub name: String,
    /// What the shell opens it by (an AppUserModelID or a path).
    parsing: String,
    /// A small PNG.
    pub icon: Option<Vec<u8>>,
}

struct Listing {
    at: Instant,
    apps: Vec<InstalledApp>,
}

static LISTING: Mutex<Option<Listing>> = Mutex::new(None);

/// The installed apps, by name. Reuses a listing made in the last minute.
pub fn list() -> Vec<InstalledApp> {
    {
        let listing = LISTING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = listing.as_ref().filter(|l| l.at.elapsed() < FRESH) {
            return l.apps.clone();
        }
    }
    refresh()
}

/// Lists the apps again, keeping icons already made.
fn refresh() -> Vec<InstalledApp> {
    let known: HashMap<String, Vec<u8>> = LISTING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|l| l.apps.iter().filter_map(|a| Some((a.id.clone(), a.icon.clone()?))).collect())
        .unwrap_or_default();
    let apps = super::with_com(|| enumerate(&known)).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "can't list this PC's apps");
        Vec::new()
    });
    *LISTING.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Listing { at: Instant::now(), apps: apps.clone() });
    apps
}

/// The app with `id` (without `win:`), listing again if it's not in the last listing.
fn find(id: &str) -> Option<InstalledApp> {
    let cached = LISTING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|l| l.apps.iter().find(|a| a.id == id).cloned());
    cached.or_else(|| refresh().into_iter().find(|a| a.id == id))
}

/// Opens the app with `id` (without `win:`) and returns its window, or an
/// open window of it when it's already running. Waits up to [`OPEN_WAIT`].
pub fn open(id: &str) -> Result<isize, String> {
    let app = find(id).ok_or("that app isn't installed on this PC")?;
    let windows = WindowCapture::list_windows();
    if let Some((hwnd, _)) = windows.iter().find(|(_, title)| is_window_of(title, &app.name)) {
        return Ok(*hwnd);
    }
    let before: HashSet<isize> = windows.into_iter().map(|(hwnd, _)| hwnd).collect();
    super::shell::run(std::path::Path::new("explorer.exe"), &format!("shell:AppsFolder\\{}", app.parsing))?;
    let started = Instant::now();
    while started.elapsed() < OPEN_WAIT {
        std::thread::sleep(Duration::from_millis(250));
        let new: Vec<(isize, String)> =
            WindowCapture::list_windows().into_iter().filter(|(hwnd, _)| !before.contains(hwnd)).collect();
        let named = new.iter().find(|(_, title)| title.to_lowercase().contains(&app.name.to_lowercase()));
        if let Some((hwnd, _)) = named {
            return Ok(*hwnd);
        }
        if started.elapsed() >= ANY_NEW_WINDOW_AFTER
            && let Some((hwnd, _)) = new.first()
        {
            return Ok(*hwnd);
        }
    }
    Err(format!("{} didn't open a window", app.name))
}

/// Whether a window titled `title` is `name`'s main window: titled with its
/// name, or "something - Name" as most apps title theirs.
fn is_window_of(title: &str, name: &str) -> bool {
    let (title, name) = (title.trim().to_lowercase(), name.trim().to_lowercase());
    !name.is_empty()
        && (title == name || title.ends_with(&format!(" - {name}")) || title.ends_with(&format!(" — {name}")))
}

/// An app's ID from what the shell opens it by.
fn id_of(parsing: &str) -> String {
    let hash = blake3::hash(parsing.as_bytes());
    format!("{ID_PREFIX}{}", &hash.to_hex()[..16])
}

/// Whether a Start menu entry is an app to open: not an uninstaller, a help
/// file, a web link or a document.
fn is_app(name: &str, parsing: &str) -> bool {
    if name.to_lowercase().contains("uninstall") {
        return false;
    }
    let last = parsing.rsplit(['\\', '/']).next().unwrap_or(parsing);
    match last.rsplit_once('.') {
        // An AppUserModelID ("Company.App_hash!App") has dots but isn't a file.
        Some((_, ext)) if !parsing.contains('!') && ext.len() <= 4 => ext.eq_ignore_ascii_case("exe"),
        _ => true,
    }
}

fn enumerate(known: &HashMap<String, Vec<u8>>) -> windows::core::Result<Vec<InstalledApp>> {
    // SAFETY: shell calls on live COM objects on a COM thread (`with_com`).
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None::<&IBindCtx>, &BHID_EnumItems)?;
        let started = Instant::now();
        let mut seen = HashSet::new();
        let mut apps = Vec::new();
        loop {
            let mut item = [None];
            let mut fetched = 0;
            if items.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = item[0].take() else { break };
            let (Some(name), Some(parsing)) =
                (display_name(&item, SIGDN_NORMALDISPLAY), display_name(&item, SIGDN_PARENTRELATIVEPARSING))
            else {
                continue;
            };
            if name.is_empty() || !is_app(&name, &parsing) {
                continue;
            }
            let id = id_of(&parsing);
            if !seen.insert(id.clone()) {
                continue;
            }
            let icon = known
                .get(&id)
                .cloned()
                .or_else(|| (started.elapsed() < ICON_TIME).then(|| icon_of(&item)).flatten());
            apps.push(InstalledApp { id, name, parsing, icon });
        }
        apps.sort_by_key(|a| a.name.to_lowercase());
        Ok(apps)
    }
}

/// One of an item's names.
unsafe fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: the shell allocates the string; it's freed once copied.
    unsafe {
        let name = item.GetDisplayName(kind).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        text.map(|t| t.trim().to_owned())
    }
}

/// An item's icon as a small PNG.
unsafe fn icon_of(item: &IShellItem) -> Option<Vec<u8>> {
    // SAFETY: the shell's bitmap is read into our buffer and deleted.
    unsafe {
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let bitmap = factory.GetImage(SIZE { cx: ICON_SIZE, cy: ICON_SIZE }, SIIGBF_ICONONLY).ok()?;
        let pixels = read_bitmap(bitmap);
        let _ = DeleteObject(bitmap.into());
        super::image::encode_png(&pixels?).ok()
    }
}

/// A 32-bit shell bitmap (premultiplied alpha) as straight-alpha BGRA.
unsafe fn read_bitmap(bitmap: HBITMAP) -> Option<super::image::Bitmap> {
    let size = ICON_SIZE as u32;
    let mut bgra = vec![0u8; (size * size * 4) as usize];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON_SIZE,
            biHeight: -ICON_SIZE, // Top row first.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `bgra` holds `size` rows of 32-bit pixels, as `info` asks for.
    let lines = unsafe {
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, bitmap, 0, size, Some(bgra.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        lines
    };
    if lines <= 0 {
        return None;
    }
    unpremultiply(&mut bgra);
    Some(super::image::Bitmap { width: size, height: size, bgra })
}

/// Premultiplied alpha to straight; a bitmap without any alpha is opaque.
fn unpremultiply(bgra: &mut [u8]) {
    if bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        return;
    }
    for p in bgra.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = (u32::from(*c) * 255 / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_fit_the_protocols_window_ids() {
        let id = id_of("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
        assert!(id.starts_with(ID_PREFIX));
        assert_eq!(id.len(), ID_PREFIX.len() + 16);
        assert!(noddy_core::is_app_id(&format!("win:{id}")), "{id}");
        assert_eq!(id, id_of("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), "the same every time");
        assert_ne!(id, id_of("{6D809377-6AF0-444B-8957-A3773F02200E}\\Notepad++\\notepad++.exe"));
    }

    #[test]
    fn only_apps_are_listed() {
        assert!(is_app("Calculator", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert!(is_app("Notepad++", "{6D809377-6AF0-444B-8957-A3773F02200E}\\Notepad++\\notepad++.exe"));
        assert!(is_app("Google Chrome", "Chrome"));
        assert!(is_app("Visual Studio Code", "Microsoft.VisualStudioCode"));
        assert!(!is_app("Uninstall Foo", "{6D809377-6AF0-444B-8957-A3773F02200E}\\Foo\\unins000.exe"));
        assert!(!is_app("Foo Help", "{6D809377-6AF0-444B-8957-A3773F02200E}\\Foo\\help.chm"));
        assert!(!is_app("Foo website", "{6D809377-6AF0-444B-8957-A3773F02200E}\\Foo\\site.url"));
        assert!(!is_app("Read me", "C:\\Foo\\readme.txt"));
    }

    #[test]
    fn an_apps_window_is_found_by_its_title() {
        assert!(is_window_of("Calculator", "Calculator"));
        assert!(is_window_of("notes.txt - Notepad", "Notepad"));
        assert!(is_window_of("Inbox — Mozilla Thunderbird", "Mozilla Thunderbird"));
        assert!(!is_window_of("Gmail - Google Chrome", "Mail"));
        assert!(!is_window_of("Anything", ""));
    }

    #[test]
    fn shell_icons_become_straight_alpha() {
        let mut half = vec![50, 100, 128, 128];
        unpremultiply(&mut half);
        assert_eq!(half, vec![99, 199, 255, 128]);
        let mut opaque_without_alpha = vec![10, 20, 30, 0, 40, 50, 60, 0];
        unpremultiply(&mut opaque_without_alpha);
        assert_eq!(opaque_without_alpha, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }
}
