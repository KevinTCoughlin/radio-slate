use gpui::{Context, Div, FontWeight, Menu, MenuItem, SystemMenuType, div, prelude::*, px};
use gpui_component::{Sizable, spinner::Spinner};
use gpui_kit_assets::IconName as Icon;
use radio_slate::{
    config::AppearanceMode,
    core::playback::{EqualizerPreset, SleepTimer},
    infrastructure::{UpdateCheckState, log_file_path},
};

#[cfg(target_os = "macos")]
use super::login_item;
use super::updater;
use super::{
    CheckForUpdates, CloseWindow, Desktop, ExportDiagnostics, HideApp, HideOtherApps,
    MinimizeWindow, NextStation, OpenAbout, OpenLicenses, OpenRadioBrowser, OpenSettings,
    OpenSourceCode, PreviousStation, QuitApp, ReportIssue, RevealLogFile, ShowAllApps,
    ShowDiscover, ShowLibrary, ShowRecent, SupportShoutKit, ToggleGlass, TogglePlayback,
    ToggleTitlebar, ZoomWindow,
    view::{Palette, button, column, icon, row, tab_button},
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

const VOLUME_PRESETS: &[u8] = &[25, 50, 70, 85, 100];

/// Application menu bar shared with macOS native menus and desktop shortcuts.
pub(crate) fn app_menus() -> Vec<Menu> {
    let reveal_logs_label = if cfg!(target_os = "macos") {
        "Reveal Logs in Finder"
    } else {
        "Reveal Log File"
    };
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
        ]),
        Menu::new("View").items([
            MenuItem::action("Discover", ShowDiscover),
            MenuItem::action("Recent", ShowRecent),
            MenuItem::action("Library", ShowLibrary),
            MenuItem::separator(),
            MenuItem::action("Toggle Liquid Glass", ToggleGlass),
            MenuItem::action("Toggle Window Bar", ToggleTitlebar),
            MenuItem::separator(),
            MenuItem::action("Settings", OpenSettings),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Source Code", OpenSourceCode),
            MenuItem::action("Report an Issue", ReportIssue),
            MenuItem::action("Radio-Browser", OpenRadioBrowser),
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

fn section_heading(palette: Palette, title: &str) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.accent)
        .child(title.to_uppercase())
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

fn chip_button_base(
    palette: Palette,
    id: impl Into<gpui::ElementId>,
    aria_label: &str,
    active: bool,
) -> gpui::Stateful<Div> {
    button(id, aria_label)
        .h(px(30.))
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
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active { palette.accent } else { palette.text })
}

fn chip_button(
    palette: Palette,
    id: impl Into<gpui::ElementId>,
    label: String,
    active: bool,
) -> gpui::Stateful<Div> {
    chip_button_base(palette, id, &label, active).child(label)
}

fn icon_chip_button(
    palette: Palette,
    id: impl Into<gpui::ElementId>,
    label: String,
    glyph: Icon,
    active: bool,
) -> gpui::Stateful<Div> {
    chip_button_base(palette, id, &label, active)
        .gap_1p5()
        .child(icon(glyph, 13.))
        .child(label)
}

fn is_safe_release_url(url: &str) -> bool {
    url.starts_with("https://")
}

