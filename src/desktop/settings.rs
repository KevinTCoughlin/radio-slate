use gpui::{Context, Div, FontWeight, Menu, MenuItem, SystemMenuType, div, prelude::*, px, rgb};
use gpui_kit_assets::IconName as Icon;
use radio_slate::core::playback::EqualizerPreset;

use super::{
    Desktop, NextStation, OpenAbout, OpenLicenses, OpenRadioBrowser, OpenSettings, OpenSourceCode,
    PreviousStation, QuitApp, ReportIssue, ShowDiscover, ShowLibrary, ShowRecent, SupportShoutKit,
    TogglePlayback,
    view::{ACTIVE_BG, BACK, HOVER, MINT, MUTED, PANEL, TEXT, button, column, icon, row},
};

pub(crate) const REPOSITORY_URL: &str = "https://github.com/KevinTCoughlin/radio-slate";
pub(crate) const ISSUES_URL: &str = "https://github.com/KevinTCoughlin/radio-slate/issues";
pub(crate) const SPONSORS_URL: &str = "https://github.com/sponsors/KevinTCoughlin";
pub(crate) const RADIO_BROWSER_URL: &str = "https://www.radio-browser.info";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsView {
    Main,
    Licenses,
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
        version: "1.0",
        license: "Apache-2.0",
        purpose: "Input controls, icons, theme management, and root window wrapper.",
    },
    CreditEntry {
        name: "gpui-kit-assets",
        version: "1.0",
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
        name: "mpv / ffplay (external subprocesses)",
        version: "System",
        license: "GPL-2.0+ / LGPL-2.1+",
        purpose: "Invoked externally from the user's system when available; not statically linked.",
    },
];

const SLEEP_PRESETS: &[(u64, &str)] = &[
    (0, "Off"),
    (15, "15 min"),
    (30, "30 min"),
    (60, "60 min"),
    (90, "90 min"),
];

const VOLUME_PRESETS: &[u8] = &[25, 50, 70, 85, 100];

const EQUALIZER_PRESETS: &[EqualizerPreset] = &[
    EqualizerPreset::Normal,
    EqualizerPreset::BassBoost,
    EqualizerPreset::Vocal,
    EqualizerPreset::Treble,
];

/// Application menu bar shared with macOS native menus and desktop shortcuts.
pub(crate) fn app_menus() -> Vec<Menu> {
    vec![
        Menu::new("ShoutKit").items([
            MenuItem::action("About ShoutKit", OpenAbout),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::action("Open Source Licenses…", OpenLicenses),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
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
            MenuItem::action("Settings", OpenSettings),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Source Code", OpenSourceCode),
            MenuItem::action("Report an Issue", ReportIssue),
            MenuItem::action("Radio-Browser", OpenRadioBrowser),
            MenuItem::action("Support ShoutKit", SupportShoutKit),
            MenuItem::separator(),
            MenuItem::action("Open Source Licenses…", OpenLicenses),
        ]),
    ]
}

fn section_heading(title: &str) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MINT))
        .child(title.to_uppercase())
}

fn card(content: Div) -> Div {
    content
        .w_full()
        .p_4()
        .rounded_xl()
        .bg(rgb(PANEL))
        .flex()
        .flex_col()
        .gap_3()
}

fn chip_button(id: impl Into<gpui::ElementId>, label: String, active: bool) -> gpui::Stateful<Div> {
    button(id, &label)
        .h(px(30.))
        .px_3()
        .bg(rgb(if active { ACTIVE_BG } else { BACK }))
        .hover(|s| s.bg(rgb(HOVER)))
        .text_xs()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(rgb(if active { MINT } else { TEXT }))
        .child(label)
}

fn link_row(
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
        .bg(rgb(BACK))
        .hover(|s| s.bg(rgb(HOVER)))
        .justify_between()
        .cursor_pointer()
        .gap_3()
        .child(
            row()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(div().text_color(rgb(MINT)).child(icon(leading, 16.)))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(TEXT))
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(subtitle),
                        ),
                ),
        )
        .child(div().text_color(rgb(MUTED)).child(icon(trailing, 15.)))
}

