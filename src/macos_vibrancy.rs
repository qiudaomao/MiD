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

#[cfg(not(target_os = "macos"))]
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

#[cfg(not(target_os = "macos"))]
pub fn install_vibrancy(_window: &Window, _dark_mode: bool, _override_dark: Option<bool>) {}

#[cfg(not(target_os = "macos"))]
pub fn update_vibrancy_appearance(
    _window: &Window,
    _dark_mode: bool,
    _override_dark: Option<bool>,
) {
}
