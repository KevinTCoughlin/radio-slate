use super::{Desktop, RecentView, Tab, directory, settings::SettingsView};
use gpui::Focusable;
use gpui::{
    AnimationExt, Context, Div, ElementId, FontWeight, KeyDownEvent, MouseButton, ObjectFit, Rgba,
    Role, SpringAnimation, SpringConfig, Stateful, Window, div, img, prelude::*, px, rgb, rgba,
    uniform_list,
};
use gpui_component::{Sizable, input::Input, spinner::Spinner};
use gpui_kit_assets::{IconName as Icon, icon_assets};
use radio_slate::{
    application::{AlertSeverity, DisplayableAlert},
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
                    rgba(0x0b101696),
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
                error_bg: rgba(0x3f1d22cc),
                info_bg: rgba(0x173135cc),
                live: rgb(0x87efd1),
                connecting: rgb(0xffb07d),
            }
        } else {
            let (backdrop, panel, surface, chip, border) = if glass {
                (
                    rgba(0xf3f6f8c8),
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
                accent: rgb(0x0d7a64),
                accent_hover: rgb(0x0a6351),
                on_accent: rgb(0xffffff),
                active_bg: rgb(0xd4eee6),
                hover: rgb(0xdce4ea),
                warning: rgb(0x8a4b08),
                warning_bg: rgba(0xfff1dce6),
                error: rgb(0x9e1c26),
                error_bg: rgba(0xfde8e9e6),
                info_bg: rgba(0xe3f4efe6),
                live: rgb(0x0d7a64),
                connecting: rgb(0xb45309),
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

pub(super) fn button(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label.to_owned())
        .justify_center()
        .cursor_pointer()
        .flex_shrink_0()
        .rounded_full()
}

pub(super) fn tab_button(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Tab)
        .aria_label(label.to_owned())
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
                "f" if self.tab != Tab::Settings => {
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
        } else if !event.is_held && !self.input.focus_handle(cx).is_focused(window) {
            match key {
                "space" => self.toggle(cx),
                "left" => self.step(false, cx),
                "right" => self.step(true, cx),
                _ => {}
            }
        }
    }

    pub(super) fn palette(&self) -> Palette {
        Palette::for_appearance(self.is_dark, self.config.window_glass)
    }

    fn transport(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let active = self.player.active();
        let skip = |forward| {
            let (id, label, glyph) = if forward {
                ("next", "Next station", Icon::SkipForward)
            } else {
                ("previous", "Previous station", Icon::SkipBack)
            };
            button(id, label)
                .hover(move |s| s.bg(palette.hover))
                .size(px(46.))
                .text_color(palette.text)
                .child(icon(glyph, 22.))
                .when(self.rows.is_empty(), |b| b.opacity(0.3).cursor_default())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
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
                    .hover(move |s| s.bg(palette.accent_hover).text_color(palette.on_accent))
                    .child(icon(if active { Icon::Square } else { Icon::Play }, 28.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window, cx);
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
            .min(f32::from(viewport.height) - title_height - 344.)
            .max(132.);
        let (label, color) = match self.state {
            PlaybackState::Stopped => ("Stopped", palette.muted),
            PlaybackState::Buffering(_) => ("Connecting", palette.connecting),
            PlaybackState::Playing(_) => ("Live", palette.live),
        };
        let station = &self.player.current;
        let deck_artwork = self
            .artwork_manager
            .deck_image(station.favicon.as_deref())
            .unwrap_or_else(|| self.default_artwork.clone());
        let (heading, subtitle) = if self.player.active()
            && let Some(track) = &self.now_playing
            && let Some(title) = &track.title
        {
            let sub = match &track.artist {
                Some(artist) => format!("{artist}  ·  {}", station.name),
                None => station.name.clone(),
            };
            (title.clone(), sub)
        } else {
            (station.name.clone(), station.genre.clone())
        };
        let top_pad = if cfg!(target_os = "macos") && !self.config.hide_titlebar {
            px(40.)
        } else {
            px(24.)
        };
        column()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.border)
            .px_7()
            .pt(top_pad)
            .pb_6()
            .items_center()
            .justify_between()
            .child(
                row()
                    .w_full()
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
                            .child(div().size(px(7.)).rounded_full().bg(color))
                            .child(label),
                    ),
            )
            .child(
                img(deck_artwork)
                    .size(px(side))
                    .object_fit(ObjectFit::Cover)
                    .rounded_xl()
                    .shadow_lg(),
            )
            .child(
                column()
                    .w_full()
                    .gap_1()
                    .text_center()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(26.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text)
                            .child(heading),
                    )
                    .child(div().truncate().text_color(palette.muted).child(subtitle)),
            )
            .child(self.transport(cx))
            .child(self.deck_pills(cx))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(if width < 350. {
                        "←  Prev    Space  Play/Stop    Next  →"
                    } else {
                        "←   Prev      Space  Play / Stop      Next   →"
                    }),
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
        let art_on = self.config.fetch_album_artwork;
        let pill = |id: &'static str, aria: &'static str, text: String, active: bool| {
            button(id, aria)
                .h(px(28.))
                .px_3()
                .bg(if active {
                    palette.active_bg
                } else {
                    palette.chip
                })
                .border_1()
                .border_color(palette.border)
                .hover(move |s| s.bg(palette.hover))
                .text_xs()
                .text_color(if active {
                    palette.accent
                } else {
                    palette.muted
                })
                .child(text)
        };
        row()
            .gap_2()
            .justify_center()
            .child(
                pill(
                    "sleep-timer",
                    "Cycle sleep timer",
                    sleep_label,
                    self.sleep_remaining_secs.is_some(),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.cycle_sleep_timer(cx);
                })),
            )
            .child(
                pill(
                    "equalizer",
                    "Cycle equalizer preset",
                    format!("EQ {}", eq.label()),
                    eq_active,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.cycle_equalizer(cx);
                })),
            )
            .child(
                pill(
                    "album-art",
                    "Toggle album artwork lookup",
                    if art_on { "Art On" } else { "Art Off" }.to_owned(),
                    art_on,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.toggle_album_artwork(cx);
                })),
            )
    }

    fn tabs(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let tab = |kind, label: &'static str| {
            let active = self.tab == kind;
            tab_button(label, label)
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
        for (idx, action) in alert.actions().into_iter().enumerate() {
            let destructive = action.is_destructive();
            let label = action.label();
            let btn_bg = if destructive {
                palette.error
            } else if idx == 0 {
                palette.surface
            } else {
                palette.chip
            };
            let btn_fg = if destructive {
                rgb(0xffffff)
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
                                    .child(alert.title()),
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
                    .text_xs()
                    .text_color(palette.text)
                    .child(alert.message()),
            )
            .when_some(alert.recovery_suggestion(), |c, suggestion| {
                c.child(div().text_xs().text_color(palette.muted).child(suggestion))
            })
            .child(actions_row)
    }

    fn station(&self, i: usize, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let station = &self.rows[i];
        let selected = self.player.current.url == station.url;
        let action = if selected && self.player.active() {
            "Stop"
        } else {
            "Play"
        };
        let saved = self.library.iter().any(|s| s.url == station.url);
        let mark = station
            .name
            .split_whitespace()
            .take(2)
            .filter_map(|w| w.chars().next())
            .collect::<String>()
            .to_uppercase();
        let colors = [0xffb383, 0x9dbdff, 0xd0a6ff, 0x88dbcd, 0xf3da8d, 0xf29bae];
        let accent = colors[i % colors.len()];
        let copy = station.clone();
        let badge = if let Some(favicon) = station
            .favicon
            .as_deref()
            .and_then(|url| self.artwork_manager.station_image(url))
        {
            div()
                .size(px(42.))
                .flex_shrink_0()
                .rounded_lg()
                .overflow_hidden()
                .bg(palette.surface)
                .child(img(favicon).size_full().object_fit(ObjectFit::Cover))
        } else {
            row()
                .justify_center()
                .size(px(42.))
                .flex_shrink_0()
                .rounded_lg()
                .bg(rgb(accent))
                .text_color(rgb(0x10151b))
                .font_weight(FontWeight::BOLD)
                .child(mark)
        };
        div().h(px(68.)).py(px(2.)).child(
            row()
                .h_full()
                .w_full()
                .px_3()
                .rounded_lg()
                .when(selected, |s| s.bg(palette.active_bg))
                .hover(move |s| s.bg(palette.hover))
                .child(
                    row()
                        .id(("tune", i))
                        .role(Role::Button)
                        .aria_label(format!("{action} {}", station.name))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap_3()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window, cx);
                            if selected && this.player.active() {
                                this.set_playing(false, cx);
                            } else {
                                this.tune(i, cx);
                            }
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
                                        .child(station.genre.clone()),
                                ),
                        )
                        .when(selected, |s| {
                            s.child(div().mr_2().text_color(palette.accent).child(icon(
                                if self.player.active() {
                                    Icon::AudioLines
                                } else {
                                    Icon::Play
                                },
                                18.,
                            )))
                        }),
                )
                .child(
                    button(
                        ("save", i),
                        if saved {
                            "Remove from library"
                        } else {
                            "Save to library"
                        },
                    )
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
                    .on_click(cx.listener(move |this, _, _, cx| this.save(copy.clone(), cx))),
                ),
        )
    }

    fn heard_track_row(&self, i: usize, cx: &Context<Self>) -> Stateful<Div> {
        let palette = self.palette();
        let track = &self.app_state.heard_tracks[i];
        let subtitle = match &track.artist {
            Some(artist) => format!("{artist}  ·  {}", track.station_name),
            None => track.station_name.clone(),
        };
        row()
            .id(("heard-track", i))
            .role(Role::Button)
            .aria_label(format!("Copy {}", track.title))
            .h(px(60.))
            .py(px(2.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.copy_heard_track(i, cx);
            }))
            .child(
                row()
                    .h_full()
                    .w_full()
                    .px_3()
                    .rounded_lg()
                    .bg(palette.surface)
                    .border_1()
                    .border_color(palette.border)
                    .hover(move |s| s.bg(palette.hover))
                    .gap_3()
                    .child(
                        row()
                            .justify_center()
                            .size(px(34.))
                            .flex_shrink_0()
                            .rounded_lg()
                            .bg(palette.chip)
                            .text_color(palette.accent)
                            .child(icon(Icon::AudioLines, 16.)),
                    )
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
                    ),
            )
    }

    fn genre_pills(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let pill = |label: &'static str, tag: Option<&'static str>| {
            let active = self.active_genre == tag && (!self.showing_results || tag.is_some());
            button(label, label)
                .h(px(28.))
                .px_3()
                .bg(if active {
                    palette.active_bg
                } else {
                    palette.surface
                })
                .border_1()
                .border_color(palette.border)
                .hover(move |s| s.bg(palette.hover))
                .text_xs()
                .text_color(if active {
                    palette.accent
                } else {
                    palette.muted
                })
                .child(label)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.select_genre(tag, window, cx)),
                )
        };
        let mut bar = row().gap_2().px_2().flex_wrap().child(pill("All", None));
        for &(label, tag) in directory::GENRES {
            bar = bar.child(pill(label, Some(tag)));
        }
        bar
    }

    fn recent_toggle(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let chip = |view: RecentView, label: String| {
            let active = self.recent_view == view;
            button(
                match view {
                    RecentView::Stations => "recent-stations",
                    RecentView::Tracks => "recent-tracks",
                },
                &label,
            )
            .h(px(28.))
            .px_3()
            .bg(if active {
                palette.active_bg
            } else {
                palette.surface
            })
            .border_1()
            .border_color(palette.border)
            .hover(move |s| s.bg(palette.hover))
            .text_xs()
            .text_color(if active {
                palette.accent
            } else {
                palette.muted
            })
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.set_recent_view(view, cx)))
        };
        let has_recent = match self.recent_view {
            RecentView::Stations => !self.app_state.recent_stations.is_empty(),
            RecentView::Tracks => !self.app_state.heard_tracks.is_empty(),
        };
        row()
            .gap_2()
            .px_2()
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
                    button("clear-recent", "Clear history")
                        .h(px(28.))
                        .px_3()
                        .bg(palette.surface)
                        .border_1()
                        .border_color(palette.border)
                        .hover(move |s| s.bg(palette.hover))
                        .text_xs()
                        .text_color(palette.muted)
                        .child("Clear")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.clear_recents(cx);
                        })),
                )
            })
    }

    fn browser(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        if self.tab == Tab::Settings {
            return column()
                .flex_1()
                .min_w_0()
                .h_full()
                .p_6()
                .gap_3()
                .child(self.tabs(cx))
                .when_some(self.alert.as_ref(), |s, alert| {
                    s.child(self.alert_banner(alert, cx))
                })
                .child(self.settings_panel(cx));
        }
        let discover = self.tab == Tab::Discover;
        let showing_tracks = self.tab == Tab::Recent && self.recent_view == RecentView::Tracks;
        let caption = match self.tab {
            Tab::Library => "Saved stations",
            Tab::Recent if showing_tracks => "Heard tracks",
            Tab::Recent => "Recently played",
            Tab::Discover if self.showing_results => self.active_genre.unwrap_or("Search results"),
            Tab::Discover => "Featured & popular",
            Tab::Settings => "Settings",
        };
        let count = if showing_tracks {
            self.app_state.heard_tracks.len()
        } else {
            self.rows.len()
        };
        let hint = if showing_tracks {
            "Tracks announced by live stations will appear here."
        } else if self.search.is_some() {
            "Searching Radio Browser…"
        } else if self.showing_results {
            "No matches. Try another station name or genre."
        } else if discover {
            "Press Enter to search Radio Browser for this station."
        } else if self.tab == Tab::Recent {
            if self.app_state.recent_stations.is_empty() {
                "Stations you play will appear here."
            } else {
                "No matching recent stations."
            }
        } else if self.library.is_empty() {
            "Bookmark a station in Discover to save it here."
        } else {
            "No matching stations in your library."
        };
        let searching = self.search.is_some();
        let can_retry_search = discover && !searching && self.last_failed_query.is_some();
        column()
            .flex_1()
            .min_w_0()
            .h_full()
            .p_6()
            .gap_3()
            .child(self.tabs(cx))
            .when(!showing_tracks, |s| {
                s.child(
                    row()
                        .gap_2()
                        .px_2()
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.input)
                                    .cleanable(true)
                                    .prefix(icon(Icon::Search, 16.)),
                            ),
                        )
                        .when(discover, |s| {
                            s.child(
                                button("search", "Search Radio Browser")
                                    .h(px(34.))
                                    .px_4()
                                    .bg(palette.surface)
                                    .border_1()
                                    .border_color(palette.border)
                                    .text_sm()
                                    .text_color(palette.accent)
                                    .hover(move |s| s.bg(palette.hover))
                                    .when(searching, |b| b.opacity(0.6).cursor_default())
                                    .child(if searching { "Searching…" } else { "Search" })
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.submit(window, cx)),
                                    ),
                            )
                        }),
                )
            })
            .when(discover, |s| s.child(self.genre_pills(cx)))
            .when(self.tab == Tab::Recent, |s| s.child(self.recent_toggle(cx)))
            .child(
                row()
                    .px_3()
                    .justify_between()
                    .text_sm()
                    .text_color(palette.muted)
                    .child(format!("{caption}  ·  {count}"))
                    .when(discover, |s| {
                        s.child(if self.showing_results {
                            "Radio Browser"
                        } else {
                            "Enter to search online"
                        })
                    }),
            )
            .when_some(self.alert.as_ref(), |s, alert| {
                s.child(self.alert_banner(alert, cx))
            })
            .when(count == 0 && self.alert.is_none(), |s| {
                s.child(
                    column()
                        .p_6()
                        .gap_3()
                        .items_center()
                        .justify_center()
                        .text_center()
                        .child(if searching {
                            row()
                                .gap_2()
                                .text_color(palette.accent)
                                .child(
                                    Spinner::new()
                                        .with_size(px(18.))
                                        .color(palette.accent.into()),
                                )
                                .child(div().text_sm().text_color(palette.muted).child(hint))
                                .into_any_element()
                        } else {
                            column()
                                .gap_2()
                                .items_center()
                                .child(div().text_color(palette.muted).opacity(0.6).child(icon(
                                    if showing_tracks {
                                        Icon::AudioLines
                                    } else if discover {
                                        Icon::Radio
                                    } else {
                                        Icon::Bookmark
                                    },
                                    24.,
                                )))
                                .child(div().text_sm().text_color(palette.muted).child(hint))
                                .when(can_retry_search, |c| {
                                    c.child(
                                        button("empty-retry", "Retry directory request")
                                            .h(px(30.))
                                            .px_3()
                                            .bg(palette.surface)
                                            .border_1()
                                            .border_color(palette.border)
                                            .hover(move |st| st.bg(palette.hover))
                                            .gap_1p5()
                                            .text_xs()
                                            .text_color(palette.accent)
                                            .child(icon(Icon::RefreshCw, 13.))
                                            .child("Retry")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.focus.focus(window, cx);
                                                this.retry_failed_search(cx);
                                            })),
                                    )
                                })
                                .into_any_element()
                        }),
                )
            })
            .child(if showing_tracks {
                uniform_list(
                    "heard-tracks",
                    self.app_state.heard_tracks.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| this.heard_track_row(i, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
            } else {
                uniform_list(
                    "stations",
                    self.rows.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|i| this.station(i, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0()
            })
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
                    .child(self.browser(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Palette;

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

    #[test]
    fn light_and_dark_palettes_contrast_distinctly() {
        let dark = Palette::for_appearance(true, false);
        let light = Palette::for_appearance(false, false);
        assert!(dark.backdrop.r < light.backdrop.r);
        assert!(dark.text.r > light.text.r);
    }
}
