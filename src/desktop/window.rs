//! Starting the app, its window and its menu commands.

use std::path::PathBuf;

use anyhow::Result;
use gpui::{
    App, Bounds, Context, Entity, Global, KeyBinding, Task, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, prelude::*, px, size,
};
use gpui_component::Root;
use radio_slate::{
    config::{AppConfig, FileStore},
    domain::Station,
};

use super::{
    CheckForUpdates, CloseWindow, Desktop, ExportDiagnostics, HideApp, HideOtherApps,
    MinimizeWindow, NextStation, OpenAbout, OpenLicenses, OpenRadioBrowser, OpenSettings,
    OpenSourceCode, PreviousStation, QuitApp, ReportIssue, RevealLogFile, ShowAllApps,
    ShowDiscover, ShowLibrary, ShowNowPlaying, ShowRecent, SupportShoutKit, Tab, ToggleGlass,
    TogglePlayback, ToggleSaved, ToggleTitlebar, ZoomWindow,
    appearance::{apply_theme, resolve_is_dark, window_appearance_override},
    library::reload_library_or_fallback,
    settings::{
        ISSUES_URL, RADIO_BROWSER_URL, REPOSITORY_URL, SPONSORS_URL, SettingsView, app_menus,
    },
    view,
};

#[derive(Clone)]
pub(super) struct DesktopWindow(WeakEntity<Desktop>);

impl Global for DesktopWindow {}

#[derive(Clone)]
pub(super) struct AppLaunchContext {
    pub(super) path: PathBuf,
    pub(super) featured: Vec<Station>,
}

impl Global for AppLaunchContext {}

pub(crate) fn run(
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    on_open: impl FnOnce(Entity<Desktop>, &mut Window, &mut App) + 'static,
) {
    let quit_on_close = !cfg!(target_os = "macos");
    run_with_close_policy(path, library, featured, quit_on_close, on_open);
}

pub(crate) fn run_with_close_policy(
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    quit_on_close: bool,
    on_open: impl FnOnce(Entity<Desktop>, &mut Window, &mut App) + 'static,
) {
    let app = gpui_platform::application().with_assets(view::Icons);
    app.on_reopen(|cx| {
        reopen_main_window_if_needed(cx);
    });
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        let store = FileStore::from_env();
        let (initial_config, config_warning) = store.load_config_with_warning();
        cx.set_window_appearance(window_appearance_override(initial_config.appearance));
        let initial_dark = resolve_is_dark(initial_config.appearance, cx.window_appearance());
        apply_theme(initial_dark, None, cx);
        cx.set_global(AppLaunchContext {
            path: path.clone(),
            featured: featured.clone(),
        });
        register_menu_actions(cx);
        cx.set_menus(app_menus());
        cx.on_window_closed(move |cx, _| {
            if quit_on_close && cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let opening = open_main_window(
            cx,
            path,
            library,
            featured,
            store,
            initial_config,
            config_warning,
            on_open,
        );
        cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                tracing::error!(error = %format!("{error:#}"), "could not open the ShoutKit window");
                std::process::exit(1);
            }
        })
        .detach();
        cx.activate(true);
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn open_main_window(
    cx: &mut App,
    path: PathBuf,
    library: Vec<Station>,
    featured: Vec<Station>,
    store: FileStore,
    initial_config: AppConfig,
    config_warning: Option<String>,
    on_open: impl FnOnce(Entity<Desktop>, &mut Window, &mut App) + 'static,
) -> Task<Result<gpui::WindowHandle<Root>>> {
    let bounds = Bounds::centered(None, size(px(1040.), px(688.)), cx);
    let window_background = if initial_config.window_glass {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Opaque
    };
    #[cfg(target_os = "linux")]
    let chrome = gpui_component::TitleBar::window_options();
    #[cfg(target_os = "macos")]
    let chrome = WindowOptions {
        titlebar: Some(gpui::TitlebarOptions {
            title: None,
            appears_transparent: true,
            traffic_light_position: Some(gpui::point(px(14.), px(14.))),
        }),
        window_background,
        ..WindowOptions::default()
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let chrome = WindowOptions {
        window_background,
        ..WindowOptions::default()
    };
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(720.), px(510.))),
            app_id: Some("shoutkit".into()),
            window_background,
            ..chrome
        },
        move |window, cx| {
            window.set_window_title("ShoutKit");
            let desktop = cx.new(|cx| {
                Desktop::new(
                    path,
                    library,
                    featured,
                    store,
                    initial_config,
                    config_warning,
                    window,
                    cx,
                )
            });
            cx.set_global(DesktopWindow(desktop.downgrade()));
            let closing = desktop.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                if hide_instead_of_close(&closing, cx) {
                    return false;
                }
                let _ = closing.update(cx, |this, cx| {
                    this.shutdown();
                    this.release_cached_images(cx);
                });
                true
            });
            on_open(desktop.clone(), window, cx);
            // Root would paint its own solid page under the glass. Desktop always
            // draws a backdrop, so nothing else is needed.
            cx.new(|cx| Root::new(desktop, window, cx).bg(gpui::transparent_black()))
        },
    )
}

/// A Mac app keeps playing when its window closes, and the Dock icon brings
/// the window back. Elsewhere closing the window quits.
pub(super) fn hide_instead_of_close(desktop: &WeakEntity<Desktop>, cx: &mut App) -> bool {
    let playing = cfg!(target_os = "macos")
        && desktop
            .read_with(cx, |this, _| this.player.active())
            .unwrap_or(false);
    if playing {
        cx.hide();
    }
    playing
}

pub(super) fn reopen_main_window_if_needed(cx: &mut App) {
    if let Some(window) = cx.windows().first().copied() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
        return;
    }
    ensure_window_and_update(cx, |_, _, _| {});
}

