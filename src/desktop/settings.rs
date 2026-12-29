use gpui::{
    ClipboardItem, Context, Div, ElementId, FontWeight, Menu, MenuItem, Role, SharedString,
    Stateful, SystemMenuType, Window, div, prelude::*, px,
};
use gpui_component::{Sizable, spinner::Spinner, switch::Switch};
use gpui_kit_assets::IconName as Icon;
use radio_slate::{
    application::{DisplayableAlert, HistoryScope},
    config::AppearanceMode,
    core::playback::{EqualizerPreset, SleepTimer},
    infrastructure::{UpdateCheckState, detect_audio_backends, log_file_path},
};

use super::login_item;
use super::{
    CheckForUpdates, CloseWindow, Desktop, ExportDiagnostics, HideApp, HideOtherApps,
    MinimizeWindow, NextStation, OpenAbout, OpenLicenses, OpenRadioBrowser, OpenSettings,
    OpenSourceCode, PreviousStation, QuitApp, ReportIssue, RevealLogFile, ShowAllApps,
    ShowDiscover, ShowLibrary, ShowNowPlaying, ShowRecent, SupportShoutKit, Tab, ToggleGlass,
    TogglePlayback, ToggleSaved, ToggleTitlebar, ZoomWindow,
    view::{
        FOCUS, Palette, button, column, focus_ring, icon, pill, row, segmented_option,
        segmented_track, text,
    },
};

pub(crate) const REPOSITORY_URL: &str = "https://github.com/KevinTCoughlin/radio-slate";
pub(crate) const ISSUES_URL: &str = "https://github.com/KevinTCoughlin/radio-slate/issues";
pub(crate) const SPONSORS_URL: &str = "https://github.com/sponsors/KevinTCoughlin";
pub(crate) const RADIO_BROWSER_URL: &str = "https://www.radio-browser.info";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsView {
    General,
    Audio,
    Appearance,
    Diagnostics,
    About,
    Licenses,
}

impl SettingsView {
    const TABS: &[(Self, &'static str, Icon)] = &[
        (Self::General, "General", Icon::SlidersHorizontal),
        (Self::Audio, "Audio", Icon::AudioLines),
        (Self::Appearance, "Appearance", Icon::Palette),
        (Self::Diagnostics, "Diagnostics", Icon::Activity),
        (Self::About, "About", Icon::Info),
    ];
}

pub(crate) struct BundledLicense {
    pub(crate) name: &'static str,
    pub(crate) spdx: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) text: &'static str,
}

pub(crate) struct CreditEntry {
    pub(crate) name: &'static str,
    pub(crate) version: &'static str,
    pub(crate) license: &'static str,
    pub(crate) purpose: &'static str,
}

pub(crate) const BUNDLED_LICENSES: &[BundledLicense] = &[
    BundledLicense {
        name: "ShoutKit GPUI (radio-slate & shoutkit-core)",
        spdx: "MIT",
        summary: "ShoutKit desktop player, CLI, tray service, and platform-neutral core library.",
        text: include_str!("../../LICENSE"),
    },
    BundledLicense {
        name: "GPUI & gpui-component",
        spdx: "Apache-2.0",
        summary: "Hardware-accelerated UI framework and desktop component primitives.",
        text: include_str!("../../assets/LICENSE-APACHE"),
    },
    BundledLicense {
        name: "Lucide Icons (gpui-kit-assets)",
        spdx: "ISC",
        summary: "Vector UI icons bundled in ShoutKit GPUI.",
        text: include_str!("../../assets/LICENSE-LUCIDE"),
    },
];

pub(crate) const THIRD_PARTY_CREDITS: &[CreditEntry] = &[
    CreditEntry {
        name: "gpui / gpui_platform",
        version: "0.3",
        license: "Apache-2.0",
        purpose: "GPU-accelerated desktop windowing, rendering, and platform menu integration.",
    },
    CreditEntry {
        name: "gpui-component",
        version: "1.1",
        license: "Apache-2.0",
        purpose: "Input controls, icons, spinner, theme management, and root window wrapper.",
    },
    CreditEntry {
        name: "gpui-kit-assets",
        version: "1.1",
        license: "MIT / ISC",
        purpose: "Bundled SVG icon set powered by Lucide.",
    },
    CreditEntry {
        name: "clap",
        version: "4.x",
        license: "MIT OR Apache-2.0",
        purpose: "Command-line argument parser for the radio-slate binary.",
    },
    CreditEntry {
        name: "serde & serde_json",
        version: "1.0",
        license: "MIT OR Apache-2.0",
        purpose: "Station library, config, state, and directory JSON serialization.",
    },
    CreditEntry {
        name: "anyhow",
        version: "1.0",
        license: "MIT OR Apache-2.0",
        purpose: "Structured error context propagation.",
    },
    CreditEntry {
        name: "url",
        version: "2.5",
        license: "MIT OR Apache-2.0",
        purpose: "Stream URL validation, query encoding, and directory mirror construction.",
    },
    CreditEntry {
        name: "auto-launch & smappservice-rs",
        version: "0.6 / 0.1",
        license: "MIT",
        purpose: "Launch-on-login integration via macOS SMAppService, XDG Autostart, and Windows Run.",
    },
    CreditEntry {
        name: "souvlaki",
        version: "0.9",
        license: "MIT",
        purpose: "macOS Now Playing / Control Center and Windows SMTC media controls.",
    },
    CreditEntry {
        name: "rfd",
        version: "0.18",
        license: "MIT",
        purpose: "Native OS file Open and Save dialogs for library import, backup, and diagnostics.",
    },
    CreditEntry {
        name: "thiserror & tracing",
        version: "2.0 / 0.1",
        license: "MIT OR Apache-2.0",
        purpose: "Structured error derives and diagnostic logging.",
    },
    CreditEntry {
        name: "mpv / ffplay (external subprocesses)",
        version: "System",
        license: "GPL-2.0+ / LGPL-2.1+",
        purpose: "Invoked externally from the user's system when available; not statically linked.",
    },
];

