use super::{Desktop, RecentView, Tab, directory, settings::SettingsView};
use gpui::{
    AnimationExt, AnyView, App, BoxShadow, Context, Div, ElementId, FontWeight, KeyDownEvent,
    MouseButton, ObjectFit, Rgba, Role, SharedString, SpringAnimation, SpringConfig, Stateful,
    Text, Window, div, img, point, prelude::*, px, rgb, rgba, uniform_list,
};
use gpui_component::{
    Sizable, input::Input, live_region::LiveRegion, slider::Slider, spinner::Spinner,
    tooltip::Tooltip,
};
use gpui_kit_assets::{IconName as Icon, icon_assets};
use radio_slate::{
    application::{AlertAction, AlertSeverity, DisplayableAlert},
    domain::PlaybackState,
};

icon_assets!(
    pub Icons,
    [
        Radio,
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
                    rgba(0x0b1016d9),
                    rgba(0x1620297d),
                    rgba(0x17212994),
                    rgba(0x0d131a8a),
                    rgba(0xffffff1c),
                )
            } else {
                (
                    rgb(0x10151b),
                    rgb(0x172129),
                    rgb(0x172129),
                    rgb(0x10151b),
                    rgba(0x00000000),
                )
            };
            Self {
                backdrop,
                panel,
                surface,
                chip,
                border,
                text: rgb(0xf2f6f6),
                muted: rgb(0xa1afb8),
                accent: rgb(0x87efd1),
                accent_hover: rgb(0xb1ffe7),
                on_accent: rgb(0x10151b),
                active_bg: rgb(0x1d3537),
                hover: rgb(0x26323d),
                warning: rgb(0xffc994),
                warning_bg: rgba(0x3a2a18cc),
                error: rgb(0xff9e9e),
                on_error: rgb(0x10151b),
                error_bg: rgba(0x3f1d22cc),
                info_bg: rgba(0x173135cc),
                live: rgb(0x87efd1),
                connecting: rgb(0xffb07d),
            }
        } else {
            let (backdrop, panel, surface, chip, border) = if glass {
                (
                    rgba(0xf3f6f8e6),
                    rgba(0xe8eef3b8),
                    rgba(0xffffffcc),
                    rgba(0xe1e8edb8),
                    rgba(0x0f1b241e),
                )
            } else {
                (
                    rgb(0xf4f7f9),
                    rgb(0xe8eef3),
                    rgb(0xffffff),
                    rgb(0xedf2f5),
                    rgba(0x0f1b2418),
                )
            };
            Self {
                backdrop,
                panel,
                surface,
                chip,
                border,
                text: rgb(0x12202b),
                muted: rgb(0x4b606e),
                accent: rgb(0x0a6351),
                accent_hover: rgb(0x084f41),
                on_accent: rgb(0xffffff),
                active_bg: rgb(0xd4eee6),
                hover: rgb(0xdce4ea),
                warning: rgb(0x8a4b08),
                warning_bg: rgba(0xfff1dce6),
                error: rgb(0x9e1c26),
                on_error: rgb(0xffffff),
                error_bg: rgba(0xfde8e9e6),
                info_bg: rgba(0xe3f4efe6),
                live: rgb(0x0a6351),
                connecting: rgb(0x9a4508),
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
/// This green holds 3:1 against the panels of both themes.
pub(super) const FOCUS: u32 = 0x1a9079;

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
    label: &str,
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
        .text_color(if active { palette.accent } else { palette.text })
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

/// Logos are drawn for a white page, so they get one in either theme.
const LOGO_PLATE: u32 = 0xe4eaee;

pub(super) fn button(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label.to_owned())
        .tab_index(0)
        .focus_visible(focus_ring(rgb(FOCUS)))
        .justify_center()
        .cursor_pointer()
        .flex_shrink_0()
        .rounded_full()
}

pub(super) fn tab_button(id: impl Into<ElementId>, label: &str, selected: bool) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Tab)
        .aria_label(label.to_owned())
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
            match key {
                "f" if self.tab != Tab::Settings && !self.showing_tracks() => {
                    self.input.update(cx, |input, cx| input.focus(window, cx));
                }
                _ => {}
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
        } else if self.focus.is_focused(window) || self.list_focus.is_focused(window) {
            match key {
                "space" if !event.is_held => self.toggle(cx),
                "left" if !event.is_held => self.step(false, cx),
                "right" if !event.is_held => self.step(true, cx),
                "up" | "down" if self.tab != Tab::Settings && self.list_len() > 0 => {
                    self.list_focus.focus(window, cx);
                    cx.notify();
                }
                _ => {}
            }
        }
    }

    /// Keys while the station or track list itself has the focus.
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

    pub(super) fn palette(&self) -> Palette {
        Palette::for_appearance(self.is_dark, self.config.window_glass)
    }

    fn transport(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let active = self.player.active();
        let skip =
            |forward| {
                let (id, label, tip, glyph) = if forward {
                    ("next", "Next station", "Next station  →", Icon::SkipForward)
                } else {
                    (
                        "previous",
                        "Previous station",
                        "Previous station  ←",
                        Icon::SkipBack,
                    )
                };
                let base = button(id, label)
                    .size(px(46.))
                    .text_color(palette.text)
                    .child(icon(glyph, 22.));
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
        row()
            .gap_5()
            .justify_center()
            .child(skip(false))
            .child(
                button("toggle", if active { "Stop" } else { "Play" })
                    .size(px(64.))
                    .bg(palette.accent)
                    .text_color(palette.on_accent)
                    // Outside the button: nothing shows up on the accent itself.
                    .focus_visible(move |s| {
                        s.shadow(vec![BoxShadow {
                            color: palette.text.into(),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(3.),
                            inset: false,
                        }])
                    })
                    .tooltip(hint(if active { "Stop  Space" } else { "Play  Space" }))
                    .hover(move |s| s.bg(palette.accent_hover).text_color(palette.on_accent))
                    .child(icon(if active { Icon::Square } else { Icon::Play }, 28.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.toggle(cx);
                    })),
            )
            .child(skip(true))
    }

    fn deck(&self, window: &Window, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) * 0.42).clamp(300., 540.);
        let title_height = if matches!(
            window.window_decorations(),
            gpui::Decorations::Client { .. }
        ) {
            f32::from(gpui_component::TITLE_BAR_HEIGHT)
        } else {
            0.
        };
        let side = (width - 74.)
            .min(f32::from(viewport.height) - title_height - 372.)
            .max(112.);
        let (label, color) = match self.state {
            PlaybackState::Stopped => ("Stopped", palette.muted),
            PlaybackState::Buffering(_) => ("Connecting", palette.connecting),
            PlaybackState::Playing(_) => ("Live", palette.live),
        };
        let station = &self.player.current;
        let artwork = if let Some(cover) = self.artwork_manager.album_image() {
            div().child(
                img(cover)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded_xl(),
            )
        } else if let Some(logo) = station
            .favicon
            .as_deref()
            .and_then(|url| self.artwork_manager.station_image(url))
        {
            // Station logos are small; filling the deck with one only blurs it.
            let logo_side = px((side * 0.55).min(192.));
            row().justify_center().bg(palette.chip).child(
                div().rounded_xl().bg(rgb(LOGO_PLATE)).child(
                    img(logo)
                        .size(logo_side)
                        .object_fit(ObjectFit::Contain)
                        .rounded_xl(),
                ),
            )
        } else {
            div().child(
                img(self.default_artwork.clone())
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded_xl(),
            )
        };
        let (heading, subtitle) = self.deck_text();
        column()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.border)
            .px_7()
            .pt(self.top_pad())
            .pb_6()
            .items_center()
            .justify_between()
            .child(
                row()
                    .w_full()
                    .h(px(40.))
                    .justify_between()
                    .cursor_grab()
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        row()
                            .gap_2()
                            .text_color(palette.accent)
                            .child(icon(Icon::Radio, 26.))
                            .child(
                                div()
                                    .text_color(palette.text)
                                    .text_size(px(21.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("ShoutKit"),
                            ),
                    )
                    .child(
                        row()
                            .gap_2()
                            .text_sm()
                            .text_color(color)
                            .child(if matches!(self.state, PlaybackState::Buffering(_)) {
                                Spinner::new()
                                    .with_size(px(13.))
                                    .color(color.into())
                                    .into_any_element()
                            } else {
                                div()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(color)
                                    .into_any_element()
                            })
                            .child(text("playback-status", label)),
                    ),
            )
            .child(
                artwork
                    .size(px(side))
                    .flex_shrink_0()
                    .rounded_xl()
                    .overflow_hidden()
                    .shadow_lg(),
            )
            .child(
                column()
                    .w_full()
                    .gap_1()
                    .text_center()
                    .child(
                        div()
                            .w_full()
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_size(px(22.))
                            .line_height(px(27.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text)
                            .child(text("now-playing-title", heading)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(palette.muted)
                            .child(text("now-playing-detail", subtitle)),
                    ),
            )
            .child(self.transport(cx))
            .child(self.volume_row(cx))
            .child(self.deck_pills(cx))
    }

    /// Room for the traffic lights when the title bar is shown. Both columns
    /// use it, so their headers stay level.
    fn top_pad(&self) -> gpui::Pixels {
        if cfg!(target_os = "macos") && !self.config.hide_titlebar {
            px(34.)
        } else {
            px(24.)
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

    fn volume_row(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let percent = self.config.volume_percent;
        row()
            .w_full()
            .max_w(px(260.))
            .gap_2()
            .text_color(palette.muted)
            .child(
                button("mute", if percent == 0 { "Unmute" } else { "Mute" })
                    .size(px(28.))
                    .hover(move |s| s.bg(palette.hover))
                    .tooltip(hint(if percent == 0 { "Unmute" } else { "Mute" }))
                    .child(icon(
                        if percent == 0 {
                            Icon::VolumeX
                        } else {
                            Icon::Volume2
                        },
                        17.,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.toggle_mute(window, cx);
                    })),
            )
            .child(
                div().flex_1().child(
                    Slider::new(&self.volume)
                        .accessibility_label("Volume")
                        .bg(palette.accent)
                        .text_color(rgb(0xffffff)),
                ),
            )
            .child(
                div()
                    .w(px(36.))
                    .text_xs()
                    .text_right()
                    .child(format!("{percent}%")),
            )
    }

    fn deck_pills(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let sleep_label = match self.sleep_remaining_secs {
            Some(secs) => format!("Sleep {:02}:{:02}", secs / 60, secs % 60),
            None => "Sleep".to_owned(),
        };
        let eq = self.config.equalizer_preset;
        let eq_active = eq != radio_slate::core::playback::EqualizerPreset::Normal;
        let saved = self.is_saved(&self.player.current);
        let choice = |id: &'static str, label: &str, glyph, value: String, active: bool| {
            pill(palette, id, label, active)
                .h(px(30.))
                .when(!active, |b| b.bg(palette.chip))
                .child(icon(glyph, 13.))
                .child(value)
        };
        // Whole minutes, so a screen reader is not told every second.
        let sleep_name = self
            .sleep_remaining_secs
            .map_or("Sleep timer, off".to_owned(), |secs| {
                format!("Sleep timer, {} minutes left", secs.div_ceil(60))
            });
        row()
            .gap_2()
            .justify_center()
            .child(
                choice(
                    "sleep-timer",
                    &sleep_name,
                    Icon::Timer,
                    sleep_label,
                    self.sleep_remaining_secs.is_some(),
                )
                .tooltip(hint("Stop playing after 15, 30, 60 or 90 minutes"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.cycle_sleep_timer(cx);
                })),
            )
            .child(
                choice(
                    "equalizer",
                    &format!("Equalizer, {}", eq.label()),
                    Icon::SlidersHorizontal,
                    eq.label().to_owned(),
                    eq_active,
                )
                .tooltip(hint("Equalizer: flat, bass, vocal or treble"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.cycle_equalizer(cx);
                })),
            )
            .child(
                choice(
                    "save-current",
                    if saved {
                        "Remove from library"
                    } else {
                        "Save to library"
                    },
                    if saved {
                        Icon::BookmarkCheck
                    } else {
                        Icon::Bookmark
                    },
                    if saved { "Saved" } else { "Save" }.to_owned(),
                    saved,
                )
                .tooltip(hint(keys(
                    "Keep this station in your library  ⌘D",
                    "Keep this station in your library  Ctrl+D",
                )))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.save(this.player.current.clone(), cx);
                })),
            )
    }

    fn tabs(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let tab = |kind, label: &'static str| {
            let active = self.tab == kind;
            tab_button(label, label, active)
                .hover(move |s| s.bg(palette.hover))
                .w(px(96.))
                .h(px(40.))
                .text_size(px(18.))
                .text_color(if active { palette.text } else { palette.muted })
                .font_weight(FontWeight::SEMIBOLD)
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.switch(kind, window, cx)))
        };
        let marker_x = match self.tab {
            Tab::Discover => 9.,
            Tab::Recent => 105.,
            Tab::Library => 201.,
            Tab::Settings => 201.,
        };
        let in_settings = self.tab == Tab::Settings;
        column()
            .gap_1()
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(
                        row()
                            .id("primary-tablist")
                            .role(Role::TabList)
                            .child(tab(Tab::Discover, "Discover"))
                            .child(tab(Tab::Recent, "Recent"))
                            .child(tab(Tab::Library, "Library")),
                    )
                    .child(
                        button("Settings", "Settings")
                            .size(px(36.))
                            .when(in_settings, |b| b.bg(palette.active_bg))
                            .hover(move |s| s.bg(palette.hover))
                            .text_color(if in_settings {
                                palette.accent
                            } else {
                                palette.muted
                            })
                            .tooltip(hint(keys("Settings  ⌘,", "Settings  Ctrl+,")))
                            .child(icon(Icon::Settings, 18.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsView::General, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .h(px(3.))
                    .w(px(78.))
                    .when(!in_settings, |m| m.bg(palette.accent))
                    .rounded_full()
                    .with_spring(
                        "tab-marker",
                        SpringAnimation::new(SpringConfig::new(340., 29., 1.)).to(px(marker_x)),
                        gpui::Styled::ml,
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
            // The close button already dismisses everything but a question.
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
        let copy = station.clone();
        let badge = row()
            .justify_center()
            .size(px(42.))
            .flex_shrink_0()
            .rounded_lg()
            .overflow_hidden();
        let badge = if let Some(logo) = station
            .favicon
            .as_deref()
            .and_then(|url| self.artwork_manager.station_image(url))
        {
            badge.bg(rgb(LOGO_PLATE)).child(
                img(logo)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .rounded_lg(),
            )
        } else {
            badge
                .bg(station_color(&station.url))
                .text_color(rgb(0x10151b))
                .font_weight(FontWeight::BOLD)
                .child(station_initials(&station.name))
        };
        let status = match (selected, &self.state) {
            (false, _) => None,
            (true, PlaybackState::Buffering(_)) => Some(
                Spinner::new()
                    .with_size(px(18.))
                    .color(palette.connecting.into())
                    .into_any_element(),
            ),
            (true, _) => Some(
                icon(if active { Icon::AudioLines } else { Icon::Play }, 18.).into_any_element(),
            ),
        };
        div().w_full().h(px(68.)).py(px(2.)).child(
            self.row_shell(selected, at_cursor)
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
                        .child(badge)
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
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
                                        .text_sm()
                                        .text_color(palette.muted)
                                        .child(genre_label(&station.genre)),
                                ),
                        )
                        .children(status.map(|s| div().mr_2().text_color(palette.accent).child(s))),
                )
                .child(
                    button(
                        ("save", i),
                        &format!(
                            "{} {}",
                            if saved {
                                "Remove from library:"
                            } else {
                                "Save to library:"
                            },
                            station.name
                        ),
                    )
                    // The list is one Tab stop; from the keyboard this is Cmd or Ctrl+D.
                    .tab_stop(false)
                    .size(px(36.))
                    .hover(move |s| s.bg(palette.chip))
                    .text_color(if saved { palette.accent } else { palette.muted })
                    .child(icon(
                        if saved {
                            Icon::BookmarkCheck
                        } else {
                            Icon::Bookmark
                        },
                        19.,
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.save(copy.clone(), cx);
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
        div().w_full().h(px(60.)).py(px(2.)).child(
            self.row_shell(false, at_cursor)
                .id(("heard-track", i))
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
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text)
                                .child(track.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_sm()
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
                        .child(icon(Icon::Copy, 17.)),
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

    fn recent_toggle(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let chip = |view: RecentView, label: String| {
            let active = self.recent_view == view;
            pill(
                palette,
                match view {
                    RecentView::Stations => "recent-stations",
                    RecentView::Tracks => "recent-tracks",
                },
                &label,
                active,
            )
            .aria_selected(active)
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.settle_focus(window, cx);
                this.set_recent_view(view, cx);
            }))
        };
        let has_recent = match self.recent_view {
            RecentView::Stations => !self.app_state.recent_stations.is_empty(),
            RecentView::Tracks => !self.app_state.heard_tracks.is_empty(),
        };
        row()
            .gap_2()
            .justify_between()
            .child(
                row()
                    .gap_2()
                    .child(chip(
                        RecentView::Stations,
                        format!("Stations  ·  {}", self.app_state.recent_stations.len()),
                    ))
                    .child(chip(
                        RecentView::Tracks,
                        format!("Tracks  ·  {}", self.app_state.heard_tracks.len()),
                    )),
            )
            .when(has_recent, |s| {
                s.child(
                    pill(palette, "clear-recent", "Clear this list", false)
                        .child("Clear…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settle_focus(window, cx);
                            this.clear_recents(window, cx);
                        })),
                )
            })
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
                _ if self.library.is_empty() => "Bookmark a station to keep it here.",
                _ => "No saved stations match.",
            }
        }
    }

    fn empty_state(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let searching = self.search.is_some();
        let can_retry = !searching && self.last_failed_query.is_some();
        let glyph = match self.tab {
            _ if self.showing_tracks() => Icon::AudioLines,
            Tab::Library => Icon::Bookmark,
            _ => Icon::Radio,
        };
        column()
            .p_6()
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
                    .child(icon(glyph, 24.))
                    .into_any_element()
            })
            .child(
                div()
                    .max_w(px(320.))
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
                    // A click between rows must not aim Space at a row whose
                    // focus ring is hidden.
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

    fn browser(&self, window: &Window, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let page = column()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .px_6()
            .pt(self.top_pad())
            .gap_3()
            .child(self.tabs(cx));
        let page = if self.tab == Tab::Settings {
            page.when_some(self.alert.as_ref(), |s, alert| {
                s.child(self.alert_banner(alert, cx))
            })
            .child(self.settings_panel(cx))
        } else {
            let discover = self.tab == Tab::Discover;
            let (caption, count) = self.caption(cx);
            // A tall alert in a short window would leave no room for a station.
            let cramped = self.alert.is_some() && window.viewport_size().height < px(600.);
            // This alert already says why there is nothing to show.
            let explained = matches!(
                self.alert,
                Some(DisplayableAlert::DirectoryUnavailable { .. })
            );
            page.when(!self.showing_tracks(), |s| s.child(self.search_row(cx)))
                .when(discover && !cramped, |s| s.child(self.genre_pills(cx)))
                .when(self.tab == Tab::Recent, |s| s.child(self.recent_toggle(cx)))
                .child(
                    row()
                        .px_3()
                        .justify_between()
                        .text_sm()
                        .text_color(palette.muted)
                        .child(text("list-caption", format!("{caption}  ·  {count}")))
                        .when(discover && self.showing_results, |s| {
                            s.child("Radio Browser")
                        }),
                )
                .when_some(self.alert.as_ref(), |s, alert| {
                    s.child(self.alert_banner(alert, cx))
                })
                .when(count == 0 && !explained, |s| s.child(self.empty_state(cx)))
                .child(self.list(caption, count, cx))
        };
        page.when_some(self.toast.as_ref(), |s, toast| {
            s.child(self.toast_view(toast, cx))
        })
    }

    /// A passing notice over the bottom of the page. It takes the other
    /// theme's colours to stand out from what is under it.
    fn toast_view(&self, toast: &super::Toast, cx: &Context<Self>) -> Div {
        let palette = Palette::for_appearance(!self.is_dark, false);
        row()
            .absolute()
            .bottom_5()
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
                    .child(self.deck(window, cx))
                    .child(self.browser(window, cx)),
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
