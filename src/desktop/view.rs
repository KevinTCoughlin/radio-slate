use super::{Desktop, RailScope, RecentView, Tab, directory, settings::SettingsView};
use gpui::{
    AnyView, App, BoxShadow, Context, Div, ElementId, FontWeight, KeyDownEvent, MouseButton,
    ObjectFit, Rgba, Role, SharedString, Stateful, Text, Window, div, img, point, prelude::*, px,
    rgb, rgba, uniform_list,
};
use gpui_component::{
    Sizable, input::Input, live_region::LiveRegion, slider::Slider, spinner::Spinner,
    tooltip::Tooltip,
};
use gpui_kit_assets::{IconName as Icon, icon_assets};
use radio_slate::{
    application::{AlertAction, AlertSeverity, DisplayableAlert},
    config::AppearanceMode,
    core::playback::EqualizerPreset,
    domain::{PlaybackState, Station},
};

icon_assets!(
    pub Icons,
    [
        Radio,
        RadioTower,
        Compass,
        Clock,
        Disc3,
        Music2,
        Plus,
        Link2,
        List,
        Signal,
        Sparkles,
        SkipBack,
        SkipForward,
        Play,
        Square,
        Bookmark,
        BookmarkCheck,
        Search,
        Close,
        AudioLines,
        Settings,
        ArrowLeft,
        ChevronRight,
        ExternalLink,
        FileText,
        Globe,
        Heart,
        Bug,
        Code,
        Loader,
        RefreshCw,
        FolderOpen,
        Copy,
        Download,
        TriangleAlert,
        Info,
        Check,
        Trash,
        Sun,
        Moon,
        Monitor,
        SlidersHorizontal,
        Activity,
        Timer,
        Volume2,
        VolumeX,
        Palette,
        X,
        WindowMinimize,
        WindowRestore,
        WindowMaximize,
        WindowClose
    ]
);

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub(super) backdrop: Rgba,
    pub(super) panel: Rgba,
    pub(super) surface: Rgba,
    pub(super) chip: Rgba,
    pub(super) border: Rgba,
    pub(super) text: Rgba,
    pub(super) muted: Rgba,
    pub(super) accent: Rgba,
    pub(super) accent_hover: Rgba,
    pub(super) on_accent: Rgba,
    pub(super) active_bg: Rgba,
    pub(super) hover: Rgba,
    pub(super) warning: Rgba,
    pub(super) warning_bg: Rgba,
    pub(super) error: Rgba,
    pub(super) on_error: Rgba,
    pub(super) error_bg: Rgba,
    pub(super) info_bg: Rgba,
    pub(super) live: Rgba,
    pub(super) connecting: Rgba,
}

impl Palette {
    pub(super) fn for_appearance(is_dark: bool, glass: bool) -> Self {
        if is_dark {
            let (backdrop, panel, surface, chip, border) = if glass {
                (
                    rgba(0x121316e0),
                    rgba(0x191b1f88),
                    rgba(0x1f2228a8),
                    rgba(0x13151999),
                    rgba(0xfff8f01c),
                )
            } else {
                (
                    rgb(0x131417),
                    rgb(0x191b20),
                    rgb(0x1e2127),
                    rgb(0x14161a),
                    rgba(0xfff8f016),
                )
            };
            Self {
                backdrop,
                panel,
                surface,
                chip,
                border,
                text: rgb(0xf5f2ec),
                muted: rgb(0xa8a39b),
                accent: rgb(0x87efd1),
                accent_hover: rgb(0xb1ffe7),
                on_accent: rgb(0x101715),
                active_bg: rgb(0x1c322f),
                hover: rgb(0x282c33),
                warning: rgb(0xffc994),
                warning_bg: rgba(0x3a2818d4),
                error: rgb(0xffa1a1),
                on_error: rgb(0x131417),
                error_bg: rgba(0x3f1d22d4),
                info_bg: rgba(0x173130d4),
                live: rgb(0x87efd1),
                connecting: rgb(0xffb383),
            }
        } else {
            let (backdrop, panel, surface, chip, border) = if glass {
                (
                    rgba(0xf7f4eee8),
                    rgba(0xede8deb8),
                    rgba(0xffffffd6),
                    rgba(0xe7e1d6b8),
                    rgba(0x1c19171e),
                )
            } else {
                (
                    rgb(0xf8f5ef),
                    rgb(0xefeae1),
                    rgb(0xffffff),
                    rgb(0xf2ede4),
                    rgba(0x1c19171a),
                )
            };
            Self {
                backdrop,
                panel,
                surface,
                chip,
                border,
                text: rgb(0x181614),
                muted: rgb(0x5c564e),
                accent: rgb(0x0b635b),
                accent_hover: rgb(0x084f48),
                on_accent: rgb(0xffffff),
                active_bg: rgb(0xd7ede6),
                hover: rgb(0xe4dfd5),
                warning: rgb(0x874508),
                warning_bg: rgba(0xfff0dbe8),
                error: rgb(0x9e1c26),
                on_error: rgb(0xffffff),
                error_bg: rgba(0xfde8e9e8),
                info_bg: rgba(0xe2f3eee8),
                live: rgb(0x0b635b),
                connecting: rgb(0x96420a),
            }
        }
    }
}

pub(super) fn row() -> Div {
    div().flex().items_center()
}
pub(super) fn column() -> Div {
    div().flex().flex_col()
}
pub(super) fn icon(name: Icon, size: f32) -> impl IntoElement {
    gpui_component::Icon::new(name).with_size(px(size))
}

/// Focus is drawn inside the control, so it moves nothing and no list clips it.
/// This teal holds 3:1 against the surfaces of both warm themes.
pub(super) const FOCUS: u32 = 0x198f79;

pub(super) fn focus_ring<S: gpui::Styled>(color: Rgba) -> impl FnOnce(S) -> S {
    move |style| {
        style.shadow(vec![BoxShadow {
            color: color.into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: true,
        }])
    }
}

/// Text a screen reader can reach. Plain strings are drawn but not exposed,
/// so controls keep those and carry a label instead.
pub(super) fn text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Text {
    Text::new(id.into(), text.into())
}

/// A choice or small action. The chosen one has a coloured outline too, so
/// that hue is not the only sign.
pub(super) fn pill(
    palette: Palette,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    button(id, label)
        .h(px(28.))
        .px_3()
        .gap_1p5()
        .bg(if active {
            palette.active_bg
        } else {
            palette.surface
        })
        .border_1()
        .border_color(if active {
            palette.accent
        } else {
            palette.border
        })
        .when(!active, |b| b.hover(move |s| s.bg(palette.hover)))
        .text_xs()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active { palette.accent } else { palette.text })
}

pub(super) fn segmented_track(palette: Palette) -> Div {
    row()
        .p(px(3.))
        .gap(px(2.))
        .rounded_lg()
        .bg(palette.chip)
        .border_1()
        .border_color(palette.border)
}

pub(super) fn segmented_option(
    palette: Palette,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    tab_button(id, label, active)
        .rounded_md()
        .h(px(26.))
        .px_2p5()
        .gap_1p5()
        .text_xs()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .when(active, |b| {
            b.bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .text_color(palette.accent)
        })
        .when(!active, |b| {
            b.text_color(palette.muted)
                .hover(move |s| s.bg(palette.hover).text_color(palette.text))
        })
}

fn meta_badge(palette: Palette, label: impl Into<SharedString>, highlighted: bool) -> Div {
    row()
        .h(px(22.))
        .px_2()
        .flex_shrink_0()
        .rounded_md()
        .bg(if highlighted {
            palette.active_bg
        } else {
            palette.chip
        })
        .border_1()
        .border_color(palette.border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(if highlighted {
            palette.accent
        } else {
            palette.muted
        })
        .child(label.into())
}

fn hint(text: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| Tooltip::new(text).build(window, cx)
}

/// A shortcut as the platform writes it.
const fn keys(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// Up to two letters or digits to stand in for a station without a logo.
fn station_initials(name: &str) -> String {
    let initials: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect();
    if initials.is_empty() {
        "♪".to_owned()
    } else {
        initials.to_uppercase()
    }
}

/// A station keeps its colour wherever it is listed.
fn station_color(url: &str) -> Rgba {
    const COLORS: [u32; 6] = [0xffb383, 0x9dbdff, 0xd0a6ff, 0x88dbcd, 0xf3da8d, 0xf29bae];
    let sum = url.bytes().fold(0_usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte.into())
    });
    rgb(COLORS[sum % COLORS.len()])
}

/// Directory tags arrive in lower case.
fn genre_label(genre: &str) -> String {
    let mut chars = genre.chars();
    chars
        .next()
        .map_or_default(|first| first.to_uppercase().chain(chars).collect())
}