/// Application menu bar shared with macOS native menus and desktop shortcuts.
pub(crate) fn app_menus() -> Vec<Menu> {
    let reveal_logs_label = if cfg!(target_os = "macos") {
        "Reveal Logs in Finder"
    } else {
        "Reveal Log File"
    };
    let mut view = vec![
        MenuItem::action("Now Playing", ShowNowPlaying),
        MenuItem::action("Discover", ShowDiscover),
        MenuItem::action("Library", ShowLibrary),
        MenuItem::action("Recent", ShowRecent),
        MenuItem::separator(),
        MenuItem::action("Translucent Window", ToggleGlass),
    ];
    if cfg!(target_os = "macos") {
        view.push(MenuItem::action("Show or Hide Title Bar", ToggleTitlebar));
    }
    vec![
        Menu::new("ShoutKit").items([
            MenuItem::action("About ShoutKit", OpenAbout),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::action("Open Source Licenses…", OpenLicenses),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide ShoutKit", HideApp),
            MenuItem::action("Hide Others", HideOtherApps),
            MenuItem::action("Show All", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action("Quit ShoutKit", QuitApp),
        ]),
        Menu::new("Playback").items([
            MenuItem::action("Play / Stop", TogglePlayback),
            MenuItem::action("Previous Station", PreviousStation),
            MenuItem::action("Next Station", NextStation),
            MenuItem::separator(),
            MenuItem::action("Add or Remove from Library", ToggleSaved),
        ]),
        Menu::new("View").items(view),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Source Code", OpenSourceCode),
            MenuItem::action("Report an Issue", ReportIssue),
            MenuItem::action("Radio Browser", OpenRadioBrowser),
            MenuItem::action("Support ShoutKit", SupportShoutKit),
            MenuItem::separator(),
            MenuItem::action(reveal_logs_label, RevealLogFile),
            MenuItem::action("Export Diagnostics…", ExportDiagnostics),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Open Source Licenses…", OpenLicenses),
        ]),
    ]
}

fn section_heading(palette: Palette, title: &'static str) -> Stateful<Div> {
    div()
        .id(title)
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(title)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.accent)
        .child(title.to_uppercase())
}

/// Small print under a heading.
fn note(palette: Palette, id: &'static str, words: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .text_color(palette.muted)
        .child(text(id, words))
}

/// A setting's name and what it does, with its control on the right.
fn setting_row(
    palette: Palette,
    id: &'static str,
    title: &'static str,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    row()
        .justify_between()
        .gap_4()
        .child(
            column()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text)
                        // The control carries this as its name.
                        .child(title),
                )
                .child(note(palette, id, detail)),
        )
        .child(div().flex_shrink_0().child(control))
}

fn switch(palette: Palette, id: &'static str, label: &'static str, on: bool) -> Switch {
    Switch::new(id)
        .checked(on)
        .color(palette.accent)
        .accessibility_label(label)
}

fn count_label(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// Shorten the home folder to `~`.
fn display_path(path: &str) -> String {
    std::env::home_dir()
        .and_then(|home| {
            let rest = std::path::Path::new(path).strip_prefix(&home).ok()?;
            if rest.as_os_str().is_empty() {
                Some("~".to_owned())
            } else {
                Some(format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()))
            }
        })
        .unwrap_or_else(|| path.to_owned())
}

fn card(palette: Palette, content: Div) -> Div {
    content
        .w_full()
        .p_4()
        .rounded_xl()
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap_3()
}

fn chip_button(
    palette: Palette,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let label = label.into();
    pill(palette, id, label.clone(), active)
        .h(px(30.))
        .when(!active, |b| b.bg(palette.chip))
        .child(label)
}

fn icon_chip_button(
    palette: Palette,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: Icon,
    active: bool,
) -> Stateful<Div> {
    let label = label.into();
    pill(palette, id, label.clone(), active)
        .h(px(30.))
        .when(!active, |b| b.bg(palette.chip))
        .child(icon(glyph, 13.))
        .child(label)
}

fn is_safe_release_url(url: &str) -> bool {
    radio_slate::infrastructure::updates::validate_release_url(url).as_deref() == Some(url)
}