/// Run `f` on the open window once the current event is done with it.
///
/// A menu item or shortcut arrives while its window is being updated, and GPUI
/// refuses to update that window again from inside, without saying so.
pub(super) fn with_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = cx.windows().first().copied() {
            let _ = window.update(cx, |_, window, cx| f(window, cx));
        }
    });
}

pub(super) fn ensure_window_and_update(
    cx: &mut App,
    f: fn(&mut Desktop, &mut Window, &mut Context<Desktop>),
) {
    if cx.windows().is_empty() {
        let Some(launch) = cx.try_global::<AppLaunchContext>().cloned() else {
            return;
        };
        let library = reload_library_or_fallback(&launch.path, Vec::new());
        let store = FileStore::from_env();
        let (config, config_warning) = store.load_config_with_warning();
        let opening = open_main_window(
            cx,
            launch.path,
            library,
            launch.featured,
            store,
            config,
            config_warning,
            move |desktop, window, cx| {
                desktop.update(cx, |desktop, cx| f(desktop, window, cx));
            },
        );
        cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                tracing::error!(%error, "could not reopen ShoutKit window");
            }
        })
        .detach();
        cx.activate(true);
        return;
    }
    let Some(entity) = cx
        .try_global::<DesktopWindow>()
        .and_then(|global| global.0.upgrade())
    else {
        return;
    };
    with_window(cx, move |window, cx| {
        entity.update(cx, |desktop, cx| f(desktop, window, cx));
    });
}

pub(super) fn register_menu_actions(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-q", QuitApp, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOtherApps, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-d", ToggleSaved, None),
        KeyBinding::new("cmd-0", ShowNowPlaying, None),
        KeyBinding::new("cmd-1", ShowNowPlaying, None),
        KeyBinding::new("cmd-2", ShowDiscover, None),
        KeyBinding::new("cmd-3", ShowLibrary, None),
        KeyBinding::new("cmd-4", ShowRecent, None),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("ctrl-w", CloseWindow, None),
        KeyBinding::new("ctrl-d", ToggleSaved, None),
        KeyBinding::new("ctrl-0", ShowNowPlaying, None),
        KeyBinding::new("ctrl-1", ShowNowPlaying, None),
        KeyBinding::new("ctrl-2", ShowDiscover, None),
        KeyBinding::new("ctrl-3", ShowLibrary, None),
        KeyBinding::new("ctrl-4", ShowRecent, None),
    ]);

    cx.on_action(|_: &OpenSettings, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::General, window, cx);
        });
    });
    cx.on_action(|_: &OpenAbout, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::About, window, cx);
        });
    });
    cx.on_action(|_: &OpenLicenses, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::Licenses, window, cx);
        });
    });
    cx.on_action(|_: &CheckForUpdates, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::About, window, cx);
            desktop.check_for_updates(cx);
        });
    });
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
    cx.on_action(|_: &MinimizeWindow, cx| {
        with_window(cx, |window, _| window.minimize_window());
    });
    cx.on_action(|_: &ZoomWindow, cx| {
        with_window(cx, |window, _| window.zoom_window());
    });
    cx.on_action(|_: &CloseWindow, cx| {
        if let Some(desktop) = cx
            .try_global::<DesktopWindow>()
            .map(|global| global.0.clone())
            && hide_instead_of_close(&desktop, cx)
        {
            return;
        }
        with_window(cx, |window, _| window.remove_window());
    });
    cx.on_action(|_: &RevealLogFile, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.reveal_log_file(cx));
    });
    cx.on_action(|_: &ExportDiagnostics, cx| {
        cx.activate(true);
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.open_settings(SettingsView::Diagnostics, window, cx);
            desktop.export_diagnostics_dialog(window, cx);
        });
    });
    cx.on_action(|_: &ShowNowPlaying, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.switch(Tab::NowPlaying, window, cx);
        });
    });
    cx.on_action(|_: &ShowDiscover, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.switch(Tab::Discover, window, cx);
        });
    });
    cx.on_action(|_: &ShowRecent, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.switch(Tab::Recent, window, cx);
        });
    });
    cx.on_action(|_: &ShowLibrary, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.switch(Tab::Library, window, cx);
        });
    });
    cx.on_action(|_: &TogglePlayback, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.toggle(cx));
    });
    cx.on_action(|_: &PreviousStation, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.step(false, cx));
    });
    cx.on_action(|_: &NextStation, cx| {
        ensure_window_and_update(cx, |desktop, _, cx| desktop.step(true, cx));
    });
    cx.on_action(|_: &ToggleSaved, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| desktop.toggle_saved(window, cx));
    });
    cx.on_action(|_: &ToggleGlass, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.toggle_window_glass(window, cx);
        });
    });
    cx.on_action(|_: &ToggleTitlebar, cx| {
        ensure_window_and_update(cx, |desktop, window, cx| {
            desktop.toggle_hide_titlebar(window, cx);
        });
    });
    cx.on_action(|_: &OpenSourceCode, cx| cx.open_url(REPOSITORY_URL));
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(ISSUES_URL));
    cx.on_action(|_: &OpenRadioBrowser, cx| cx.open_url(RADIO_BROWSER_URL));
    cx.on_action(|_: &SupportShoutKit, cx| cx.open_url(SPONSORS_URL));
    cx.on_action(|_: &QuitApp, cx| {
        if let Some(entity) = cx
            .try_global::<DesktopWindow>()
            .and_then(|global| global.0.upgrade())
        {
            entity.update(cx, |desktop, _| desktop.shutdown());
        }
        cx.quit();
    });
}
