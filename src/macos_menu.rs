use gpui::{Pixels, Point, Window};
use std::path::Path;

#[derive(Clone, Debug)]
pub enum NativeMenuEntry {
    Item {
        id: usize,
        title: String,
        key_equivalent: &'static str,
        enabled: bool,
        checked: bool,
    },
    Separator,
}

impl NativeMenuEntry {
    pub fn item(id: usize, title: impl Into<String>, key_equivalent: &'static str, enabled: bool) -> Self {
        Self::Item {
            id,
            title: title.into(),
            key_equivalent,
            enabled,
            checked: false,
        }
    }

    pub fn checked_item(id: usize, title: impl Into<String>, checked: bool) -> Self {
        Self::Item {
            id,
            title: title.into(),
            key_equivalent: "",
            enabled: true,
            checked,
        }
    }

    pub fn separator() -> Self {
        Self::Separator
    }
}

/// Move a file or directory to macOS Trash when possible, falling back to `std::fs::remove_file`/`remove_dir_all`.
pub fn trash_or_remove_file(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        if let Some(s) = path.to_str() {
            let ns_path = NSString::from_str(s);
            let url = NSURL::fileURLWithPath(&ns_path);
            let fm = NSFileManager::defaultManager();
            if fm.trashItemAtURL_resultingItemURL_error(&url, None).is_ok() {
                return Ok(());
            }
        }
    }
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| format!("Failed to delete folder: {}", e))
    } else {
        std::fs::remove_file(path).map_err(|e| format!("Failed to delete file: {}", e))
    }
}

/// Reveal a local file or folder in macOS Finder (or OS file manager).
pub fn reveal_in_file_manager(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

/// Extract the raw `NSView*` address from a GPUI `Window` so a native `NSMenu` can be
/// displayed asynchronously *outside* any active GPUI `AppCell` / entity borrow.
///
/// Why this matters: `-[NSMenu popUpMenuPositioningItem:atLocation:inView:]` spins a nested
/// AppKit run loop (`NSMenuTrackingSession`). While that run loop is running, macOS drains
/// `dispatch_main_queue`, allowing GPUI background timers (like toast dismissals or auto-save)
/// to wake up and borrow `MiDWorkspace`. If `popUpMenuPositioningItem` was called synchronously
/// inside a `cx.listener`, that re-entrant borrow panics with `RefCell already borrowed` (SIGABRT).
#[cfg(target_os = "macos")]
pub fn extract_ns_view_addr(window: &Window) -> Option<usize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view.as_ptr() as usize),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn extract_ns_view_addr(_window: &Window) -> Option<usize> {
    None
}

/// Show a genuine native macOS `NSMenu` context popup at the given GPUI window position,
/// **must be called outside any GPUI `update` / `cx.listener` borrow** (e.g., from an async
/// `cx.spawn` task right before `cx.update_window(...)`).
/// Returns the selected `id` if the user clicked an item, or `None` if dismissed.
#[cfg(target_os = "macos")]
pub fn popup_native_menu_unborrowed(
    ns_view_addr: usize,
    gpui_pos: Point<Pixels>,
    entries: &[NativeMenuEntry],
) -> Option<usize> {
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_app_kit::{NSMenu, NSMenuItem, NSView};
    use objc2_foundation::{NSObject, NSPoint, NSString};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};

    static MENU_OPEN: AtomicBool = AtomicBool::new(false);
    if MENU_OPEN
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return None;
    }

    struct MenuGuard;
    impl Drop for MenuGuard {
        fn drop(&mut self) {
            MENU_OPEN.store(false, Ordering::SeqCst);
        }
    }
    let _guard = MenuGuard;

    if ns_view_addr == 0 {
        return None;
    }

    thread_local! {
        static CLICKED_TAG: Cell<Option<isize>> = const { Cell::new(None) };
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "MiDNativeContextMenuTarget"]
        struct MenuTarget;

        impl MenuTarget {
            #[unsafe(method(menuItemClicked:))]
            fn menu_item_clicked(&self, sender: &NSMenuItem) {
                let tag = sender.tag();
                CLICKED_TAG.with(|c| c.set(Some(tag)));
            }
        }
    );

    unsafe {
        let mtm = MainThreadMarker::new()?;
        let metal_view: &NSView = &*(ns_view_addr as *const NSView);

        let target: objc2::rc::Retained<MenuTarget> =
            msg_send![MenuTarget::alloc(), init];
        let target_obj: &AnyObject = &target;

        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(""));
        menu.setAutoenablesItems(false);

        for entry in entries {
            match entry {
                NativeMenuEntry::Separator => {
                    let sep = NSMenuItem::separatorItem(mtm);
                    menu.addItem(&sep);
                }
                NativeMenuEntry::Item {
                    id,
                    title,
                    key_equivalent,
                    enabled,
                    checked,
                } => {
                    let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(title),
                        Some(sel!(menuItemClicked:)),
                        &NSString::from_str(key_equivalent),
                    );
                    item.setTarget(Some(target_obj));
                    item.setTag(*id as isize);
                    item.setEnabled(*enabled);
                    if *checked {
                        item.setState(1);
                    }
                    menu.addItem(&item);
                }
            }
        }

        // Convert GPUI top-left coordinates to AppKit NSView coordinates
        let gpui_x: f64 = f32::from(gpui_pos.x) as f64;
        let gpui_y: f64 = f32::from(gpui_pos.y) as f64;
        let ns_y = if metal_view.isFlipped() {
            gpui_y
        } else {
            metal_view.bounds().size.height - gpui_y
        };
        let location = NSPoint::new(gpui_x, ns_y);

        CLICKED_TAG.with(|c| c.set(None));
        let accepted = menu.popUpMenuPositioningItem_atLocation_inView(
            None,
            location,
            Some(metal_view),
        );

        if accepted {
            CLICKED_TAG
                .with(|c| c.take())
                .and_then(|t| usize::try_from(t).ok())
        } else {
            None
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn popup_native_menu_unborrowed(
    _ns_view_addr: usize,
    _gpui_pos: Point<Pixels>,
    _entries: &[NativeMenuEntry],
) -> Option<usize> {
    None
}