fn link_row(
    palette: Palette,
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    leading: Icon,
    trailing: Icon,
) -> gpui::Stateful<Div> {
    row()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(title.to_owned())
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
        .justify_between()
        .gap_3()
        .child(div().text_xs().text_color(palette.muted).child(key))
        .child(
            div()
                .truncate()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text)
                .child(value),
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

        let mut tab_bar = row()
            .id("settings-tablist")
            .gap_1p5()
            .flex_wrap()
            .role(gpui::Role::TabList);
        for (idx, &(view, label, glyph)) in SettingsView::TABS.iter().enumerate() {
            let active = self.settings_view == view;
            tab_bar = tab_bar.child(
                tab_button(("settings-tab", idx), label)
                    .h(px(30.))
                    .px_3()
                    .gap_1p5()
                    .bg(if active {
                        palette.active_bg
                    } else {
                        palette.surface
                    })
                    .border_1()
                    .border_color(palette.border)
                    .hover(move |s| s.bg(palette.hover))
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active {
                        palette.accent
                    } else {
                        palette.muted
                    })
                    .child(icon(glyph, 13.))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_settings(view, window, cx);
                    })),
            );
        }

        column()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                row()
                    .px_1()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text)
                            .child("Settings"),
                    )
                    .child(div().text_xs().text_color(palette.muted).child(
                        if cfg!(target_os = "macos") {
                            "Shortcut: ⌘,"
                        } else {
                            "Shortcut: Ctrl+,"
                        },
                    )),
            )
            .child(tab_bar)
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.settings_scroll)
                    .pr_1()
                    .child(body),
            )
    }

    fn settings_general_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let art_on = self.config.fetch_album_artwork;
        let login_on = self.launch_at_login;
        let data_dir = self.store.config_dir().map_or_else(
            || "Local config folder".to_owned(),
            |p| p.display().to_string(),
        );
        #[cfg(target_os = "macos")]
        let login_hint = Some(login_item::approval_hint(login_on));
        #[cfg(not(target_os = "macos"))]
        let login_hint: Option<&'static str> = None;

        column()
            .gap_4()
            .pb_4()
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Startup"))
                    .child(
                        row()
                            .justify_between()
                            .gap_3()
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
                                            .child("Launch on Login"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child("Start ShoutKit automatically when signing in (macOS Login Items, XDG Autostart, Windows Run)."),
                                    ),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "settings-login-toggle",
                                    if login_on { "On" } else { "Off" }.to_owned(),
                                    login_on,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.toggle_launch_at_login(cx);
                                })),
                            ),
                    )
                    .when_some(login_hint, |c, hint| {
                        c.child(
                            row()
                                .gap_1p5()
                                .text_color(palette.muted)
                                .child(icon(Icon::Info, 13.))
                                .child(div().text_xs().text_color(palette.muted).child(hint)),
                        )
                    }),
            ))
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Privacy"))
                    .child(
                        row()
                            .justify_between()
                            .gap_3()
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
                                            .child("Fetch Album Artwork"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child("Queries Apple iTunes Search with artist and song title; disable to show station artwork only."),
                                    ),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "settings-art-toggle",
                                    if art_on { "On" } else { "Off" }.to_owned(),
                                    art_on,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.toggle_album_artwork(cx);
                                })),
                            ),
                    )
                    .child(
                        row()
                            .justify_between()
                            .gap_3()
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
                                            .child("Local History"),
                                    )
                                    .child(div().text_xs().text_color(palette.muted).child(format!(
                                        "{} recent stations · {} heard tracks stored locally only",
                                        self.app_state.recent_stations.len(),
                                        self.app_state.heard_tracks.len()
                                    ))),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "settings-clear-history",
                                    "Clear All".to_owned(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.request_clear_all_history(cx);
                                })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child("ShoutKit has no analytics, no ads, and no accounts."),
                    ),
            ))
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Library & Backup"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(format!(
                                "{} bookmarked stations · Data folder: {}",
                                self.library.len(),
                                data_dir
                            )),
                    )
                    .child(
                        row()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                chip_button(
                                    palette,
                                    "import-file",
                                    "Import File…".to_owned(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.import_library_dialog(window, cx);
                                })),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "save-backup",
                                    "Save Backup…".to_owned(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.export_library_dialog(window, cx);
                                })),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "export-m3u",
                                    "Copy M3U Playlist".to_owned(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.copy_library_m3u(cx);
                                })),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "export-json",
                                    "Copy JSON Backup".to_owned(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.copy_library_json(cx);
                                })),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "reveal-data-dir",
                                    if cfg!(target_os = "macos") {
                                        "Reveal in Finder"
                                    } else {
                                        "Reveal Data Folder"
                                    }
                                    .to_owned(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.reveal_data_folder(cx);
                                })),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "copy-data-dir",
                                    "Copy Data Path".to_owned(),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.copy_data_folder(cx);
                                })),
                            ),
                    ),
            ))
    }

    fn settings_audio_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let sleep_status = match self.sleep_remaining_secs {
            Some(secs) => format!("Active · {:02}:{:02} remaining", secs / 60, secs % 60),
            None => "Off".to_owned(),
        };
        let eq = self.config.equalizer_preset;
        let volume = self.config.volume_percent;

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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.set_equalizer_preset(preset, cx);
                })),
            );
        }

        let mut vol_row = row().gap_2().flex_wrap().child(
            chip_button(palette, "vol-down", "-5%".to_owned(), false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.set_volume_percent(this.config.volume_percent.saturating_sub(5), cx);
                },
            )),
        );
        for &preset in VOLUME_PRESETS {
            vol_row = vol_row.child(
                chip_button(
                    palette,
                    ("vol", u64::from(preset)),
                    format!("{preset}%"),
                    volume == preset,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.set_volume_percent(preset, cx);
                })),
            );
        }
        vol_row = vol_row.child(
            chip_button(palette, "vol-up", "+5%".to_owned(), false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.set_volume_percent(
                        this.config.volume_percent.saturating_add(5).min(100),
                        cx,
                    );
                },
            )),
        );

        column()
            .gap_4()
            .pb_4()
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(
                        row()
                            .justify_between()
                            .child(section_heading(palette, "Sleep Timer"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.muted)
                                    .child(sleep_status),
                            ),
                    )
                    .child(sleep_row),
            ))
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Sound"))
                    .child(
                        column()
                            .gap_2()
                            .child(
                                row()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(palette.text)
                                            .child("Equalizer Preset"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.accent)
                                            .child(eq.label()),
                                    ),
                            )
                            .child(eq_row),
                    )
                    .child(
                        column()
                            .gap_2()
                            .child(
                                row()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(palette.text)
                                            .child("Playback Volume"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.accent)
                                            .child(format!("{volume}%")),
                                    ),
                            )
                            .child(vol_row),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child("Sound changes restart the active stream immediately."),
                    ),
            ))
    }

    fn settings_appearance_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let glass_on = self.config.window_glass;
        let bar_hidden = self.config.hide_titlebar;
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.set_appearance_mode(mode, window, cx);
                })),
            );
        }

        column()
            .gap_4()
            .pb_4()
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Color Appearance"))
                    .child(
                        row()
                            .justify_between()
                            .gap_3()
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
                                            .child("Theme"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child("Follow system appearance or force Light or Dark mode."),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.accent)
                                    .child(current_mode.label()),
                            ),
                    )
                    .child(mode_row),
            ))
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Window Style"))
                    .child(
                        row()
                            .justify_between()
                            .gap_3()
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
                                            .child("Liquid Glass / Acrylic"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child("Frosted translucent window backdrop with desktop vibrancy."),
                                    ),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "settings-glass-toggle",
                                    if glass_on { "On" } else { "Off" }.to_owned(),
                                    glass_on,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.toggle_window_glass(window, cx);
                                })),
                            ),
                    )
                    .child(
                        row()
                            .justify_between()
                            .gap_3()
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
                                            .child("Borderless Window (No Bar)"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child("Hides the macOS traffic-light bar; drag the ShoutKit header to move."),
                                    ),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "settings-titlebar-toggle",
                                    if bar_hidden { "Hidden" } else { "Shown" }.to_owned(),
                                    bar_hidden,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.toggle_hide_titlebar(window, cx);
                                })),
                            ),
                    ),
            ))
    }

    fn settings_diagnostics_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let data_dir = self
            .store
            .config_dir()
            .map_or_else(|| "Unavailable".to_owned(), |p| p.display().to_string());
        let log_path =
            log_file_path().map_or_else(|| "stderr only".to_owned(), |p| p.display().to_string());
        let last_error = self.last_error.clone().unwrap_or_else(|| "None".to_owned());

        column()
            .gap_4()
            .pb_4()
            .child(card(
                palette,
                column()
                    .gap_2()
                    .child(section_heading(palette, "System Snapshot"))
                    .child(key_value_row(palette, "Version", version_label()))
                    .child(key_value_row(
                        palette,
                        "Playback State",
                        self.playback_state_label().to_owned(),
                    ))
                    .child(key_value_row(palette, "Last Error", last_error))
                    .child(key_value_row(palette, "Data Folder", data_dir))
                    .child(key_value_row(palette, "Log File", log_path))
                    .child(
                        div()
                            .pt_1()
                            .text_xs()
                            .text_color(palette.muted)
                            .child("Exported reports automatically redact stream credentials, query tokens, and Authorization headers."),
                    ),
            ))
            .child(card(
                palette,
                column()
                    .gap_3()
                    .child(section_heading(palette, "Support Tools"))
                    .child(
                        row()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                icon_chip_button(
                                    palette,
                                    "diag-reveal-data",
                                    "Reveal Data Folder".to_owned(),
                                    Icon::FolderOpen,
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.reveal_data_folder(cx);
                                })),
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
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.reveal_log_file(cx);
                                })),
                            )
                            .child(
                                icon_chip_button(
                                    palette,
                                    "diag-copy",
                                    "Copy Diagnostics".to_owned(),
                                    Icon::Copy,
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.copy_diagnostics(cx);
                                })),
                            )
                            .child(
                                icon_chip_button(
                                    palette,
                                    "diag-export",
                                    "Export Diagnostics…".to_owned(),
                                    Icon::Download,
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.export_diagnostics_dialog(window, cx);
                                })),
                            ),
                    ),
            ))
    }

    fn settings_about_pane(&self, cx: &Context<Self>) -> Div {
        let palette = self.palette();
        let include_pre = self.config.include_prereleases;
        let busy = matches!(
            self.update_state,
            UpdateCheckState::Checking
                | UpdateCheckState::Downloading { .. }
                | UpdateCheckState::Installing { .. }
        );

        let update_status: Div = match &self.update_state {
            UpdateCheckState::Idle => {
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(if include_pre {
                        "Check GitHub Releases for stable, pre-release, and nightly preview builds."
                    } else {
                        "Check GitHub Releases for newer stable ShoutKit versions."
                    })
            }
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
                        .child("Checking GitHub Releases…"),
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
                            this.focus.focus(window, cx);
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
                    .is_some_and(updater::can_install_in_place);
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
                            this.focus.focus(window, cx);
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
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.open_url(&release_url);
                        })),
                    );
                }
                #[cfg(target_os = "macos")]
                let needs_bundle_hint = !can_install && !login_item::is_running_from_app_bundle();
                #[cfg(not(target_os = "macos"))]
                let needs_bundle_hint = false;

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
                if needs_bundle_hint {
                    details = details.child(div().text_xs().text_color(palette.muted).child(
                        "In-app install requires running from an installed ShoutKit.app bundle.",
                    ));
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
                        this.focus.focus(window, cx);
                        this.check_for_updates(cx);
                    })),
                ),
        };

        column()
            .gap_4()
            .pb_4()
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
                                .when(busy, |b| b.opacity(0.6).cursor_default())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.check_for_updates(cx);
                                })),
                            ),
                    )
                    .child(update_status)
                    .child(
                        row()
                            .justify_between()
                            .gap_3()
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
                                            .child("Include Pre-releases / Nightly"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child("Offer nightly preview builds plus alpha, beta, and release-candidate tags when checking for updates."),
                                    ),
                            )
                            .child(
                                chip_button(
                                    palette,
                                    "settings-prerelease-toggle",
                                    if include_pre { "On" } else { "Off" }.to_owned(),
                                    include_pre,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.toggle_include_prereleases(cx);
                                })),
                            ),
                    ),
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
                        .on_click(cx.listener(|_, _, _, cx| cx.open_url(REPOSITORY_URL))),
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
                        .on_click(cx.listener(|_, _, _, cx| cx.open_url(ISSUES_URL))),
                    )
                    .child(
                        link_row(
                            palette,
                            "about-radiobrowser",
                            "Radio-Browser",
                            RADIO_BROWSER_URL,
                            Icon::Globe,
                            Icon::ExternalLink,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.open_url(RADIO_BROWSER_URL))),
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
                        .on_click(cx.listener(|_, _, _, cx| cx.open_url(SPONSORS_URL))),
                    )
                    .child(
                        div()
                            .pt_1()
                            .text_xs()
                            .text_color(palette.muted)
                            .child("ShoutKit's code name is Holmdel, after the Bell Labs site in Holmdel, New Jersey where the cosmic microwave background was discovered. Station discovery is powered by Radio-Browser, a free, community-run directory."),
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
                    this.focus.focus(window, cx);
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
            .pb_4()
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
                                        this.focus.focus(window, cx);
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
                            .child("Key runtime crates and bundled assets shipped in ShoutKit GPUI. Full dependency metadata is tracked in Cargo.toml and Cargo.lock."),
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
                    .overflow_y_scroll()
                    .track_scroll(&self.license_scroll)
                    .pr_1()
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
        assert!(view_items.contains(&"Toggle Liquid Glass"));
        assert!(view_items.contains(&"Toggle Window Bar"));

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
        assert!(!is_safe_release_url("http://example.test/release"));
        assert!(!is_safe_release_url("javascript:alert(1)"));
        assert!(!is_safe_release_url("file:///tmp/evil"));
    }
}
