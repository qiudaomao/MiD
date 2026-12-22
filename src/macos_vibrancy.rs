use gpui::Window;

/// Install a genuine, unmodified macOS `NSVisualEffectView` (`NSVisualEffectMaterial::Sidebar`,
/// `BehindWindow` blending) behind GPUI's transparent Metal view so macOS renders true frosted
/// behind-window vibrancy without GPUI's layer-stripping hack.
#[cfg(target_os = "macos")]
pub fn install_vibrancy(window: &Window, dark_mode: bool) {
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
        NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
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

        // Sync NSWindow appearance so NSVisualEffectView renders crisp Light or Dark vibrancy
        let appearance_name = if dark_mode {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        };
        if let Some(appearance) = NSAppearance::appearanceNamed(appearance_name) {
            ns_window.setAppearance(Some(&appearance));
        }

        let bounds = content_view.bounds();
        let effect_view =
            NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), bounds);
        effect_view.setMaterial(NSVisualEffectMaterial::Sidebar);
        effect_view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        effect_view.setState(NSVisualEffectState::Active);
        effect_view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );

        content_view.addSubview_positioned_relativeTo(
            &effect_view,
            NSWindowOrderingMode::Below,
            Some(metal_view),
        );
    }
}

/// Update the macOS window's `NSAppearance` when toggling between Light and Dark mode so the
/// native `NSVisualEffectView` vibrancy tint switches immediately.
#[cfg(target_os = "macos")]
pub fn update_vibrancy_appearance(window: &Window, dark_mode: bool) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSView,
    };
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
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install_vibrancy(_window: &Window, _dark_mode: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn update_vibrancy_appearance(_window: &Window, _dark_mode: bool) {}