/// Logos are drawn for a light page, so they get a clean plate in either theme.
const LOGO_PLATE: u32 = 0xece8df;

pub(super) fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label.into())
        .tab_index(0)
        .focus_visible(focus_ring(rgb(FOCUS)))
        .justify_center()
        .cursor_pointer()
        .flex_shrink_0()
        .rounded_full()
}

pub(super) fn tab_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Tab)
        .aria_label(label.into())
        .aria_selected(selected)
        .tab_index(0)
        .focus_visible(focus_ring(rgb(FOCUS)))
        .justify_center()
        .cursor_pointer()
        .flex_shrink_0()
        .rounded_full()
}

impl Desktop {
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let shortcut = if cfg!(target_os = "macos") {
            modifiers.platform
        } else {
            modifiers.control
        };
        if shortcut {
            if key == "f" {
                let focus_main = matches!(self.tab, Tab::Discover | Tab::Library)
                    || (self.tab == Tab::Recent && !self.showing_tracks());
                if focus_main {
                    self.input.update(cx, |input, cx| input.focus(window, cx));
                } else {
                    self.rail_input
                        .update(cx, |input, cx| input.focus(window, cx));
                }
            }
        } else if key == "escape" {
            if self.alert.is_some() {
                self.alert = None;
                cx.notify();
            } else if self.tab == Tab::Settings && self.settings_view == SettingsView::Licenses {
                self.open_settings(SettingsView::About, window, cx);
            } else {
                self.focus.focus(window, cx);
            }
        } else if self.focus.is_focused(window)
            || self.list_focus.is_focused(window)
            || self.rail_list_focus.is_focused(window)
        {
            match key {
                "space" if !event.is_held => self.toggle(cx),
                "left" if !event.is_held => self.step(false, cx),
                "right" if !event.is_held => self.step(true, cx),
                "up" | "down" => {
                    if matches!(self.tab, Tab::Discover | Tab::Library | Tab::Recent)
                        && self.list_len() > 0
                    {
                        self.list_focus.focus(window, cx);
                        cx.notify();
                    } else if !self.rail_rows.is_empty() {
                        self.rail_list_focus.focus(window, cx);
                        cx.notify();
                    }
                }
                _ => {}
            }
        }
    }

    /// Keys while the main station or track list has the focus.
    fn list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() || !self.list_focus.is_focused(window) {
            return;
        }
        let at = self.list_cursor;
        match event.keystroke.key.as_str() {
            "up" => self.move_list_cursor(at.saturating_sub(1), cx),
            "down" => self.move_list_cursor(at + 1, cx),
            "pageup" => self.move_list_cursor(at.saturating_sub(8), cx),
            "pagedown" => self.move_list_cursor(at + 8, cx),
            "home" => self.move_list_cursor(0, cx),
            "end" => self.move_list_cursor(usize::MAX, cx),
            "enter" | "space" if !event.is_held => self.activate_row(at, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Keys while the left rail station list has the focus.
    fn rail_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() || !self.rail_list_focus.is_focused(window) {
            return;
        }
        let at = self.rail_cursor;
        match event.keystroke.key.as_str() {
            "up" => self.move_rail_cursor(at.saturating_sub(1), cx),
            "down" => self.move_rail_cursor(at + 1, cx),
            "pageup" => self.move_rail_cursor(at.saturating_sub(8), cx),
            "pagedown" => self.move_rail_cursor(at + 8, cx),
            "home" => self.move_rail_cursor(0, cx),
            "end" => self.move_rail_cursor(usize::MAX, cx),
            "enter" | "space" if !event.is_held => self.activate_rail_row(at, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn palette(&self) -> Palette {
        Palette::for_appearance(self.is_dark, self.config.window_glass)
    }

    /// Room for the macOS traffic lights when the native titlebar is shown.
    fn rail_top_pad(&self) -> gpui::Pixels {
        if cfg!(target_os = "macos") && !self.config.hide_titlebar {
            px(40.)
        } else {
            px(14.)
        }
    }

    /// What is playing, and who or what it is from.
    fn deck_text(&self) -> (String, String) {
        let station = &self.player.current;
        if self.player.active()
            && let Some(track) = &self.now_playing
            && let Some(title) = &track.title
        {
            let detail = match &track.artist {
                Some(artist) => format!("{artist}  ·  {}", station.name),
                None => station.name.clone(),
            };
            (title.clone(), detail)
        } else {
            (station.name.clone(), genre_label(&station.genre))
        }
    }

    fn playback_badge_colors(&self, palette: Palette) -> (&'static str, Rgba) {
        match self.state {
            PlaybackState::Stopped => ("Ready", palette.muted),
            PlaybackState::Buffering(_) => ("Connecting", palette.connecting),
            PlaybackState::Playing(_) => ("Live", palette.live),
        }
    }

    fn station_artwork_badge(&self, station: &Station, size_px: f32) -> Div {
        let rounded = if size_px >= 40. { px(10.) } else { px(7.) };
        let badge = row()
            .justify_center()
            .size(px(size_px))
            .flex_shrink_0()
            .rounded(rounded)
            .overflow_hidden();
        if let Some(logo) = station
            .favicon
            .as_deref()
            .and_then(|url| self.artwork_manager.station_image(url))
        {
            badge.bg(rgb(LOGO_PLATE)).child(
                img(logo)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .rounded(rounded),
            )
        } else {
            let font_px = if size_px >= 40. {
                14.
            } else if size_px >= 36. {
                13.
            } else {
                11.
            };
            badge
                .bg(station_color(&station.url))
                .text_color(rgb(0x10151b))
                .text_size(px(font_px))
                .font_weight(FontWeight::BOLD)
                .child(station_initials(&station.name))
        }
    }

    fn current_artwork_box(&self, side: f32) -> Div {
        let palette = self.palette();
        let station = &self.player.current;
        let radius = if side >= 100. { px(14.) } else { px(8.) };
        let inner = if let Some(cover) = self.artwork_manager.album_image() {
            div().size_full().child(
                img(cover)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded(radius),
            )
        } else if let Some(logo) = station
            .favicon
            .as_deref()
            .and_then(|url| self.artwork_manager.station_image(url))
        {
            let logo_side = px((side * 0.68).max(24.));
            row().size_full().justify_center().bg(palette.chip).child(
                div().rounded(px(side * 0.08)).bg(rgb(LOGO_PLATE)).child(
                    img(logo)
                        .size(logo_side)
                        .object_fit(ObjectFit::Contain)
                        .rounded(px(side * 0.08)),
                ),
            )
        } else {
            div().size_full().child(
                img(self.default_artwork.clone())
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded(radius),
            )
        };
        inner
            .size(px(side))
            .flex_shrink_0()
            .rounded(radius)
            .border_1()
            .border_color(palette.border)
            .overflow_hidden()
    }

    fn station_subtitle(&self, station: &Station) -> String {
        use std::fmt::Write as _;

        let mut out = genre_label(&station.genre);
        let meta = self.station_meta.get(&station.url);
        if let Some(country) = meta.and_then(|m| m.country_code.as_deref()) {
            out.push_str("  ·  ");
            out.push_str(country);
        }
        if let Some(bitrate) = meta.and_then(|m| m.bitrate_kbps) {
            let _ = write!(out, "  ·  {bitrate} kbps");
        } else if let Some(codec) =
            directory::stream_codec_hint(&station.url).filter(|&c| c != "PLAYLIST")
        {
            out.push_str("  ·  ");
            out.push_str(codec);
        }
        out
    }

    fn sidebar_rail(&self, window: &Window, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let rail_width = (f32::from(window.viewport_size().width) * 0.27).clamp(240., 296.);
        let (status_label, status_color) = self.playback_badge_colors(palette);
        let active_playing = self.player.active();
        let buffering = matches!(self.state, PlaybackState::Buffering(_));

        let nav_item = |kind: Tab,
                        id: &'static str,
                        label: &'static str,
                        glyph: Icon,
                        trailing: Option<Div>| {
            let selected = self.tab == kind;
            tab_button(id, label, selected)
                .w_full()
                .h(px(34.))
                .px_2p5()
                .rounded_lg()
                .justify_between()
                .when(selected, |b| {
                    b.bg(palette.active_bg)
                        .border_1()
                        .border_color(palette.border)
                        .text_color(palette.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |b| {
                    b.border_1()
                        .border_color(rgba(0x00000000))
                        .text_color(palette.text)
                        .font_weight(FontWeight::MEDIUM)
                        .hover(move |s| s.bg(palette.hover))
                })
                .child(
                    row()
                        .gap_2p5()
                        .min_w_0()
                        .child(
                            div()
                                .text_color(if selected {
                                    palette.accent
                                } else {
                                    palette.muted
                                })
                                .child(icon(glyph, 16.)),
                        )
                        .child(div().text_sm().truncate().child(label)),
                )
                .children(trailing)
                .on_click(cx.listener(move |this, _, window, cx| this.switch(kind, window, cx)))
        };

        let now_playing_trailing = if buffering {
            Some(
                div().child(
                    Spinner::new()
                        .with_size(px(13.))
                        .color(palette.connecting.into()),
                ),
            )
        } else if active_playing {
            Some(
                div()
                    .text_color(palette.live)
                    .child(icon(Icon::AudioLines, 14.)),
            )
        } else {
            None
        };

        let count_chip = |count: usize| {
            div()
                .px_1p5()
                .py(px(1.))
                .rounded_full()
                .bg(palette.chip)
                .border_1()
                .border_color(palette.border)
                .text_xs()
                .text_color(palette.muted)
                .child(count.to_string())
        };

        let scope_tab = |scope: RailScope, id: &'static str, label: &'static str| {
            let active = self.rail_scope == scope;
            segmented_option(palette, id, label, active)
                .flex_1()
                .h(px(24.))
                .px_1()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.set_rail_scope(scope, cx);
                }))
        };

        let theme_icon = match self.config.appearance {
            AppearanceMode::System => Icon::Monitor,
            AppearanceMode::Light => Icon::Sun,
            AppearanceMode::Dark => Icon::Moon,
        };
        let in_settings = self.tab == Tab::Settings;

        column()
            .w(px(rail_width))
            .flex_shrink_0()
            .h_full()
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.border)
            .pt(self.rail_top_pad())
            // Brand + Live status header (draggable window handle)
            .child(
                row()
                    .w_full()
                    .h(px(36.))
                    .px_3p5()
                    .mb_2()
                    .justify_between()
                    .cursor_grab()
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        row()
                            .gap_2()
                            .min_w_0()
                            .child(
                                row()
                                    .size(px(26.))
                                    .rounded_lg()
                                    .bg(palette.active_bg)
                                    .border_1()
                                    .border_color(palette.border)
                                    .justify_center()
                                    .text_color(palette.accent)
                                    .child(icon(Icon::Radio, 16.)),
                            )
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text)
                                    .child("ShoutKit"),
                            ),
                    )
                    .child(
                        row()
                            .h(px(22.))
                            .px_2()
                            .gap_1p5()
                            .rounded_full()
                            .bg(palette.chip)
                            .border_1()
                            .border_color(palette.border)
                            .text_xs()
                            .text_color(status_color)
                            .child(if buffering {
                                Spinner::new()
                                    .with_size(px(10.))
                                    .color(status_color.into())
                                    .into_any_element()
                            } else {
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(status_color)
                                    .into_any_element()
                            })
                            .child(text("playback-status", status_label)),
                    ),
            )
            // Primary workspace nav
            .child(
                column()
                    .id("primary-tablist")
                    .role(Role::TabList)
                    .px_2p5()
                    .gap_0p5()
                    .child(nav_item(
                        Tab::NowPlaying,
                        "nav-now-playing",
                        "Now Playing",
                        Icon::Disc3,
                        now_playing_trailing,
                    ))
                    .child(nav_item(
                        Tab::Discover,
                        "nav-discover",
                        "Discover",
                        Icon::Compass,
                        None,
                    ))
                    .child(nav_item(
                        Tab::Library,
                        "nav-library",
                        "Saved Library",
                        Icon::Bookmark,
                        Some(count_chip(self.library.len())),
                    ))
                    .child(nav_item(
                        Tab::Recent,
                        "nav-recent",
                        "Recent & Tracks",
                        Icon::Clock,
                        (!self.app_state.heard_tracks.is_empty())
                            .then(|| count_chip(self.app_state.heard_tracks.len())),
                    )),
            )
            // Divider
            .child(div().mx_3().my_2().h(px(1.)).bg(palette.border))
            // Stations Dial Header + Import button
            .child(
                row()
                    .px_3p5()
                    .mb_1p5()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.muted)
                            .child("STATIONS"),
                    )
                    .child(
                        button("rail-import", "Import stations")
                            .size(px(24.))
                            .rounded_md()
                            .text_color(palette.muted)
                            .hover(move |s| s.bg(palette.hover).text_color(palette.accent))
                            .tooltip(hint("Import stations (.pls, .m3u, .json)"))
                            .child(icon(Icon::Plus, 15.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle_focus(window, cx);
                                this.import_library_dialog(window, cx);
                            })),
                    ),
            )
            // 3-way segmented scope switcher
            .child(
                div().px_3().mb_2().child(
                    segmented_track(palette)
                        .id("rail-scope-tabs")
                        .role(Role::TabList)
                        .w_full()
                        .child(scope_tab(RailScope::Saved, "rail-scope-saved", "Saved"))
                        .child(scope_tab(RailScope::Recent, "rail-scope-recent", "Recent"))
                        .child(scope_tab(RailScope::Picks, "rail-scope-picks", "Picks")),
                ),
            )
            // Compact rail filter input
            .child(
                div().px_3().mb_1p5().child(
                    Input::new(&self.rail_input)
                        .small()
                        .cleanable(true)
                        .prefix(icon(Icon::Search, 14.)),
                ),
            )
            // Virtualized station rail list
            .child(self.rail_station_list(cx))
            // Utility Footer
            .child(
                row()
                    .h(px(44.))
                    .px_2p5()
                    .border_t_1()
                    .border_color(palette.border)
                    .justify_between()
                    .child(
                        button("nav-settings", "Settings")
                            .h(px(30.))
                            .px_2p5()
                            .rounded_lg()
                            .gap_2()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .when(in_settings, |b| {
                                b.bg(palette.active_bg)
                                    .border_1()
                                    .border_color(palette.border)
                                    .text_color(palette.accent)
                            })
                            .when(!in_settings, |b| {
                                b.text_color(palette.muted)
                                    .hover(move |s| s.bg(palette.hover).text_color(palette.text))
                            })
                            .tooltip(hint(keys("Settings  ⌘,", "Settings  Ctrl+,")))
                            .child(icon(Icon::Settings, 15.))
                            .child("Settings")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsView::General, window, cx);
                            })),
                    )
                    .child(
                        button("rail-theme", "Cycle color theme")
                            .size(px(30.))
                            .rounded_lg()
                            .text_color(palette.muted)
                            .hover(move |s| s.bg(palette.hover).text_color(palette.text))
                            .tooltip(hint("Switch theme (System / Light / Dark)"))
                            .child(icon(theme_icon, 15.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle_focus(window, cx);
                                this.cycle_appearance_mode(window, cx);
                            })),
                    ),
            )
    }

    fn rail_station_list(&self, cx: &Context<Self>) -> Stateful<Div> {
        let palette = self.palette();
        let count = self.rail_rows.len();
        if count == 0 {
            let filtering = !self.rail_input.read(cx).value().trim().is_empty();
            let (msg, show_picks) = if filtering {
                ("No stations match this filter.", false)
            } else {
                match self.rail_scope {
                    RailScope::Saved => ("No saved stations yet.", true),
                    RailScope::Recent => ("Play a station to see it here.", true),
                    RailScope::Picks => ("No featured stations available.", false),
                }
            };
            return column()
                .id("rail-list-empty")
                .flex_1()
                .min_h_0()
                .px_4()
                .py_6()
                .gap_2p5()
                .items_center()
                .text_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(text("rail-empty-msg", msg)),
                )
                .when(show_picks, |c| {
                    c.child(
                        pill(palette, "rail-switch-picks", "Browse Picks", false)
                            .h(px(26.))
                            .px_3()
                            .child("Browse Picks")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle_focus(window, cx);
                                this.set_rail_scope(RailScope::Picks, cx);
                            })),
                    )
                });
        }

        div()
            .id("rail-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px_2()
            .pb_2()
            .track_focus(&self.rail_list_focus)
            .role(Role::ListBox)
            .aria_label("Stations")
            .on_key_down(cx.listener(Self::rail_list_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    window.prevent_default();
                }),
            )
            .child(
                uniform_list(
                    "rail-stations",
                    count,
                    cx.processor(
                        move |this, range: std::ops::Range<usize>, window: &mut Window, cx| {
                            this.note_visible_rail_range(range.clone());
                            let cursor = (this.rail_list_focus.is_focused(window)
                                && window.last_input_was_keyboard())
                            .then_some(this.rail_cursor);
                            range
                                .map(|i| this.rail_station_row(i, cursor == Some(i), cx))
                                .collect::<Vec<_>>()
                        },
                    ),
                )
                .track_scroll(&self.rail_scroll)
                .flex_1()
                .min_h_0(),
            )
    }

    fn rail_station_row(&self, i: usize, at_cursor: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let station = &self.rail_rows[i];
        let selected = self.player.current.url == station.url;
        let active = selected && self.player.active();
        let saved = self.is_saved(station);
        let status = match (selected, &self.state) {
            (false, _) => None,
            (true, PlaybackState::Buffering(_)) => Some(
                Spinner::new()
                    .with_size(px(13.))
                    .color(palette.connecting.into())
                    .into_any_element(),
            ),
            (true, _) if active => Some(
                div()
                    .text_color(palette.live)
                    .child(icon(Icon::AudioLines, 14.))
                    .into_any_element(),
            ),
            (true, _) => Some(
                div()
                    .text_color(palette.muted)
                    .child(icon(Icon::Play, 12.))
                    .into_any_element(),
            ),
        };

        div().w_full().h(px(52.)).py(px(1.)).child(
            row()
                .h_full()
                .w_full()
                .px_2()
                .rounded_lg()
                .overflow_hidden()
                .group("rail-row")
                .when(selected, |s| s.bg(palette.active_bg))
                .when(!selected, |s| s.hover(move |s| s.bg(palette.hover)))
                .when(at_cursor, focus_ring(rgb(FOCUS)))
                .child(
                    row()
                        .id(("rail-tune", i))
                        .role(Role::Button)
                        .aria_label(format!(
                            "{} {}",
                            if active { "Stop" } else { "Play" },
                            station.name
                        ))
                        .aria_selected(selected)
                        .when(
                            at_cursor,
                            gpui::StatefulInteractiveElement::aria_active_descendant,
                        )
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap_2p5()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settle_focus(window, cx);
                            this.activate_rail_row(i, cx);
                        }))
                        .child(self.station_artwork_badge(station, 32.))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .line_height(px(17.))
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if selected {
                                            palette.accent
                                        } else {
                                            palette.text
                                        })
                                        .child(station.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .line_height(px(15.))
                                        .text_color(palette.muted)
                                        .child(genre_label(&station.genre)),
                                ),
                        )
                        .children(status),
                )
                .child(
                    button(
                        ("rail-save", i),
                        format!(
                            "{} {}",
                            if saved {
                                "Remove from library:"
                            } else {
                                "Save to library:"
                            },
                            station.name
                        ),
                    )
                    .tab_stop(false)
                    .size(px(26.))
                    .ml_1()
                    .hover(move |s| s.bg(palette.chip))
                    .text_color(if saved { palette.accent } else { palette.muted })
                    .child(icon(
                        if saved {
                            Icon::BookmarkCheck
                        } else {
                            Icon::Bookmark
                        },
                        14.,
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.save_rail_row(i, cx);
                    })),
                ),
        )
    }

    fn stage_header(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let (title, subtitle): (String, String) = match self.tab {
            Tab::NowPlaying => {
                let sub = if self.player.active() {
                    "Live broadcast & station inspector".to_owned()
                } else {
                    "Choose a station from the rail or queue".to_owned()
                };
                ("Now Playing".to_owned(), sub)
            }
            Tab::Discover => (
                "Discover".to_owned(),
                if self.showing_results {
                    "Live search results from Radio Browser".to_owned()
                } else {
                    "Featured picks & worldwide Radio Browser directory".to_owned()
                },
            ),
            Tab::Library => (
                "Saved Library".to_owned(),
                format!(
                    "{} stored locally",
                    super::station_count(self.library.len())
                ),
            ),
            Tab::Recent => (
                "Recent & Tracks".to_owned(),
                "Listening history kept only on this device".to_owned(),
            ),
            Tab::Settings => (
                "Settings".to_owned(),
                match self.settings_view {
                    SettingsView::General => "Startup, privacy & backups".to_owned(),
                    SettingsView::Audio => "Equalizer & sleep timer".to_owned(),
                    SettingsView::Appearance => "Theme, glass & window chrome".to_owned(),
                    SettingsView::Diagnostics => "System status & logs".to_owned(),
                    SettingsView::About => "Updates, credits & links".to_owned(),
                    SettingsView::Licenses => "Open source licenses & notices".to_owned(),
                },
            ),
        };

        let mut actions = row().gap_2().flex_shrink_0();
        match self.tab {
            Tab::NowPlaying => {
                let saved = self.is_saved(&self.player.current);
                actions = actions
                    .child(
                        pill(
                            palette,
                            "header-save",
                            if saved {
                                "Remove from library"
                            } else {
                                "Save to library"
                            },
                            saved,
                        )
                        .child(icon(
                            if saved {
                                Icon::BookmarkCheck
                            } else {
                                Icon::Bookmark
                            },
                            13.,
                        ))
                        .child(if saved { "Saved" } else { "Save" })
                        .tooltip(hint(keys("Save station  ⌘D", "Save station  Ctrl+D")))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settle_focus(window, cx);
                            this.save(this.player.current.clone(), cx);
                        })),
                    )
                    .child(
                        pill(palette, "header-discover", "Discover Channels", false)
                            .child(icon(Icon::Compass, 13.))
                            .child("Discover")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.switch(Tab::Discover, window, cx);
                            })),
                    );
            }
            Tab::Discover => {
                if self.showing_results {
                    actions = actions.child(
                        pill(
                            palette,
                            "header-reset-featured",
                            "Show featured stations",
                            false,
                        )
                        .child("Featured")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.select_genre(None, window, cx);
                        })),
                    );
                }
                actions = actions.child(meta_badge(palette, "Radio Browser", false));
            }
            Tab::Library => {
                actions = actions
                    .child(
                        pill(palette, "header-import", "Import stations", false)
                            .child(icon(Icon::Plus, 13.))
                            .child("Import…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle_focus(window, cx);
                                this.import_library_dialog(window, cx);
                            })),
                    )
                    .child(
                        pill(palette, "header-backup", "Save backup", false)
                            .child(icon(Icon::Download, 13.))
                            .child("Backup…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle_focus(window, cx);
                                this.export_library_dialog(window, cx);
                            })),
                    );
            }
            Tab::Recent => {
                let has_recent = match self.recent_view {
                    RecentView::Stations => !self.app_state.recent_stations.is_empty(),
                    RecentView::Tracks => !self.app_state.heard_tracks.is_empty(),
                };
                actions = actions.child(
                    segmented_track(palette)
                        .id("recent-segmented")
                        .role(Role::TabList)
                        .child(
                            segmented_option(
                                palette,
                                "recent-stations",
                                "Recent stations",
                                self.recent_view == RecentView::Stations,
                            )
                            .child(format!(
                                "Stations · {}",
                                self.app_state.recent_stations.len()
                            ))
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.set_recent_view(RecentView::Stations, cx);
                                },
                            )),
                        )
                        .child(
                            segmented_option(
                                palette,
                                "recent-tracks",
                                "Heard tracks",
                                self.recent_view == RecentView::Tracks,
                            )
                            .child(format!("Tracks · {}", self.app_state.heard_tracks.len()))
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.set_recent_view(RecentView::Tracks, cx);
                                },
                            )),
                        ),
                );
                if has_recent {
                    actions = actions.child(
                        pill(palette, "clear-recent", "Clear this list", false)
                            .child("Clear…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle_focus(window, cx);
                                this.clear_recents(window, cx);
                            })),
                    );
                }
            }
            Tab::Settings => {
                actions =
                    actions.child(meta_badge(palette, super::settings::version_label(), false));
            }
        }

        let header_top_pad = if cfg!(target_os = "macos") && !self.config.hide_titlebar {
            px(24.)
        } else {
            px(0.)
        };
        let header_h = if cfg!(target_os = "macos") && !self.config.hide_titlebar {
            px(80.)
        } else {
            px(56.)
        };

        row()
            .w_full()
            .h(header_h)
            .flex_shrink_0()
            .pt(header_top_pad)
            .px_6()
            .border_b_1()
            .border_color(palette.border)
            .justify_between()
            .gap_4()
            .overflow_hidden()
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .cursor_grab()
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        column()
                            .min_w_0()
                            .child(
                                div()
                                    .id("stage-heading")
                                    .role(Role::Heading)
                                    .aria_level(1)
                                    .aria_label(title.clone())
                                    .truncate()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(palette.muted)
                                    .child(subtitle),
                            ),
                    ),
            )
            .child(actions)
    }

    fn now_playing_stage(&self, window: &Window, right_width: f32, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let viewport_h = f32::from(window.viewport_size().height);
        let short = viewport_h < 600.;
        let top_h = if cfg!(target_os = "macos") && !self.config.hide_titlebar {
            36.
        } else {
            16.
        };
        let art_budget_h = viewport_h - top_h - if self.alert.is_some() { 410. } else { 320. };
        let art_side = (right_width * 0.38).min(art_budget_h).clamp(108., 252.);

        let station = &self.player.current;
        let active = self.player.active();
        let buffering = matches!(self.state, PlaybackState::Buffering(_));
        let (status_label, status_color) = self.playback_badge_colors(palette);
        let has_track = active && self.now_playing.as_ref().is_some_and(|t| t.title.is_some());
        let (hero_title, hero_detail) = self.deck_text();
        let station_sub = self.station_subtitle(station);
        let subtitle = if has_track {
            hero_detail
        } else {
            station_sub.clone()
        };
        let apple_music_url = self
            .artwork_manager
            .active_track_view_url()
            .map(str::to_owned);
        let saved = self.is_saved(station);
        let eq = self.config.equalizer_preset;
        let eq_active = eq != EqualizerPreset::Normal;
        let sleep_active = self.sleep_remaining_secs.is_some();
        let sleep_label = match self.sleep_remaining_secs {
            Some(secs) => format!("Sleep {:02}:{:02}", secs / 60, secs % 60),
            None => "Sleep".to_owned(),
        };
        let sleep_name = self
            .sleep_remaining_secs
            .map_or("Sleep timer, off".to_owned(), |secs| {
                format!("Sleep timer, {} minutes left", secs.div_ceil(60))
            });
        let percent = self.config.volume_percent;

        let skip =
            |forward: bool| {
                let (id, label, tip, glyph) = if forward {
                    (
                        "hero-next",
                        "Next station",
                        "Next station  →",
                        Icon::SkipForward,
                    )
                } else {
                    (
                        "hero-previous",
                        "Previous station",
                        "Previous station  ←",
                        Icon::SkipBack,
                    )
                };
                let base = button(id, label)
                    .size(px(44.))
                    .text_color(palette.text)
                    .child(icon(glyph, 20.));
                if self.play_queue.len() < 2 {
                    return base.opacity(0.3).cursor_default().tab_stop(false).on_click(
                        cx.listener(|this, _, window, cx| this.settle_focus(window, cx)),
                    );
                }
                base.hover(move |s| s.bg(palette.hover))
                    .tooltip(hint(tip))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.step(forward, cx);
                    }))
            };

        let mut pills_row = row()
            .gap_2()
            .justify_center()
            .flex_wrap()
            .child(
                pill(palette, "hero-sleep", &sleep_name, sleep_active)
                    .h(px(30.))
                    .when(!sleep_active, |b| b.bg(palette.chip))
                    .tooltip(hint("Stop playing after 15, 30, 60 or 90 minutes"))
                    .child(icon(Icon::Timer, 13.))
                    .child(sleep_label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.cycle_sleep_timer(cx);
                    })),
            )
            .child(
                pill(
                    palette,
                    "hero-eq",
                    format!("Equalizer, {}", eq.label()),
                    eq_active,
                )
                .h(px(30.))
                .when(!eq_active, |b| b.bg(palette.chip))
                .tooltip(hint("Equalizer: flat, bass, vocal or treble"))
                .child(icon(Icon::SlidersHorizontal, 13.))
                .child(eq.label())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.cycle_equalizer(cx);
                })),
            )
            .child(
                pill(
                    palette,
                    "hero-save",
                    if saved {
                        "Remove from library"
                    } else {
                        "Save to library"
                    },
                    saved,
                )
                .h(px(30.))
                .when(!saved, |b| b.bg(palette.chip))
                .tooltip(hint(keys(
                    "Keep this station in your library  ⌘D",
                    "Keep this station in your library  Ctrl+D",
                )))
                .child(icon(
                    if saved {
                        Icon::BookmarkCheck
                    } else {
                        Icon::Bookmark
                    },
                    13.,
                ))
                .child(if saved { "Saved" } else { "Save" })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.save(this.player.current.clone(), cx);
                })),
            );
        if has_track {
            pills_row = pills_row.child(
                pill(palette, "hero-copy-track", "Copy current track", false)
                    .h(px(30.))
                    .bg(palette.chip)
                    .child(icon(Icon::Copy, 13.))
                    .child("Copy Track")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.copy_current_track(cx);
                    })),
            );
        }
        if let Some(url) = apple_music_url {
            pills_row = pills_row.child(
                pill(palette, "hero-apple-music", "Open in Apple Music", false)
                    .h(px(30.))
                    .bg(palette.chip)
                    .child(icon(Icon::ExternalLink, 13.))
                    .child("Apple Music")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settle_focus(window, cx);
                        cx.open_url(&url);
                    })),
            );
        }

        column()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .h(px(top_h))
                    .flex_shrink_0()
                    .cursor_grab()
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    }),
            )
            .when_some(self.alert.as_ref(), |s, alert| {
                s.child(div().px_8().pb_2().child(self.alert_banner(alert, cx)))
            })
            .child(
                column()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px_8()
                    .pb_6()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        column()
                            .w_full()
                            .max_w(px(460.))
                            .items_center()
                            .text_center()
                            .gap(if short { px(12.) } else { px(18.) })
                            .child(
                                row()
                                    .h(px(24.))
                                    .px_2p5()
                                    .gap_1p5()
                                    .rounded_full()
                                    .bg(if active {
                                        palette.active_bg
                                    } else {
                                        palette.chip
                                    })
                                    .border_1()
                                    .border_color(palette.border)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(status_color)
                                    .child(if buffering {
                                        Spinner::new()
                                            .with_size(px(10.))
                                            .color(status_color.into())
                                            .into_any_element()
                                    } else {
                                        div()
                                            .size(px(6.))
                                            .rounded_full()
                                            .bg(status_color)
                                            .into_any_element()
                                    })
                                    .child(status_label),
                            )
                            .child(self.current_artwork_box(art_side).shadow_lg())
                            .child(
                                column()
                                    .w_full()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w_full()
                                            .line_clamp(2)
                                            .text_ellipsis()
                                            .text_size(px(24.))
                                            .line_height(px(30.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text)
                                            .child(text("now-playing-title", hero_title)),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .truncate()
                                            .text_size(px(15.))
                                            .line_height(px(21.))
                                            .font_weight(if has_track {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if has_track {
                                                palette.accent
                                            } else {
                                                palette.muted
                                            })
                                            .child(text("now-playing-detail", subtitle)),
                                    )
                                    .when(has_track, |c| {
                                        c.child(
                                            div()
                                                .w_full()
                                                .truncate()
                                                .text_size(px(12.))
                                                .line_height(px(16.))
                                                .text_color(palette.muted)
                                                .child(station_sub),
                                        )
                                    }),
                            )
                            .child(
                                row()
                                    .gap_5()
                                    .justify_center()
                                    .child(skip(false))
                                    .child(
                                        button("hero-toggle", if active { "Stop" } else { "Play" })
                                            .size(px(60.))
                                            .bg(palette.accent)
                                            .text_color(palette.on_accent)
                                            .focus_visible(move |s| {
                                                s.shadow(vec![BoxShadow {
                                                    color: palette.text.into(),
                                                    offset: point(px(0.), px(0.)),
                                                    blur_radius: px(0.),
                                                    spread_radius: px(3.),
                                                    inset: false,
                                                }])
                                            })
                                            .tooltip(hint(if active {
                                                "Stop  Space"
                                            } else {
                                                "Play  Space"
                                            }))
                                            .hover(move |s| s.bg(palette.accent_hover))
                                            .child(icon(
                                                if active { Icon::Square } else { Icon::Play },
                                                26.,
                                            ))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.settle_focus(window, cx);
                                                this.toggle(cx);
                                            })),
                                    )
                                    .child(skip(true)),
                            )
                            .child(
                                row()
                                    .w_full()
                                    .max_w(px(260.))
                                    .gap_2()
                                    .text_color(palette.muted)
                                    .child(
                                        button(
                                            "hero-mute",
                                            if percent == 0 { "Unmute" } else { "Mute" },
                                        )
                                        .size(px(28.))
                                        .hover(move |s| {
                                            s.bg(palette.hover).text_color(palette.text)
                                        })
                                        .tooltip(hint(if percent == 0 { "Unmute" } else { "Mute" }))
                                        .child(icon(
                                            if percent == 0 {
                                                Icon::VolumeX
                                            } else {
                                                Icon::Volume2
                                            },
                                            17.,
                                        ))
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.settle_focus(window, cx);
                                                this.toggle_mute(window, cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Slider::new(&self.volume)
                                                .accessibility_label("Volume")
                                                .bg(palette.accent)
                                                .text_color(rgb(0xffffff)),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .w(px(36.))
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_right()
                                            .child(format!("{percent}%")),
                                    ),
                            )
                            .child(pills_row),
                    ),
            )
    }

    pub(super) fn alert_banner(
        &self,
        alert: &DisplayableAlert,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let palette = self.palette();
        let (bg, fg, glyph) = match alert.severity() {
            AlertSeverity::Error => (palette.error_bg, palette.error, Icon::TriangleAlert),
            AlertSeverity::Warning => (palette.warning_bg, palette.warning, Icon::TriangleAlert),
            AlertSeverity::Info => (palette.info_bg, palette.accent, Icon::Info),
        };
        let mut actions_row = row().gap_2().flex_wrap().pt_1();
        let confirming = matches!(alert, DisplayableAlert::ConfirmClearHistory { .. });
        for (idx, action) in alert.actions().into_iter().enumerate() {
            let dismiss = action == AlertAction::Dismiss;
            if dismiss && !confirming {
                continue;
            }
            let destructive = action.is_destructive();
            let label = if dismiss { "Cancel" } else { action.label() };
            let btn_bg = if destructive {
                palette.error
            } else if idx == 0 {
                palette.surface
            } else {
                palette.chip
            };
            let btn_fg = if destructive {
                palette.on_error
            } else if idx == 0 {
                fg
            } else {
                palette.text
            };
            actions_row = actions_row.child(
                button(("alert-action", idx), label)
                    .h(px(28.))
                    .px_3()
                    .bg(btn_bg)
                    .border_1()
                    .border_color(palette.border)
                    .hover(move |s| s.opacity(0.88))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(btn_fg)
                    .when(dismiss, |b| b.track_focus(&self.cancel_focus))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.handle_alert_action(action, window, cx);
                    })),
            );
        }

        column()
            .id("alert-banner")
            .w_full()
            .role(Role::Alert)
            .p_3()
            .rounded_xl()
            .bg(bg)
            .border_1()
            .border_color(palette.border)
            .gap_1()
            .child(
                row()
                    .justify_between()
                    .gap_2()
                    .child(
                        row()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .text_color(fg)
                            .child(icon(glyph, 16.))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(text("alert-title", alert.title())),
                            ),
                    )
                    .child(
                        button("alert-close", "Dismiss alert")
                            .size(px(24.))
                            .text_color(palette.muted)
                            .hover(move |s| s.bg(palette.hover))
                            .child(icon(Icon::X, 14.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus.focus(window, cx);
                                this.alert = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(palette.text)
                    .child(text("alert-message", alert.message())),
            )
            .when_some(alert.recovery_suggestion(), |c, suggestion| {
                c.child(
                    div()
                        .text_sm()
                        .text_color(palette.muted)
                        .child(text("alert-recovery", suggestion)),
                )
            })
            .child(actions_row)
    }

    /// The page behind a list row, which keeps its state under the pointer.
    fn row_shell(&self, selected: bool, at_cursor: bool) -> Div {
        let palette = self.palette();
        row()
            .h_full()
            .w_full()
            .px_3()
            .rounded_lg()
            .when(selected, |s| s.bg(palette.active_bg))
            .when(!selected, |s| s.hover(move |s| s.bg(palette.hover)))
            .when(at_cursor, focus_ring(rgb(FOCUS)))
    }

    fn station(&self, i: usize, at_cursor: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let station = &self.rows[i];
        let selected = self.player.current.url == station.url;
        let active = selected && self.player.active();
        let saved = self.is_saved(station);
        let subtitle = self.station_subtitle(station);
        let status = match (selected, &self.state) {
            (false, _) => None,
            (true, PlaybackState::Buffering(_)) => Some(
                Spinner::new()
                    .with_size(px(16.))
                    .color(palette.connecting.into())
                    .into_any_element(),
            ),
            (true, _) => Some(
                icon(if active { Icon::AudioLines } else { Icon::Play }, 16.).into_any_element(),
            ),
        };
        div().w_full().h(px(64.)).py(px(2.)).child(
            self.row_shell(selected, at_cursor)
                .overflow_hidden()
                .child(
                    row()
                        .id(("tune", i))
                        .role(Role::Button)
                        .aria_label(format!(
                            "{} {}",
                            if active { "Stop" } else { "Play" },
                            station.name
                        ))
                        .aria_selected(selected)
                        .when(
                            at_cursor,
                            gpui::StatefulInteractiveElement::aria_active_descendant,
                        )
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap_3()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settle_focus(window, cx);
                            this.activate_row(i, cx);
                        }))
                        .child(self.station_artwork_badge(station, 42.))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(14.))
                                        .line_height(px(19.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if selected {
                                            palette.accent
                                        } else {
                                            palette.text
                                        })
                                        .child(station.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .text_color(palette.muted)
                                        .child(subtitle),
                                ),
                        )
                        .children(status.map(|s| div().mr_2().text_color(palette.accent).child(s))),
                )
                .child(
                    button(
                        ("save", i),
                        format!(
                            "{} {}",
                            if saved {
                                "Remove from library:"
                            } else {
                                "Save to library:"
                            },
                            station.name
                        ),
                    )
                    .tab_stop(false)
                    .size(px(34.))
                    .hover(move |s| s.bg(palette.chip))
                    .text_color(if saved { palette.accent } else { palette.muted })
                    .child(icon(
                        if saved {
                            Icon::BookmarkCheck
                        } else {
                            Icon::Bookmark
                        },
                        18.,
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.save_row(i, cx);
                    })),
                ),
        )
    }

    fn heard_track_row(&self, i: usize, at_cursor: bool, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let track = &self.app_state.heard_tracks[i];
        let subtitle = match &track.artist {
            Some(artist) => format!("{artist}  ·  {}", track.station_name),
            None => track.station_name.clone(),
        };
        div().w_full().h(px(58.)).py(px(2.)).child(
            self.row_shell(false, at_cursor)
                .id(("stage-track", i))
                .overflow_hidden()
                .role(Role::Button)
                .aria_label(format!("Copy {}, {subtitle}", track.title))
                .when(
                    at_cursor,
                    gpui::StatefulInteractiveElement::aria_active_descendant,
                )
                .group("track")
                .cursor_pointer()
                .gap_3()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.activate_row(i, cx);
                }))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .line_height(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text)
                                .child(track.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(palette.muted)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .p(px(9.))
                        .text_color(palette.muted)
                        .group_hover("track", move |s| s.text_color(palette.accent))
                        .child(icon(Icon::Copy, 16.)),
                ),
        )
    }

    fn genre_pills(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let choice = |label: &'static str, tag: Option<&'static str>| {
            let active = self.active_genre == tag && (!self.showing_results || tag.is_some());
            pill(palette, label, label, active)
                .aria_selected(active)
                .child(label)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.select_genre(tag, window, cx)),
                )
        };
        let mut bar = row().gap_2().flex_wrap().child(choice("All", None));
        for &(label, tag) in directory::GENRES {
            bar = bar.child(choice(label, Some(tag)));
        }
        bar
    }

    /// What the list on screen is, and how many rows it has.
    fn caption(&self, cx: &Context<Self>) -> (&'static str, usize) {
        let filtering = !self.input.read(cx).value().trim().is_empty();
        let caption = match self.tab {
            Tab::Recent if self.showing_tracks() => "Heard tracks",
            Tab::Discover if self.showing_results => directory::GENRES
                .iter()
                .find(|(_, tag)| Some(*tag) == self.active_genre)
                .map_or("Search results", |(label, _)| *label),
            Tab::NowPlaying => "Channel queue",
            Tab::Settings => "Settings",
            _ if filtering => "Matches",
            Tab::Library => "Saved stations",
            Tab::Recent => "Recently played",
            Tab::Discover => "Featured and popular",
        };
        (caption, self.list_len())
    }

    /// Why the list is empty, and what to do about it.
    fn empty_hint(&self) -> &'static str {
        if self.showing_tracks() {
            "Songs that stations announce while you listen show up here."
        } else if self.search.is_some() {
            "Searching Radio Browser…"
        } else if self.last_failed_query.is_some() {
            "The station directory could not be reached. Check your connection."
        } else if self.showing_results {
            "No stations found. Try another name, or pick a genre above."
        } else {
            match self.tab {
                Tab::Discover => "Not in this list. Press Enter to search online.",
                Tab::Recent if self.app_state.recent_stations.is_empty() => {
                    "Stations you play show up here."
                }
                Tab::Recent => "No recent stations match.",
                _ if self.library.is_empty() => {
                    "Bookmark a station or import a playlist to build your library."
                }
                _ => "No saved stations match.",
            }
        }
    }

    fn empty_state(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let searching = self.search.is_some();
        let can_retry = !searching && self.last_failed_query.is_some();
        let empty_library = self.tab == Tab::Library && self.library.is_empty();
        let glyph = match self.tab {
            _ if self.showing_tracks() => Icon::AudioLines,
            Tab::Library => Icon::Bookmark,
            _ => Icon::Radio,
        };
        column()
            .p_8()
            .gap_3()
            .items_center()
            .text_center()
            .child(if searching {
                Spinner::new()
                    .with_size(px(22.))
                    .color(palette.accent.into())
                    .into_any_element()
            } else {
                div()
                    .text_color(palette.muted)
                    .child(icon(glyph, 26.))
                    .into_any_element()
            })
            .child(
                div()
                    .max_w(px(340.))
                    .text_sm()
                    .text_color(palette.muted)
                    .child(text("empty-hint", self.empty_hint())),
            )
            .when(can_retry, |c| {
                c.child(
                    pill(palette, "empty-retry", "Retry", false)
                        .child(icon(Icon::RefreshCw, 13.))
                        .child("Retry")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.retry_failed_search(cx);
                        })),
                )
            })
            .when(empty_library, |c| {
                c.child(
                    row()
                        .gap_2()
                        .child(
                            pill(palette, "empty-browse-discover", "Browse Discover", true)
                                .child(icon(Icon::Compass, 13.))
                                .child("Browse Discover")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.switch(Tab::Discover, window, cx);
                                })),
                        )
                        .child(
                            pill(palette, "empty-import-library", "Import Stations…", false)
                                .child(icon(Icon::Plus, 13.))
                                .child("Import Stations…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.import_library_dialog(window, cx);
                                })),
                        ),
                )
            })
    }

    fn search_row(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let searching = self.search.is_some();
        row()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.input)
                        .cleanable(true)
                        .prefix(icon(Icon::Search, 16.)),
                ),
            )
            .when(self.tab == Tab::Discover, |s| {
                s.child(
                    pill(palette, "search", "Search Radio Browser", false)
                        .h(px(32.))
                        .px_4()
                        .text_sm()
                        .map(|b| {
                            if searching {
                                b.text_color(palette.muted)
                                    .cursor_default()
                                    .child("Searching…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.settle_focus(window, cx);
                                    }))
                            } else {
                                b.text_color(palette.accent).child("Search").on_click(
                                    cx.listener(|this, _, window, cx| this.submit(window, cx)),
                                )
                            }
                        }),
                )
            })
    }

    fn list(&self, caption: &'static str, count: usize, cx: &Context<Self>) -> Stateful<Div> {
        let tracks = self.showing_tracks();
        div()
            .id("list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(count > 0, |list| {
                list.track_focus(&self.list_focus)
                    .role(Role::ListBox)
                    .aria_label(caption)
                    .on_key_down(cx.listener(Self::list_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.focus.focus(window, cx);
                            window.prevent_default();
                        }),
                    )
            })
            .child(
                uniform_list(
                    if tracks { "heard-tracks" } else { "stations" },
                    count,
                    cx.processor(
                        move |this, range: std::ops::Range<usize>, window: &mut Window, cx| {
                            this.note_visible_list_range(range.clone());
                            let cursor = (this.list_focus.is_focused(window)
                                && window.last_input_was_keyboard())
                            .then_some(this.list_cursor);
                            range
                                .map(|i| {
                                    let at_cursor = cursor == Some(i);
                                    if tracks {
                                        this.heard_track_row(i, at_cursor, cx)
                                    } else {
                                        this.station(i, at_cursor, cx)
                                    }
                                })
                                .collect::<Vec<_>>()
                        },
                    ),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0(),
            )
    }

    fn channel_browser_stage(&self, window: &Window, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let discover = self.tab == Tab::Discover;
        let (caption, count) = self.caption(cx);
        let cramped = self.alert.is_some() && window.viewport_size().height < px(600.);
        let explained = matches!(
            self.alert,
            Some(DisplayableAlert::DirectoryUnavailable { .. })
        );
        column()
            .flex_1()
            .min_h_0()
            .px_6()
            .pt_4()
            .gap_3()
            .when(!self.showing_tracks(), |s| s.child(self.search_row(cx)))
            .when(discover && !cramped, |s| s.child(self.genre_pills(cx)))
            .child(
                row()
                    .px_2()
                    .justify_between()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.muted)
                    .child(text("list-caption", format!("{caption}  ·  {count}")))
                    .when(discover && self.showing_results, |s| {
                        s.child("Radio Browser")
                    }),
            )
            .when(count == 0 && !explained, |s| s.child(self.empty_state(cx)))
            .child(self.list(caption, count, cx))
    }

    fn bottom_player_bar(&self, right_width: f32, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let active = self.player.active();
        let saved = self.is_saved(&self.player.current);
        let (heading, subtitle) = self.deck_text();
        let percent = self.config.volume_percent;
        let show_percent = right_width >= 540.;

        let skip = |forward: bool| {
            let (id, label, tip, glyph) = if forward {
                (
                    "bar-next",
                    "Next station",
                    "Next station  →",
                    Icon::SkipForward,
                )
            } else {
                (
                    "bar-previous",
                    "Previous station",
                    "Previous station  ←",
                    Icon::SkipBack,
                )
            };
            let base = button(id, label)
                .size(px(30.))
                .text_color(palette.text)
                .child(icon(glyph, 16.));
            if self.play_queue.len() < 2 {
                return base
                    .opacity(0.32)
                    .cursor_default()
                    .tab_stop(false)
                    .on_click(cx.listener(|this, _, window, cx| this.settle_focus(window, cx)));
            }
            base.hover(move |s| s.bg(palette.hover))
                .tooltip(hint(tip))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.step(forward, cx);
                }))
        };

        let left_zone = row()
            .id("bar-now-playing")
            .role(Role::Button)
            .aria_label(format!("Open Now Playing: {heading}"))
            .tab_index(0)
            .focus_visible(focus_ring(rgb(FOCUS)))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap_3()
            .px_1p5()
            .py_1()
            .rounded_lg()
            .cursor_pointer()
            .hover(move |s| s.bg(palette.hover))
            .on_click(cx.listener(|this, _, window, cx| {
                this.switch(Tab::NowPlaying, window, cx);
            }))
            .child(self.current_artwork_box(40.))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .line_height(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child(text("bar-title", heading)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .line_height(px(15.))
                            .text_color(palette.muted)
                            .child(text("bar-detail", subtitle)),
                    ),
            );

        let center_zone = row()
            .flex_shrink_0()
            .gap_1p5()
            .child(skip(false))
            .child(
                button("bar-toggle", if active { "Stop" } else { "Play" })
                    .size(px(38.))
                    .bg(palette.accent)
                    .text_color(palette.on_accent)
                    .focus_visible(move |s| {
                        s.shadow(vec![BoxShadow {
                            color: palette.text.into(),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(2.),
                            inset: false,
                        }])
                    })
                    .tooltip(hint(if active { "Stop  Space" } else { "Play  Space" }))
                    .hover(move |s| s.bg(palette.accent_hover))
                    .child(icon(if active { Icon::Square } else { Icon::Play }, 16.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.toggle(cx);
                    })),
            )
            .child(skip(true));

        let mut right_zone = row()
            .flex_shrink_0()
            .gap_1p5()
            .child(
                button(
                    "bar-save",
                    if saved {
                        "Remove from library"
                    } else {
                        "Save to library"
                    },
                )
                .size(px(30.))
                .hover(move |s| s.bg(palette.hover))
                .text_color(if saved { palette.accent } else { palette.muted })
                .tooltip(hint(keys("Save station  ⌘D", "Save station  Ctrl+D")))
                .child(icon(
                    if saved {
                        Icon::BookmarkCheck
                    } else {
                        Icon::Bookmark
                    },
                    16.,
                ))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.save(this.player.current.clone(), cx);
                })),
            )
            .child(
                button("bar-mute", if percent == 0 { "Unmute" } else { "Mute" })
                    .size(px(30.))
                    .text_color(palette.muted)
                    .hover(move |s| s.bg(palette.hover).text_color(palette.text))
                    .tooltip(hint(if percent == 0 { "Unmute" } else { "Mute" }))
                    .child(icon(
                        if percent == 0 {
                            Icon::VolumeX
                        } else {
                            Icon::Volume2
                        },
                        16.,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.toggle_mute(window, cx);
                    })),
            )
            .child(
                div().w(px(92.)).flex_shrink_0().child(
                    Slider::new(&self.volume)
                        .accessibility_label("Volume")
                        .bg(palette.accent)
                        .text_color(rgb(0xffffff)),
                ),
            );
        if show_percent {
            right_zone = right_zone.child(
                div()
                    .w(px(34.))
                    .flex_shrink_0()
                    .text_xs()
                    .text_right()
                    .text_color(palette.muted)
                    .child(format!("{percent}%")),
            );
        }

        row()
            .w_full()
            .h(px(66.))
            .flex_shrink_0()
            .px_4()
            .gap_3()
            .overflow_hidden()
            .bg(palette.panel)
            .border_t_1()
            .border_color(palette.border)
            .child(left_zone)
            .child(center_zone)
            .child(right_zone)
    }

    fn main_stage(&self, window: &Window, cx: &Context<Self>) -> Div {
        let viewport_w = f32::from(window.viewport_size().width);
        let rail_w = (viewport_w * 0.27).clamp(240., 296.);
        let right_width = (viewport_w - rail_w).max(380.);

        if self.tab == Tab::NowPlaying {
            return column()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(self.now_playing_stage(window, right_width, cx))
                .when_some(self.toast.as_ref(), |s, toast| {
                    s.child(self.toast_view(toast, cx))
                });
        }

        let body = match self.tab {
            Tab::NowPlaying => unreachable!("handled above"),
            Tab::Settings => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .px_6()
                .pt_4()
                .overflow_hidden()
                .child(self.settings_panel(cx)),
            Tab::Discover | Tab::Library | Tab::Recent => self.channel_browser_stage(window, cx),
        };

        column()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(self.stage_header(cx))
            .when_some(self.alert.as_ref(), |s, alert| {
                s.child(div().px_6().pt_3().child(self.alert_banner(alert, cx)))
            })
            .child(body)
            .child(self.bottom_player_bar(right_width, cx))
            .when_some(self.toast.as_ref(), |s, toast| {
                s.child(self.toast_view(toast, cx))
            })
    }

    /// A passing notice floating cleanly near the bottom of the stage.
    fn toast_view(&self, toast: &super::Toast, cx: &Context<Self>) -> Div {
        let palette = Palette::for_appearance(!self.is_dark, false);
        row()
            .absolute()
            .bottom(if self.tab == Tab::NowPlaying {
                px(22.)
            } else {
                px(80.)
            })
            .left_0()
            .right_0()
            .px_6()
            .justify_center()
            .child(
                row()
                    .occlude()
                    .max_w_full()
                    .min_h(px(40.))
                    .px_4()
                    .py_1()
                    .gap_3()
                    .rounded_xl()
                    .bg(palette.panel)
                    .shadow_lg()
                    .text_sm()
                    .text_color(palette.text)
                    .child(div().min_w_0().truncate().child(toast.message.clone()))
                    .when(toast.removed.is_some(), |t| {
                        t.child(
                            button("undo", "Undo")
                                .h(px(30.))
                                .px_3()
                                .text_color(palette.accent)
                                .font_weight(FontWeight::SEMIBOLD)
                                .hover(move |s| s.bg(palette.hover))
                                .child("Undo")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.undo_removal(cx);
                                })),
                        )
                    }),
            )
    }

    /// Changes to read aloud, drawn nowhere. These stay mounted, because a
    /// screen reader only announces a region it already knows.
    fn announcements(&self) -> Div {
        let (heading, detail) = self.deck_text();
        let playing = match self.state {
            PlaybackState::Stopped => "Stopped".to_owned(),
            PlaybackState::Buffering(_) => format!("Connecting to {}", self.player.current.name),
            PlaybackState::Playing(_) => format!("Playing {heading}, {detail}"),
        };
        let found = if self.showing_results && self.search.is_none() && self.alert.is_none() {
            super::station_count(self.rows.len()) + " found"
        } else {
            String::new()
        };
        let alert = self.alert.as_ref().map_or_else(String::new, |alert| {
            let mut words = format!("{}. {}", alert.title(), alert.message());
            if let Some(suggestion) = alert.recovery_suggestion() {
                words = format!("{words} {suggestion}");
            }
            words
        });
        let toast = self
            .toast
            .as_ref()
            .map_or_else(String::new, |toast| toast.message.clone());
        let region = |id: &'static str, words: String| {
            LiveRegion::new(id, words)
                .absolute()
                .size_0()
                .overflow_hidden()
        };
        div()
            .absolute()
            .size_0()
            .overflow_hidden()
            .child(region("live-playback", playing))
            .child(region("live-results", found))
            .child(region("live-notice", toast))
            .child(region("live-alert", alert).assertive())
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        column()
            .size_full()
            .when(cfg!(target_os = "linux"), |view| {
                view.font_family("Adwaita Sans")
            })
            .bg(palette.backdrop)
            .border_1()
            .border_color(palette.border)
            .text_color(palette.text)
            .text_size(px(16.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .when(
                cfg!(target_os = "linux")
                    && matches!(
                        window.window_decorations(),
                        gpui::Decorations::Client { .. }
                    ),
                |s| {
                    s.child(
                        gpui_component::TitleBar::new()
                            .bg(palette.panel)
                            .on_close_window(cx.listener(|this, _, window, _| {
                                this.shutdown();
                                window.remove_window();
                            })),
                    )
                },
            )
            .child(
                row()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .child(self.sidebar_rail(window, cx))
                    .child(self.main_stage(window, cx)),
            )
            .child(self.announcements())
    }
}

