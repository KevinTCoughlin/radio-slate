//! Light and dark themes, window glass and the title bar.

use gpui::{App, Context, Window, WindowAppearance, WindowBackgroundAppearance};
use gpui_component::{Theme, ThemeMode};
use radio_slate::config::AppearanceMode;

use super::{Desktop, view};

pub(super) fn is_dark_appearance(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

pub(super) fn theme_mode(is_dark: bool) -> ThemeMode {
    if is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    }
}

/// Switch the component theme, with the search field's outline and focus ring
/// dark or light enough to find.
pub(super) fn apply_theme(is_dark: bool, window: Option<&mut Window>, cx: &mut App) {
    Theme::change(theme_mode(is_dark), window, cx);
    let palette = view::Palette::for_appearance(is_dark, false);
    Theme::update(cx, |theme| {
        theme.ring = palette.accent.into();
        if !is_dark {
            theme.input = gpui::rgb(0x007d_8f9b).into();
        }
    });
}

pub(super) fn resolve_is_dark(mode: AppearanceMode, window_appearance: WindowAppearance) -> bool {
    match mode {
        AppearanceMode::System => is_dark_appearance(window_appearance),
        AppearanceMode::Light => false,
        AppearanceMode::Dark => true,
    }
}

pub(super) fn window_appearance_override(mode: AppearanceMode) -> Option<WindowAppearance> {
    match mode {
        AppearanceMode::System => None,
        AppearanceMode::Light => Some(WindowAppearance::Light),
        AppearanceMode::Dark => Some(WindowAppearance::Dark),
    }
}

impl Desktop {
    pub(crate) fn apply_window_appearance(&self, window: &Window) {
        let appearance = if self.config.window_glass {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        };
        window.set_background_appearance(appearance);
        #[cfg(target_os = "macos")]
        window.set_native_titlebar_visibility(!self.config.hide_titlebar);
    }

    pub(super) fn apply_color_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.set_window_appearance(window_appearance_override(self.config.appearance));
        self.is_dark = resolve_is_dark(self.config.appearance, window.appearance());
        apply_theme(self.is_dark, Some(window), cx);
    }

    pub(crate) fn set_appearance_mode(
        &mut self,
        mode: AppearanceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.appearance = mode;
        self.save_settings();
        self.apply_color_appearance(window, cx);
        cx.notify();
    }

    pub(crate) fn cycle_appearance_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.config.appearance {
            AppearanceMode::System => AppearanceMode::Light,
            AppearanceMode::Light => AppearanceMode::Dark,
            AppearanceMode::Dark => AppearanceMode::System,
        };
        self.set_appearance_mode(next, window, cx);
        self.set_notice(format!("Theme: {}", next.label()));
        cx.notify();
    }

    pub(crate) fn toggle_window_glass(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.config.window_glass = !self.config.window_glass;
        self.save_settings();
        self.apply_window_appearance(window);
        cx.notify();
    }

    pub(crate) fn toggle_hide_titlebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.config.hide_titlebar = !self.config.hide_titlebar;
        self.save_settings();
        self.apply_window_appearance(window);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_is_dark_respects_mode_and_system_appearance() {
        assert!(!resolve_is_dark(
            AppearanceMode::System,
            WindowAppearance::Light
        ));
        assert!(resolve_is_dark(
            AppearanceMode::System,
            WindowAppearance::Dark
        ));
        assert!(resolve_is_dark(
            AppearanceMode::System,
            WindowAppearance::VibrantDark
        ));
        assert!(!resolve_is_dark(
            AppearanceMode::Light,
            WindowAppearance::Dark
        ));
        assert!(resolve_is_dark(
            AppearanceMode::Dark,
            WindowAppearance::Light
        ));
        assert_eq!(window_appearance_override(AppearanceMode::System), None);
        assert_eq!(
            window_appearance_override(AppearanceMode::Light),
            Some(WindowAppearance::Light)
        );
        assert_eq!(
            window_appearance_override(AppearanceMode::Dark),
            Some(WindowAppearance::Dark)
        );
    }
}
