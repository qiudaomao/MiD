use gpui::Window;

/// Set the macOS Dock & App Switcher icon directly from our embedded 1024×1024 PNG asset.
#[cfg(target_os = "macos")]
pub fn install_app_icon() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    static ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(ICON_PNG);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        let app = NSApplication::sharedApplication(mtm);
        unsafe {
            app.setApplicationIconImage(Some(&image));
        }
    }
}

#[cfg(target_os = "windows")]
pub fn install_app_icon() {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }
    // Give MiD a dedicated Windows AppUserModelID so Taskbar never falls back to stale
    // shortcut/class caches from older builds.
    let app_id: Vec<u16> = "com.qiudaomao.MiD\0".encode_utf16().collect();
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr());
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn install_app_icon() {}

/// Install a genuine, unmodified macOS `NSVisualEffectView` (`NSVisualEffectMaterial::Sidebar`,
/// `BehindWindow` blending) PLUS a native AppKit tint layer right above it (and below GPUI's
/// pure-clear Metal view) to increase frosted opacity cleanly with zero Metal alpha-halo!
/// Pass `override_dark = None` when following system appearance so macOS delivers live Light/Dark updates.
#[cfg(target_os = "macos")]
pub fn install_vibrancy(window: &Window, dark_mode: bool, override_dark: Option<bool>) {
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSAutoresizingMaskOptions, NSColor, NSView, NSVisualEffectBlendingMode,
        NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };

    unsafe {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let metal_view: &NSView = &*(appkit.ns_view.as_ptr() as *const NSView);
        let Some(ns_window) = metal_view.window() else {
            return;
        };
        let Some(content_view) = ns_window.contentView() else {
            return;
        };

        match override_dark {
            Some(dark) => {
                let appearance_name = if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                };
                if let Some(appearance) = NSAppearance::appearanceNamed(appearance_name) {
                    ns_window.setAppearance(Some(&appearance));
                }
            }
            None => {
                ns_window.setAppearance(None);
            }
        }

        let bounds = content_view.bounds();
        let mask = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;

        // Layer 1 (bottom): Native macOS NSVisualEffectView(Sidebar) for real Gaussian blur
        let effect_view =
            NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), bounds);
        effect_view.setMaterial(NSVisualEffectMaterial::Sidebar);
        effect_view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        effect_view.setState(NSVisualEffectState::Active);
        effect_view.setAutoresizingMask(mask);

        // Layer 2 (above blur, below GPUI Metal): Native tint view to boost frosted opacity cleanly
        let tint_view = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        tint_view.setAutoresizingMask(mask);
        tint_view.setWantsLayer(true);
        apply_tint_color(&tint_view, dark_mode);
        effect_view.addSubview(&tint_view);

        content_view.addSubview_positioned_relativeTo(
            &effect_view,
            NSWindowOrderingMode::Below,
            Some(metal_view),
        );
        let _ = NSColor::clearColor(); // ensure NSColor linked
    }
}

#[cfg(target_os = "macos")]
unsafe fn apply_tint_color(view: &objc2_app_kit::NSView, dark_mode: bool) {
    use objc2_app_kit::NSColor;
    // Higher opacity frosted glass tint (~58% light / ~56% dark) over NSVisualEffectView blur
    let color = if dark_mode {
        NSColor::colorWithSRGBRed_green_blue_alpha(0.085, 0.098, 0.130, 0.56)
    } else {
        NSColor::colorWithSRGBRed_green_blue_alpha(0.955, 0.962, 0.976, 0.58)
    };
    if let Some(layer) = view.layer() {
        let cg = color.CGColor();
        layer.setBackgroundColor(Some(&cg));
    }
}