#[cfg(test)]
mod tests {
    use super::{FOCUS, Palette, genre_label, station_initials};
    use gpui::{Rgba, rgb};

    #[test]
    fn glass_palette_uses_translucent_layers_while_solid_is_opaque() {
        for is_dark in [true, false] {
            let glass = Palette::for_appearance(is_dark, true);
            assert!(glass.backdrop.a < 1.0);
            assert!(glass.panel.a < 1.0);
            assert!(glass.border.a > 0.0);

            let solid = Palette::for_appearance(is_dark, false);
            assert!((solid.backdrop.a - 1.0).abs() < f32::EPSILON);
            assert!((solid.panel.a - 1.0).abs() < f32::EPSILON);
        }
    }

    fn over(top: Rgba, under: Rgba) -> Rgba {
        let mix = |a: f32, b: f32| a.mul_add(top.a, b * (1. - top.a));
        Rgba {
            r: mix(top.r, under.r),
            g: mix(top.g, under.g),
            b: mix(top.b, under.b),
            a: 1.,
        }
    }

    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let luminance = |c: Rgba| {
            let linear = |v: f32| {
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.0722f32.mul_add(
                linear(c.b),
                0.2126f32.mul_add(linear(c.r), 0.7152 * linear(c.g)),
            )
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// WCAG AA, with glass over the best and worst thing that can be behind it.
    #[test]
    fn text_is_readable_on_every_background() {
        for is_dark in [true, false] {
            for (glass, desktop) in [(false, 0x000000), (true, 0x000000), (true, 0xffffff)] {
                let p = Palette::for_appearance(is_dark, glass);
                let page = over(p.backdrop, rgb(desktop));
                let panel = over(p.panel, page);
                let surface = over(p.surface, page);
                let chip = over(p.chip, surface);
                for ground in [page, panel, surface, chip, p.active_bg, p.hover] {
                    for ink in [p.text, p.muted, p.accent] {
                        let ratio = contrast(ink, ground);
                        assert!(
                            ratio >= 4.5,
                            "dark {is_dark}, glass {glass}: {ink:?} on {ground:?} is {ratio:.2}"
                        );
                    }
                    assert!(contrast(rgb(FOCUS), ground) >= 2.9);
                }
                assert!(contrast(p.connecting, panel) >= 4.5);
                assert!(contrast(p.on_accent, p.accent) >= 4.5);
                assert!(contrast(p.on_error, p.error) >= 4.5);
                for (ink, tint) in [(p.error, p.error_bg), (p.warning, p.warning_bg)] {
                    let banner = over(tint, page);
                    assert!(contrast(ink, banner) >= 4.5);
                    assert!(contrast(p.muted, banner) >= 4.5);
                }
            }
        }
    }

    #[test]
    fn stations_without_a_logo_get_readable_initials() {
        assert_eq!(station_initials("Radio Paradise"), "RP");
        assert_eq!(station_initials("(((Echo))) - Lounge"), "EL");
        assert_eq!(station_initials("***"), "♪");
        assert_eq!(genre_label("jazz, soul"), "Jazz, soul");
        assert_eq!(genre_label(""), "");
    }

    #[test]
    fn light_and_dark_palettes_contrast_distinctly() {
        let dark = Palette::for_appearance(true, false);
        let light = Palette::for_appearance(false, false);
        assert!(dark.backdrop.r < light.backdrop.r);
        assert!(dark.text.r > light.text.r);
    }
}
