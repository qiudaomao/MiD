use gpui::Window;

/// Install a genuine, unmodified macOS `NSVisualEffectView` (`NSVisualEffectMaterial::Sidebar`,
/// `BehindWindow` blending) PLUS a native AppKit tint layer right above it (and below GPUI's
/// pure-clear Metal view) to increase frosted opacity cleanly with zero Metal alpha-halo!
#[cfg(target_os = "macos")]
pub fn install_vibrancy(window: &Window, dark_mode: bool) {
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

        let appearance_name = if dark_mode {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        };
        if let Some(appearance) = NSAppearance::appearanceNamed(appearance_name) {
            ns_window.setAppearance(Some(&appearance));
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

/// Update the macOS window's `NSAppearance` and vibrancy tint layer when toggling Light/Dark mode.
#[cfg(target_os = "macos")]
pub fn update_vibrancy_appearance(window: &Window, dark_mode: bool) {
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
        let appearance_name = if dark_mode {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        };
        if let Some(appearance) = NSAppearance::appearanceNamed(appearance_name) {
            ns_window.setAppearance(Some(&appearance));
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
pub fn install_vibrancy(_window: &Window, _dark_mode: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn update_vibrancy_appearance(_window: &Window, _dark_mode: bool) {}