/// Update the macOS window's `NSAppearance` and vibrancy tint layer when switching ThemePref or OS Light/Dark.
#[cfg(target_os = "macos")]
pub fn update_vibrancy_appearance(window: &Window, dark_mode: bool, override_dark: Option<bool>) {
    use objc2::ClassType;
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSView, NSVisualEffectView,
    };
    use objc2_foundation::NSObjectProtocol;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };

    unsafe {
        let metal_view: &NSView = &*(appkit.ns_view.as_ptr() as *const NSView);
        let Some(ns_window) = metal_view.window() else {
            return;
        };
        match override_dark {
            Some(dark) => {
                let appearance_name = if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                };
                if let Some(appearance) = NSAppearance::appearanceNamed(appearance_name) {
                    ns_window.setAppearance(Some(&appearance));
                }
            }
            None => {
                ns_window.setAppearance(None);
            }
        }

        if let Some(content_view) = ns_window.contentView() {
            for sub in content_view.subviews() {
                if sub.isKindOfClass(NSVisualEffectView::class()) {
                    for tint in sub.subviews() {
                        apply_tint_color(&tint, dark_mode);
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub fn install_vibrancy(_window: &Window, _dark_mode: bool, _override_dark: Option<bool>) {
    use std::ffi::c_void;

    const IMAGE_ICON: u32 = 1;
    const LR_SHARED: u32 = 0x0000_8000;
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const GCLP_HICON: i32 = -14;
    const GCLP_HICONSM: i32 = -34;
    const SM_CXICON: i32 = 11;
    const SM_CYICON: i32 = 12;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
        fn GetCurrentProcessId() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
        fn LoadImageW(
            hinst: *mut c_void,
            name: *const u16,
            img_type: u32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> *mut c_void;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn SetClassLongPtrW(hwnd: *mut c_void, index: i32, new_long: isize) -> isize;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn EnumWindows(
            cb: unsafe extern "system" fn(*mut c_void, isize) -> i32,
            lparam: isize,
        ) -> i32;
    }

    struct IconCtx {
        pid: u32,
        big: isize,
        small: isize,
    }

    unsafe extern "system" fn apply_to_own_windows(hwnd: *mut c_void, lparam: isize) -> i32 {
        let ctx = unsafe { &*(lparam as *const IconCtx) };
        let mut win_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut win_pid);
            if win_pid == ctx.pid {
                if ctx.big != 0 {
                    SendMessageW(hwnd, WM_SETICON, ICON_BIG, ctx.big);
                    SetClassLongPtrW(hwnd, GCLP_HICON, ctx.big);
                }
                if ctx.small != 0 {
                    SendMessageW(hwnd, WM_SETICON, ICON_SMALL, ctx.small);
                    SetClassLongPtrW(hwnd, GCLP_HICONSM, ctx.small);
                }
            }
        }
        1
    }

    unsafe {
        let hmod = GetModuleHandleW(std::ptr::null());
        if hmod.is_null() {
            return;
        }
        let big_w = GetSystemMetrics(SM_CXICON).max(48);
        let big_h = GetSystemMetrics(SM_CYICON).max(48);
        let sm_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let sm_h = GetSystemMetrics(SM_CYSMICON).max(16);

        let hbig = LoadImageW(hmod, 1usize as *const u16, IMAGE_ICON, big_w, big_h, LR_SHARED);
        let hsmall = LoadImageW(hmod, 1usize as *const u16, IMAGE_ICON, sm_w, sm_h, LR_SHARED);
        if hbig.is_null() && hsmall.is_null() {
            return;
        }

        let ctx = IconCtx {
            pid: GetCurrentProcessId(),
            big: hbig as isize,
            small: if hsmall.is_null() {
                hbig as isize
            } else {
                hsmall as isize
            },
        };
        EnumWindows(apply_to_own_windows, (&ctx as *const IconCtx) as isize);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn install_vibrancy(_window: &Window, _dark_mode: bool, _override_dark: Option<bool>) {}

#[cfg(not(target_os = "macos"))]
pub fn update_vibrancy_appearance(
    _window: &Window,
    _dark_mode: bool,
    _override_dark: Option<bool>,
) {
}