fn link_row(
    palette: Palette,
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    leading: Icon,
    trailing: Icon,
) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(title.to_owned())
        .tab_index(0)
        .focus_visible(focus_ring(gpui::rgb(FOCUS)))
        .w_full()
        .px_3()
        .py_2p5()
        .rounded_lg()
        .bg(palette.chip)
        .border_1()
        .border_color(palette.border)
        .hover(move |s| s.bg(palette.hover))
        .justify_between()
        .cursor_pointer()
        .gap_3()
        .child(
            row()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(div().text_color(palette.accent).child(icon(leading, 16.)))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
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
        .child(div().text_color(palette.muted).child(icon(trailing, 15.)))
}

fn key_value_row(palette: Palette, key: &'static str, value: String) -> Div {
    row()
        .gap_3()
        .text_xs()
        .child(
            div()
                .w(px(96.))
                .flex_shrink_0()
                .text_color(palette.muted)
                .child(text((key, 0_usize), key)),
        )
        .child(
            // Paths keep both ends: the end is what tells them apart.
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_middle()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text)
                .child(text((key, 1_usize), value)),
        )
}

pub(crate) fn current_app_version() -> &'static str {
    option_env!("RELEASE_VERSION")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub(crate) fn version_label() -> String {
    format!(
        "{} ({} · {})",
        current_app_version(),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

impl Desktop {
    pub(crate) fn toggle_launch_at_login(&mut self, cx: &mut Context<Self>) {
        let next = !self.launch_at_login;
        match login_item::set_enabled(next) {
            Ok(enabled) => {
                self.launch_at_login = enabled;
            }
            Err(error) => {
                tracing::warn!(%error, "launch-at-login update failed");
                self.launch_at_login = login_item::is_enabled();
                self.set_last_error(format!("Launch on login failed: {error}"));
                if cfg!(target_os = "macos") {
                    self.alert = Some(DisplayableAlert::LoginItemNeedsApproval {
                        details: Some(error.to_string()),
                    });
                } else {
                    self.set_operation_error(
                        "Change Open at Login",
                        "Check your system's startup settings.",
                        &error,
                    );
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn open_settings(
        &mut self,
        view: SettingsView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Moving between settings tabs leaves the pressed tab on screen; every
        // other way in or out removes whatever had the focus.
        let between_tabs = self.tab == Tab::Settings
            && self.settings_view != SettingsView::Licenses
            && view != SettingsView::Licenses;
        self.set_search_aside(cx);
        if self.tab != Tab::Settings {
            self.clear_transient_alert();
        }
        if view == SettingsView::Diagnostics {
            if self.player_label.is_empty() {
                self.player_label = "Checking…".to_owned();
            }
            cx.spawn(async move |this, cx| {
                let label = cx
                    .background_executor()
                    .spawn(async { detect_audio_backends() })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.player_label != label {
                        this.player_label = label;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if view == SettingsView::General {
            cx.spawn(async move |this, cx| {
                let enabled = cx
                    .background_executor()
                    .spawn(async { login_item::is_enabled() })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.launch_at_login != enabled {
                        this.launch_at_login = enabled;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.tab = Tab::Settings;
        self.settings_view = view;
        self.settings_scroll.scroll_to_item(0);
        if between_tabs {
            self.settle_focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn select_license(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < BUNDLED_LICENSES.len() {
            self.selected_license = index;
            cx.notify();
        }
    }

    pub(crate) fn copy_selected_license(&mut self, cx: &mut Context<Self>) {
        let license = BUNDLED_LICENSES
            .get(self.selected_license)
            .unwrap_or(&BUNDLED_LICENSES[0]);
        cx.write_to_clipboard(ClipboardItem::new_string(license.text.to_owned()));
        self.set_notice(format!("Copied the {} license.", license.spdx));
        cx.notify();
    }

    pub(super) fn settings_panel(&self, cx: &Context<Self>) -> Div {
        if self.settings_view == SettingsView::Licenses {
            return self.licenses_panel(cx);
        }
        let palette = self.palette();
        let body = match self.settings_view {
            SettingsView::General => self.settings_general_pane(cx),
            SettingsView::Audio => self.settings_audio_pane(cx),
            SettingsView::Appearance => self.settings_appearance_pane(cx),
            SettingsView::Diagnostics => self.settings_diagnostics_pane(cx),
            SettingsView::About => self.settings_about_pane(cx),
            SettingsView::Licenses => unreachable!("handled above"),
        };

        let mut tab_bar = segmented_track(palette)
            .id("settings-tablist")
            .self_start()
            .flex_wrap()
            .role(Role::TabList);
        for (idx, &(view, label, glyph)) in SettingsView::TABS.iter().enumerate() {
            let active = self.settings_view == view;
            tab_bar = tab_bar.child(
                segmented_option(palette, ("settings-tab", idx), label, active)
                    .h(px(28.))
                    .px_3()
                    .child(icon(glyph, 13.))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_settings(view, window, cx);
                    })),
            );
        }

        column().flex_1().min_h_0().gap_3().child(tab_bar).child(
            div()
                .id("settings-scroll")
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .overflow_y_scroll()
                .track_scroll(&self.settings_scroll)
                .child(body),
        )
    }

    fn settings_general_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let data_dir = self.store.config_dir().map_or_else(
            || "a local folder".to_owned(),
            |path| display_path(&path.display().to_string()),
        );
        let recent = self.app_state.recent_stations.len();
        let heard = self.app_state.heard_tracks.len();
        #[cfg(target_os = "macos")]
        let login_detail = login_item::approval_hint(self.launch_at_login);
        #[cfg(not(target_os = "macos"))]
        let login_detail = "Open ShoutKit when you sign in.";

        let action = |id: &'static str, label: &'static str| {
            chip_button(palette, id, label.to_owned(), false)
        };
        column()
            .gap_4()
            .pb_6()
            .child(card(
                palette,
                column()
                    .child(section_heading(palette, "Startup"))
                    .child(setting_row(
                        palette,
                        "open-at-login",
                        "Open at Login",
                        login_detail,
                        switch(palette, "settings-login-toggle", "Open at Login", self.launch_at_login)
                            .on_click(cx.listener(|this, _: &bool, window, cx| {
                                this.settle_focus(window, cx);
                                this.toggle_launch_at_login(cx);
                            })),
                    )),
            ))
            .child(card(
                palette,
                column()
                    .child(section_heading(palette, "Privacy"))
                    .child(setting_row(
                        palette,
                        "album-artwork",
                        "Look Up Album Artwork",
                        "Sends the artist and song title to Apple to find album covers. When off, only station logos are shown.",
                        switch(
                            palette,
                            "settings-art-toggle",
                            "Look Up Album Artwork",
                            self.config.fetch_album_artwork,
                        )
                        .on_click(cx.listener(|this, _: &bool, window, cx| {
                            this.settle_focus(window, cx);
                            this.toggle_album_artwork(cx);
                        })),
                    ))
                    .child(setting_row(
                        palette,
                        "history",
                        "Listening History",
                        format!(
                            "{} and {}, kept only on this device.",
                            count_label(recent, "recent station"),
                            count_label(heard, "heard track")
                        ),
                        if recent + heard == 0 {
                            action("settings-clear-history", "Clear All…")
                                .text_color(palette.muted)
                                .cursor_default()
                                .tab_stop(false)
                        } else {
                            action("settings-clear-history", "Clear All…")
                                .text_color(palette.error)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.request_clear_history(HistoryScope::All, window, cx);
                                }))
                        },
                    ))
                    .child(note(
                        palette,
                        "privacy-note",
                        "ShoutKit has no analytics, no ads and no accounts.",
                    )),
            ))
            .child(card(
                palette,
                column()
                    .child(section_heading(palette, "Library and Backup"))
                    .child(note(
                        palette,
                        "library-note",
                        format!(
                            "{}, kept in {data_dir}",
                            count_label(self.library.len(), "saved station")
                        ),
                    ))
                    .child(
                        row()
                            .gap_2()
                            .flex_wrap()
                            .child(action("import-file", "Import Stations…").on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.import_library_dialog(window, cx);
                                },
                            )))
                            .child(action("save-backup", "Save Backup…").on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.export_library_dialog(window, cx);
                                },
                            )))
                            .child(action("export-m3u", "Copy as M3U").on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.copy_library_m3u(cx);
                                },
                            )))
                            .child(action("export-json", "Copy as JSON").on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.copy_library_json(cx);
                                },
                            )))
                            .child(
                                action(
                                    "reveal-data-dir",
                                    if cfg!(target_os = "macos") {
                                        "Reveal in Finder"
                                    } else {
                                        "Open Data Folder"
                                    },
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.reveal_data_folder(cx);
                                })),
                            )
                            .child(action("copy-data-dir", "Copy Folder Path").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.copy_data_folder(cx);
                                }),
                            )),
                    ),
            ))
    }

    fn settings_audio_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let sleep_status = self.sleep_remaining_secs.map_or_else(
            || "Stop playing after a while.".to_owned(),
            |secs| format!("Stops in {:02}:{:02}.", secs / 60, secs % 60),
        );
        let eq = self.config.equalizer_preset;

        let mut sleep_row = row().gap_2().flex_wrap();
        for &(minutes, label) in SleepTimer::PRESETS_MINUTES {
            let active = self.sleep_minutes == minutes
                && (minutes == 0 || self.sleep_remaining_secs.is_some());
            sleep_row = sleep_row.child(
                chip_button(
                    palette,
                    ("settings-sleep", minutes),
                    label.to_owned(),
                    active,
                )
                .aria_selected(active)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.set_sleep_timer_minutes(minutes, cx);
                })),
            );
        }

        let mut eq_row = row().gap_2().flex_wrap();
        for (idx, &preset) in EqualizerPreset::ALL.iter().enumerate() {
            let active = eq == preset;
            eq_row = eq_row.child(
                chip_button(
                    palette,
                    ("settings-eq", idx),
                    preset.label().to_owned(),
                    active,
                )
                .aria_selected(active)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.set_equalizer_preset(preset, cx);
                })),
            );
        }

        column()
            .gap_4()
            .pb_6()
            .child(card(
                palette,
                column()
                    .child(section_heading(palette, "Sleep Timer"))
                    .child(note(palette, "sleep-note", sleep_status))
                    .child(sleep_row),
            ))
            .child(card(
                palette,
                column()
                    .child(section_heading(palette, "Equalizer"))
                    .child(note(
                        palette,
                        "sound-note",
                        "With mpv, equalizer and volume changes apply while you listen. With ffplay, the station reconnects, so the sound stops for a moment.",
                    ))
                    .child(eq_row),
            ))
    }

    fn settings_appearance_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let current_mode = self.config.appearance;

        let mut mode_row = row().gap_2().flex_wrap();
        for (idx, &mode) in AppearanceMode::ALL.iter().enumerate() {
            let glyph = match mode {
                AppearanceMode::System => Icon::Monitor,
                AppearanceMode::Light => Icon::Sun,
                AppearanceMode::Dark => Icon::Moon,
            };
            let active = current_mode == mode;
            mode_row = mode_row.child(
                icon_chip_button(
                    palette,
                    ("appearance-mode", idx),
                    mode.label().to_owned(),
                    glyph,
                    active,
                )
                .aria_selected(active)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.set_appearance_mode(mode, window, cx);
                })),
            );
        }

        column()
            .gap_4()
            .pb_6()
            .child(card(
                palette,
                column()
                    .child(section_heading(palette, "Theme"))
                    .child(mode_row),
            ))
            .child(card(
                palette,
                column()
                    .child(section_heading(palette, "Window"))
                    .child(setting_row(
                        palette,
                        "translucent",
                        "Translucent Window",
                        "Lets the desktop show through the window.",
                        switch(
                            palette,
                            "settings-glass-toggle",
                            "Translucent Window",
                            self.config.window_glass,
                        )
                        .on_click(cx.listener(|this, _: &bool, window, cx| {
                            this.settle_focus(window, cx);
                            this.toggle_window_glass(window, cx);
                        })),
                    ))
                    .when(cfg!(target_os = "macos"), |c| {
                        c.child(setting_row(
                            palette,
                            "title-bar",
                            "Hide Title Bar",
                            "Removes the close, minimize and zoom buttons. Drag the ShoutKit header to move the window.",
                            switch(
                                palette,
                                "settings-titlebar-toggle",
                                "Hide Title Bar",
                                self.config.hide_titlebar,
                            )
                            .on_click(cx.listener(|this, _: &bool, window, cx| {
                                this.settle_focus(window, cx);
                                this.toggle_hide_titlebar(window, cx);
                            })),
                        ))
                    }),
            ))
    }

    fn settings_diagnostics_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let data_dir = self.store.config_dir().map_or_else(
            || "Unavailable".to_owned(),
            |p| display_path(&p.display().to_string()),
        );
        let log_path = log_file_path().map_or_else(
            || "None".to_owned(),
            |p| display_path(&p.display().to_string()),
        );
        let last_error = self.last_error.clone().unwrap_or_else(|| "None".to_owned());

        column()
            .gap_4()
            .pb_6()
            .child(card(
                palette,
                column()
                    .gap_2()
                    .child(section_heading(palette, "System"))
                    .child(key_value_row(palette, "Version", version_label()))
                    .child(key_value_row(
                        palette,
                        "Playback",
                        self.playback_state_label().to_owned(),
                    ))
                    .child(key_value_row(palette, "Player", self.player_label.clone()))
                    .child(key_value_row(palette, "Last Error", last_error))
                    .child(key_value_row(palette, "Data Folder", data_dir))
                    .child(key_value_row(palette, "Log File", log_path))
                    .child(note(
                        palette,
                        "report-note",
                        "Passwords and access tokens are removed from reports.",
                    )),
            ))
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Get Help"))
                    .child(
                        row()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                icon_chip_button(
                                    palette,
                                    "diag-reveal-data",
                                    "Open Data Folder".to_owned(),
                                    Icon::FolderOpen,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.settle_focus(window, cx);
                                        this.reveal_data_folder(cx);
                                    },
                                )),
                            )
                            .child(
                                icon_chip_button(
                                    palette,
                                    "diag-reveal-log",
                                    if cfg!(target_os = "macos") {
                                        "Reveal Logs in Finder"
                                    } else {
                                        "Reveal Log File"
                                    }
                                    .to_owned(),
                                    Icon::FileText,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.settle_focus(window, cx);
                                        this.reveal_log_file(cx);
                                    },
                                )),
                            )
                            .child(
                                icon_chip_button(
                                    palette,
                                    "diag-copy",
                                    "Copy Diagnostics".to_owned(),
                                    Icon::Copy,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.settle_focus(window, cx);
                                        this.copy_diagnostics(cx);
                                    },
                                )),
                            )
                            .child(
                                icon_chip_button(
                                    palette,
                                    "diag-export",
                                    "Export Diagnostics…".to_owned(),
                                    Icon::Download,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.settle_focus(window, cx);
                                        this.export_diagnostics_dialog(window, cx);
                                    },
                                )),
                            ),
                    ),
            ))
    }

    fn settings_about_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let busy = matches!(
            self.update_state,
            UpdateCheckState::Checking
                | UpdateCheckState::Downloading { .. }
                | UpdateCheckState::Installing { .. }
        );

        let update_status: Div = match &self.update_state {
            UpdateCheckState::Idle => div()
                .text_xs()
                .text_color(palette.muted)
                .child("See whether a newer version of ShoutKit is out."),
            UpdateCheckState::Checking => row()
                .gap_2()
                .text_color(palette.accent)
                .child(
                    Spinner::new()
                        .with_size(px(14.))
                        .color(palette.accent.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted)
                        .child("Checking for updates…"),
                ),
            UpdateCheckState::Downloading { latest } => {
                let size_hint = latest
                    .asset
                    .as_ref()
                    .filter(|a| a.size_bytes > 0)
                    .map_or_default(|a| {
                        format!(" ({:.1} MB)", a.size_bytes as f64 / (1024.0 * 1024.0))
                    });
                row()
                    .gap_2()
                    .text_color(palette.accent)
                    .child(
                        Spinner::new()
                            .with_size(px(14.))
                            .color(palette.accent.into()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(format!("Downloading {}{size_hint}…", latest.name)),
                    )
            }
            UpdateCheckState::Installing { latest } => row()
                .gap_2()
                .text_color(palette.accent)
                .child(
                    Spinner::new()
                        .with_size(px(14.))
                        .color(palette.accent.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(format!("Verifying SHA-256 & installing {}…", latest.name)),
                ),
            UpdateCheckState::ReadyToRelaunch { latest, .. } => {
                row()
                    .justify_between()
                    .gap_3()
                    .p_2p5()
                    .rounded_lg()
                    .bg(palette.info_bg)
                    .border_1()
                    .border_color(palette.border)
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .text_color(palette.accent)
                            .child(icon(Icon::Check, 15.))
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.accent)
                                            .child(format!("Installed {}", latest.name)),
                                    )
                                    .child(div().text_xs().text_color(palette.muted).child(
                                        "Relaunch ShoutKit to switch to the updated build.",
                                    )),
                            ),
                    )
                    .child(
                        icon_chip_button(
                            palette,
                            "relaunch-update",
                            "Relaunch Now".to_owned(),
                            Icon::RefreshCw,
                            true,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settle_focus(window, cx);
                            this.relaunch_after_update(cx);
                        })),
                    )
            }
            UpdateCheckState::UpToDate { current } => row()
                .gap_1p5()
                .text_color(palette.accent)
                .child(icon(Icon::Check, 14.))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text)
                        .child(format!("ShoutKit {current} is up to date.")),
                ),
            UpdateCheckState::UpdateAvailable { current, latest } => {
                let release_url = latest.html_url.clone();
                let can_install = latest
                    .asset
                    .as_ref()
                    .is_some_and(|asset| self.install_support.can_install(asset));
                let badge = if latest.nightly {
                    " (nightly preview)"
                } else if latest.prerelease {
                    " (pre-release)"
                } else {
                    ""
                };
                let target_label = if latest.nightly {
                    latest
                        .published_at
                        .as_deref()
                        .and_then(|ts| ts.get(..10))
                        .map_or_else(
                            || latest.tag_name.clone(),
                            |date| format!("{} · {date}", latest.tag_name),
                        )
                } else {
                    latest.tag_name.clone()
                };
                let mut actions = row().gap_2();
                if can_install {
                    actions = actions.child(
                        icon_chip_button(
                            palette,
                            "install-update",
                            "Install Update".to_owned(),
                            Icon::Download,
                            true,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settle_focus(window, cx);
                            this.install_available_update(cx);
                        })),
                    );
                }
                if is_safe_release_url(&release_url) {
                    actions = actions.child(
                        chip_button(
                            palette,
                            "open-release",
                            if can_install {
                                "Release Notes"
                            } else {
                                "Open Release"
                            }
                            .to_owned(),
                            !can_install,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.settle_focus(window, cx);
                                cx.open_url(&release_url);
                            },
                        )),
                    );
                }
                let mut details = column()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.accent)
                            .child(format!("Update available: {}{badge}", latest.name)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(format!("Current: {current} → Latest: {target_label}")),
                    );
                if let Some(hint) = self.install_support.hint() {
                    details = details.child(div().text_xs().text_color(palette.muted).child(hint));
                }
                row()
                    .justify_between()
                    .gap_3()
                    .p_2p5()
                    .rounded_lg()
                    .bg(palette.info_bg)
                    .border_1()
                    .border_color(palette.border)
                    .child(details)
                    .child(actions)
            }
            UpdateCheckState::Failed { message } => row()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.warning)
                        .child(format!("Update check failed: {message}")),
                )
                .child(
                    icon_chip_button(
                        palette,
                        "retry-update-check",
                        "Retry".to_owned(),
                        Icon::RefreshCw,
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settle_focus(window, cx);
                        this.check_for_updates(cx);
                    })),
                ),
        };

        column()
            .gap_4()
            .pb_6()
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(
                        row()
                            .justify_between()
                            .child(section_heading(palette, "Updates"))
                            .child(
                                icon_chip_button(
                                    palette,
                                    "check-updates",
                                    if busy {
                                        "Working…"
                                    } else {
                                        "Check for Updates…"
                                    }
                                    .to_owned(),
                                    Icon::RefreshCw,
                                    false,
                                )
                                .when(busy, |b| b.text_color(palette.muted).cursor_default())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.settle_focus(window, cx);
                                    this.check_for_updates(cx);
                                })),
                            ),
                    )
                    .child(update_status)
                    .child(setting_row(
                        palette,
                        "prereleases",
                        "Include Pre-releases / Nightly",
                        "Also offer nightly previews and alpha, beta and release candidate versions.",
                        switch(
                            palette,
                            "settings-prerelease-toggle",
                            "Include Pre-releases / Nightly",
                            self.config.include_prereleases,
                        )
                        .on_click(cx.listener(|this, _: &bool, window, cx| {
                            this.settle_focus(window, cx);
                            this.toggle_include_prereleases(cx);
                        })),
                    )),
            ))
            .child(card(
                palette,
                column()
                    .gap_2()
                    .child(
                        row()
                            .justify_between()
                            .child(section_heading(palette, "About"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.muted)
                                    .child(format!("Version {}", version_label())),
                            ),
                    )
                    .child(
                        link_row(
                            palette,
                            "about-licenses",
                            "Open Source Licenses",
                            "Bundled licenses and third-party notices",
                            Icon::FileText,
                            Icon::ChevronRight,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings(SettingsView::Licenses, window, cx);
                        })),
                    )
                    .child(
                        link_row(
                            palette,
                            "about-source",
                            "Source Code",
                            REPOSITORY_URL,
                            Icon::Code,
                            Icon::ExternalLink,
                        )
                        .on_click(cx.listener(|this, _, window, cx| { this.settle_focus(window, cx); cx.open_url(REPOSITORY_URL); })),
                    )
                    .child(
                        link_row(
                            palette,
                            "about-issues",
                            "Report an Issue",
                            ISSUES_URL,
                            Icon::Bug,
                            Icon::ExternalLink,
                        )
                        .on_click(cx.listener(|this, _, window, cx| { this.settle_focus(window, cx); cx.open_url(ISSUES_URL); })),
                    )
                    .child(
                        link_row(
                            palette,
                            "about-radiobrowser",
                            "Radio Browser",
                            RADIO_BROWSER_URL,
                            Icon::Globe,
                            Icon::ExternalLink,
                        )
                        .on_click(cx.listener(|this, _, window, cx| { this.settle_focus(window, cx); cx.open_url(RADIO_BROWSER_URL); })),
                    )
                    .child(
                        link_row(
                            palette,
                            "about-sponsors",
                            "Support ShoutKit",
                            SPONSORS_URL,
                            Icon::Heart,
                            Icon::ExternalLink,
                        )
                        .on_click(cx.listener(|this, _, window, cx| { this.settle_focus(window, cx); cx.open_url(SPONSORS_URL); })),
                    )
                    .child(
                        div()
                            .pt_1()
                            .text_xs()
                            .text_color(palette.muted)
                            .child("ShoutKit's code name is Holmdel, after the Bell Labs site in Holmdel, New Jersey where the cosmic microwave background was discovered. Station discovery is powered by Radio Browser, a free, community-run directory."),
                    ),
            ))
    }

    fn licenses_panel(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let selected = BUNDLED_LICENSES
            .get(self.selected_license)
            .unwrap_or(&BUNDLED_LICENSES[0]);

        let mut license_chips = row().gap_2().flex_wrap();
        for (idx, license) in BUNDLED_LICENSES.iter().enumerate() {
            license_chips = license_chips.child(
                chip_button(
                    palette,
                    ("license-tab", idx),
                    format!("{} ({})", license.name, license.spdx),
                    idx == self.selected_license,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settle_focus(window, cx);
                    this.select_license(idx, cx);
                })),
            );
        }

        let mut credit_list = column().gap_2();
        for entry in THIRD_PARTY_CREDITS {
            credit_list = credit_list.child(
                column()
                    .p_3()
                    .rounded_lg()
                    .bg(palette.chip)
                    .border_1()
                    .border_color(palette.border)
                    .gap_1()
                    .child(
                        row()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text)
                                    .child(format!("{}  ·  {}", entry.name, entry.version)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.accent)
                                    .child(entry.license),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(entry.purpose),
                    ),
            );
        }

        let body = column()
            .gap_4()
            .pb_6()
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(
                        row()
                            .justify_between()
                            .child(section_heading(palette, "Bundled License Texts"))
                            .child(
                                chip_button(palette, "copy-license", "Copy Text".to_owned(), false)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.settle_focus(window, cx);
                                        this.copy_selected_license(cx);
                                    })),
                            ),
                    )
                    .child(license_chips)
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(selected.summary),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(palette.chip)
                            .border_1()
                            .border_color(palette.border)
                            .text_xs()
                            .text_color(palette.text)
                            .child(selected.text),
                    ),
            ))
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Dependencies & Attributions"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child("Key runtime crates and bundled assets shipped in ShoutKit. Full dependency metadata is tracked in Cargo.toml and Cargo.lock."),
                    )
                    .child(credit_list),
            ));

        column()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                row().px_1().justify_between().child(
                    row()
                        .gap_2()
                        .child(
                            button("licenses-back", "Back to About")
                                .h(px(32.))
                                .px_3()
                                .bg(palette.surface)
                                .border_1()
                                .border_color(palette.border)
                                .hover(move |s| s.bg(palette.hover))
                                .gap_2()
                                .text_sm()
                                .text_color(palette.accent)
                                .child(icon(Icon::ArrowLeft, 15.))
                                .child("About")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_settings(SettingsView::About, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(palette.text)
                                .child("Open Source Licenses"),
                        ),
                ),
            )
            .child(
                div()
                    .id("licenses-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .overflow_y_scroll()
                    .track_scroll(&self.license_scroll)
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action_names(menu: &Menu) -> Vec<&str> {
        menu.items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn app_menus_include_shoutkit_window_and_help_items() {
        let menus = app_menus();
        let names: Vec<_> = menus.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(names, ["ShoutKit", "Playback", "View", "Window", "Help"]);

        let app_items = action_names(&menus[0]);
        assert!(app_items.contains(&"About ShoutKit"));
        assert!(app_items.contains(&"Check for Updates…"));
        assert!(app_items.contains(&"Settings…"));
        assert!(app_items.contains(&"Open Source Licenses…"));
        assert!(app_items.contains(&"Hide ShoutKit"));
        assert!(app_items.contains(&"Hide Others"));
        assert!(app_items.contains(&"Show All"));
        assert!(app_items.contains(&"Quit ShoutKit"));

        let view_items = action_names(&menus[2]);
        assert!(view_items.contains(&"Now Playing"));
        assert!(view_items.contains(&"Discover"));
        assert!(view_items.contains(&"Library"));
        assert!(view_items.contains(&"Recent"));
        assert!(view_items.contains(&"Translucent Window"));
        assert_eq!(
            view_items.contains(&"Show or Hide Title Bar"),
            cfg!(target_os = "macos")
        );

        let window_items = action_names(&menus[3]);
        assert!(window_items.contains(&"Minimize"));
        assert!(window_items.contains(&"Zoom"));
        assert!(window_items.contains(&"Close Window"));

        let help_items = action_names(&menus[4]);
        assert!(help_items.contains(&"Export Diagnostics…"));
        assert!(help_items.contains(&"Check for Updates…"));
        assert!(help_items.contains(&"Open Source Licenses…"));
    }

    #[test]
    fn bundled_licenses_embed_non_empty_full_texts() {
        assert_eq!(BUNDLED_LICENSES.len(), 3);
        for license in BUNDLED_LICENSES {
            assert!(!license.text.trim().is_empty(), "{}", license.name);
        }
        assert!(BUNDLED_LICENSES[0].text.contains("MIT License"));
        assert!(BUNDLED_LICENSES[1].text.contains("Apache License"));
        assert!(BUNDLED_LICENSES[2].text.contains("ISC License"));
        assert!(
            THIRD_PARTY_CREDITS
                .iter()
                .any(|entry| entry.name.contains("gpui"))
        );
        assert!(version_label().starts_with(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn release_url_guard_allows_only_https() {
        assert!(is_safe_release_url(
            "https://github.com/KevinTCoughlin/radio-slate/releases/tag/v0.2.0"
        ));
        for bad in [
            "http://example.test/release",
            "javascript:alert(1)",
            "file:///tmp/evil",
            "https://user:pass@example.test/release",
            "https://@example.test/release",
            "https:///no-host/release",
            "https://example.test/release with spaces",
            "https://example.test/release\n--flag",
            r"https://example.test\@evil.test/release",
            " https://github.com/KevinTCoughlin/radio-slate/releases/tag/v0.2.0",
        ] {
            assert!(
                !is_safe_release_url(bad),
                "unsafe release URL must be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn display_path_respects_home_directory_boundaries() {
        let Some(home) = std::env::home_dir().filter(|h| h.parent().is_some()) else {
            return;
        };
        let home_str = home.to_string_lossy();
        let home_trimmed = home_str.trim_end_matches(std::path::MAIN_SEPARATOR);
        let sibling = format!("{home_trimmed}2{}config", std::path::MAIN_SEPARATOR);
        assert_eq!(display_path(&sibling), sibling);
        assert_eq!(display_path(home_trimmed), "~");
        let inside = format!("{home_trimmed}{}logs", std::path::MAIN_SEPARATOR);
        assert_eq!(
            display_path(&inside),
            format!("~{}logs", std::path::MAIN_SEPARATOR)
        );
    }
}