pub(crate) fn version_label() -> String {
    format!(
        "{} ({} · {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

impl Desktop {
    pub(super) fn settings_panel(&self, cx: &Context<Self>) -> Div {
        match self.settings_view {
            SettingsView::Main => self.settings_main(cx),
            SettingsView::Licenses => self.licenses_panel(cx),
        }
    }

    fn settings_main(&self, cx: &Context<Self>) -> Div {
        let sleep_status = match self.sleep_remaining_secs {
            Some(secs) => format!("Active · {:02}:{:02} remaining", secs / 60, secs % 60),
            None => "Off".to_owned(),
        };
        let eq = self.config.equalizer_preset;
        let volume = self.config.volume_percent;
        let art_on = self.config.fetch_album_artwork;
        let data_dir = self
            .store
            .config_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Local config folder".to_owned());

        let mut sleep_row = row().gap_2().flex_wrap();
        for &(minutes, label) in SLEEP_PRESETS {
            let active = self.sleep_minutes == minutes
                && (minutes == 0 || self.sleep_remaining_secs.is_some());
            sleep_row = sleep_row.child(
                chip_button(("settings-sleep", minutes), label.to_owned(), active).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.set_sleep_timer_minutes(minutes, cx);
                    }),
                ),
            );
        }

        let mut eq_row = row().gap_2().flex_wrap();
        for (idx, &preset) in EQUALIZER_PRESETS.iter().enumerate() {
            let active = eq == preset;
            eq_row = eq_row.child(
                chip_button(("settings-eq", idx), preset.label().to_owned(), active).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.set_equalizer_preset(preset, cx);
                    }),
                ),
            );
        }

        let mut vol_row = row().gap_2().flex_wrap().child(
            chip_button("vol-down", "-5%".to_owned(), false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.set_volume_percent(this.config.volume_percent.saturating_sub(5), cx);
                },
            )),
        );
        for &preset in VOLUME_PRESETS {
            vol_row = vol_row.child(
                chip_button(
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
        vol_row = vol_row.child(chip_button("vol-up", "+5%".to_owned(), false).on_click(
            cx.listener(|this, _, window, cx| {
                this.focus.focus(window, cx);
                this.set_volume_percent(this.config.volume_percent.saturating_add(5).min(100), cx);
            }),
        ));

        let body = column()
            .gap_4()
            .pb_4()
            .child(card(
                column()
                    .gap_3()
                    .child(
                        row()
                            .justify_between()
                            .child(section_heading("Sleep Timer"))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(sleep_status)),
                    )
                    .child(sleep_row),
            ))
            .child(card(
                column()
                    .gap_3()
                    .child(section_heading("Sound"))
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
                                            .child("Equalizer Preset"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MINT))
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
                                            .child("Playback Volume"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MINT))
                                            .child(format!("{volume}%")),
                                    ),
                            )
                            .child(vol_row),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Sound changes restart the active stream immediately."),
                    ),
            ))
            .child(card(
                column()
                    .gap_3()
                    .child(section_heading("Privacy"))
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
                                            .child("Fetch Album Artwork"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child("Queries Apple iTunes Search with artist and song title; disable to show station artwork only."),
                                    ),
                            )
                            .child(
                                chip_button(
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
                                            .child("Local History"),
                                    )
                                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                        "{} recent stations · {} heard tracks stored locally only",
                                        self.app_state.recent_stations.len(),
                                        self.app_state.heard_tracks.len()
                                    ))),
                            )
                            .child(
                                chip_button("settings-clear-history", "Clear All".to_owned(), false)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus.focus(window, cx);
                                        this.clear_all_history(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("ShoutKit has no analytics, no ads, and no accounts."),
                    ),
            ))
            .child(card(
                column()
                    .gap_3()
                    .child(section_heading("Library & Backup"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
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
                                chip_button("export-m3u", "Copy M3U Playlist".to_owned(), false)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus.focus(window, cx);
                                        this.copy_library_m3u(cx);
                                    })),
                            )
                            .child(
                                chip_button("export-json", "Copy JSON Backup".to_owned(), false)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus.focus(window, cx);
                                        this.copy_library_json(cx);
                                    })),
                            )
                            .child(
                                chip_button("copy-data-dir", "Copy Data Path".to_owned(), false)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus.focus(window, cx);
                                        this.copy_data_folder(cx);
                                    })),
                            ),
                    ),
            ))
            .child(card(
                column()
                    .gap_2()
                    .child(
                        row()
                            .justify_between()
                            .child(section_heading("About"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(format!("Version {}", version_label())),
                            ),
                    )
                    .child(
                        link_row(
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
                            .text_color(rgb(MUTED))
                            .child("ShoutKit's code name is Holmdel, after the Bell Labs site in Holmdel, New Jersey where the cosmic microwave background was discovered. Station discovery is powered by Radio-Browser, a free, community-run directory."),
                    ),
            ));

        column()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                row()
                    .px_2()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("Settings"),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(
                        if cfg!(target_os = "macos") {
                            "Shortcut: ⌘,"
                        } else {
                            "Shortcut: Ctrl+,"
                        },
                    )),
            )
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

    fn licenses_panel(&self, cx: &Context<Self>) -> Div {
        let selected = BUNDLED_LICENSES
            .get(self.selected_license)
            .unwrap_or(&BUNDLED_LICENSES[0]);

        let mut license_chips = row().gap_2().flex_wrap();
        for (idx, license) in BUNDLED_LICENSES.iter().enumerate() {
            license_chips = license_chips.child(
                chip_button(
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
                    .bg(rgb(BACK))
                    .gap_1()
                    .child(
                        row()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!("{}  ·  {}", entry.name, entry.version)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(MINT))
                                    .child(entry.license),
                            ),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(entry.purpose)),
            );
        }

        let body = column()
            .gap_4()
            .pb_4()
            .child(card(
                column()
                    .gap_3()
                    .child(
                        row()
                            .justify_between()
                            .child(section_heading("Bundled License Texts"))
                            .child(
                                chip_button("copy-license", "Copy Text".to_owned(), false)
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
                            .text_color(rgb(MUTED))
                            .child(selected.summary),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(BACK))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(selected.text),
                    ),
            ))
            .child(card(
                column()
                    .gap_3()
                    .child(section_heading("Dependencies & Attributions"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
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
                            button("licenses-back", "Back to Settings")
                                .h(px(32.))
                                .px_3()
                                .bg(rgb(PANEL))
                                .hover(|s| s.bg(rgb(HOVER)))
                                .gap_2()
                                .text_sm()
                                .text_color(rgb(MINT))
                                .child(icon(Icon::ArrowLeft, 15.))
                                .child("Settings")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_settings(SettingsView::Main, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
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

    #[test]
    fn app_menus_include_shoutkit_settings_and_licenses() {
        let menus = app_menus();
        let names: Vec<_> = menus.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(names, ["ShoutKit", "Playback", "View", "Help"]);

        let app_items: Vec<_> = menus[0]
            .items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect();
        assert!(app_items.contains(&"About ShoutKit"));
        assert!(app_items.contains(&"Settings…"));
        assert!(app_items.contains(&"Open Source Licenses…"));
        assert!(app_items.contains(&"Quit ShoutKit"));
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
}
