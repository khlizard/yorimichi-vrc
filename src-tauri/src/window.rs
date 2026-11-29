//! Creating the app's windows (main and settings).
//!
//! - A window is created hidden and shown once its page has loaded, so it never flashes white.
//!   The background is the page's own colour (styles.css), for resizing and reloads.
//! - The page cannot leave the app: other http(s) pages open in the default browser, anything
//!   else is refused. New windows and downloads are refused too.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::webview::{NewWindowResponse, PageLoadEvent, Url};
use tauri::window::Color;
use tauri::{AppHandle, Manager, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

use crate::app::{native_theme, AppState};

/// Shows the window even if the page never reports that it finished loading.
const REVEAL_FALLBACK: Duration = Duration::from_secs(3);

/// `--bg` in styles.css for each theme.
const LIGHT_BG: Color = Color(0xff, 0xff, 0xff, 0xff);
const DARK_BG: Color = Color(0x16, 0x17, 0x1a, 0xff);

pub struct Spec<'a> {
    pub label: &'a str,
    /// Page under the app's own origin, e.g. `index.html?window=settings`.
    pub url: &'a str,
    pub title: &'a str,
    pub size: (f64, f64),
    pub min_size: Option<(f64, f64)>,
    /// Show the window when its page has loaded (false: stay hidden, e.g. a `--tray` start).
    pub show: bool,
}

pub fn create(app: &AppHandle, spec: Spec) -> tauri::Result<WebviewWindow> {
    let theme = native_theme(crate::app::lock(&app.state::<AppState>().settings).theme);
    // Only the first load shows the window: a reload in development must not bring back a
    // window the user hid.
    let shown = Arc::new(AtomicBool::new(!spec.show));
    let on_load = shown.clone();
    let nav_app = app.clone();
    let new_window_app = app.clone();
    let mut builder = WebviewWindowBuilder::new(app, spec.label, WebviewUrl::App(spec.url.into()))
        .title(spec.title)
        .theme(theme)
        .inner_size(spec.size.0, spec.size.1)
        .center()
        .visible(false)
        .on_page_load(move |w, payload| {
            if payload.event() == PageLoadEvent::Finished {
                reveal(&w, &on_load);
            }
        })
        .on_navigation(move |url| {
            if is_app_url(url) {
                return true;
            }
            open_external(&nav_app, url);
            false
        })
        .on_new_window(move |url, _| {
            open_external(&new_window_app, &url);
            NewWindowResponse::Deny
        })
        .on_download(|_, _| false);
    if let Some((w, h)) = spec.min_size {
        builder = builder.min_inner_size(w, h);
    }
    let w = builder.build()?;
    // With the "auto" theme the colour is only known once the window exists.
    let dark = w.theme().map(|t| t == Theme::Dark).unwrap_or(false);
    let _ = w.set_background_color(Some(if dark { DARK_BG } else { LIGHT_BG }));
    if spec.show {
        let fallback = w.clone();
        std::thread::spawn(move || {
            std::thread::sleep(REVEAL_FALLBACK);
            reveal(&fallback, &shown);
        });
    }
    Ok(w)
}

fn reveal(w: &WebviewWindow, shown: &AtomicBool) {
    if shown.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = w.show();
    let _ = w.set_focus();
}

/// The app's own pages: `http://tauri.localhost` when built, the Vite server in development.
fn is_app_url(url: &Url) -> bool {
    match url.scheme() {
        "tauri" | "about" => true,
        "http" | "https" => match url.host_str() {
            Some("tauri.localhost") => url.port().is_none(),
            Some("localhost") => cfg!(debug_assertions) && url.port() == Some(1420),
            _ => false,
        },
        _ => false,
    }
}

/// Opens an http(s) link in the default browser; other kinds are not opened.
fn open_external(app: &AppHandle, url: &Url) {
    if matches!(url.scheme(), "http" | "https") {
        let _ = app.opener().open_url(url.as_str(), None::<&str>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_url(s: &str) -> bool {
        is_app_url(&Url::parse(s).unwrap())
    }

    #[test]
    fn only_the_apps_own_pages_stay_in_the_window() {
        assert!(app_url("http://tauri.localhost/index.html?window=settings"));
        assert!(app_url("https://tauri.localhost/"));
        assert!(app_url("about:blank"));
        assert!(!app_url("http://tauri.localhost:8080/"));
        assert!(!app_url("https://vrchat.com/home/user/usr_00000000-0000-0000-0000-000000000000"));
        assert!(!app_url("http://tauri.localhost.example.com/"));
        assert!(!app_url("file:///C:/Windows/win.ini"));
        assert!(!app_url("javascript:alert(1)"));
        // The Vite server counts only in a debug build (tests are one).
        assert!(app_url("http://localhost:1420/"));
        assert!(!app_url("http://localhost:1421/"));
    }
}
