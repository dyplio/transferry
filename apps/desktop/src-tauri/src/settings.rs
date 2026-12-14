use std::fs;
use std::io::ErrorKind;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use tauri::Wry;
#[cfg(target_os = "macos")]
use tauri::menu::{Menu, MenuItem, MenuItemKind, PredefinedMenuItem};
use tauri::{AppHandle, Emitter, Manager, State, Theme, WebviewUrl, WebviewWindowBuilder};
use transferry_sftp::SftpConfig;
use transferry_transfer::Limits;

use crate::activity::{Event, Level};
use crate::error::CommandError;
use crate::servers::{config_file, file_error, write_atomically};

const FILE_NAME: &str = "settings.json";
const FILE_VERSION: u32 = 1;
const WINDOW_LABEL: &str = "settings";
#[cfg(target_os = "macos")]
pub const MENU_ID: &str = "settings";
const MAX_CONCURRENT_TRANSFERS: usize = 10;
const MAX_KEEP_ALIVE_SECONDS: u64 = 3600;
/// 10 GB/s, far beyond any connection; only keeps the bytes per second from overflowing.
const MAX_LIMIT_KILOBYTES: u64 = 10_000_000;

/// App-wide settings, kept in `settings.json` next to `servers.json`; see ADR 0005.
/// Layout state such as pane sizes stays in the webview's `localStorage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub theme: ThemeChoice,
    /// Transfers that run at the same time on one connection. Most servers are happy with a few; more mainly
    /// helps with many small files. Applies to connections opened afterwards.
    pub concurrent_transfers: usize,
    /// Where downloads go while the local side is hidden; `None` is the system's Downloads folder.
    pub download_folder: Option<PathBuf>,
    /// Seconds between keep-alive messages on an idle connection, 0 for none. Applies when connecting.
    pub keep_alive_seconds: u64,
    /// Kilobytes (1000 bytes) per second for all downloads together, 0 for no limit. Applies at once.
    pub download_limit: u64,
    /// Like `download_limit`, for uploads.
    pub upload_limit: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            concurrent_transfers: 3,
            download_folder: None,
            keep_alive_seconds: SftpConfig::DEFAULT_KEEPALIVE.as_secs(),
            download_limit: 0,
            upload_limit: 0,
        }
    }
}

impl Settings {
    /// Brings values a hand-edited file or an older frontend could hold back into range.
    fn normalized(mut self) -> Self {
        self.concurrent_transfers = self.concurrent_transfers.clamp(1, MAX_CONCURRENT_TRANSFERS);
        self.keep_alive_seconds = self.keep_alive_seconds.min(MAX_KEEP_ALIVE_SECONDS);
        self.download_folder = self.download_folder.filter(|folder| !folder.as_os_str().is_empty());
        self.download_limit = self.download_limit.min(MAX_LIMIT_KILOBYTES);
        self.upload_limit = self.upload_limit.min(MAX_LIMIT_KILOBYTES);
        self
    }

    fn apply_limits(&self, limits: &Limits) {
        let bytes_per_second = |kilobytes: u64| NonZeroU64::new(kilobytes * 1000);
        limits.download.set(bytes_per_second(self.download_limit));
        limits.upload.set(bytes_per_second(self.upload_limit));
    }

    pub fn keep_alive(&self) -> Option<Duration> {
        (self.keep_alive_seconds > 0).then(|| Duration::from_secs(self.keep_alive_seconds))
    }

    fn native_theme(&self) -> Option<Theme> {
        match self.theme {
            ThemeChoice::System => None,
            ThemeChoice::Light => Some(Theme::Light),
            ThemeChoice::Dark => Some(Theme::Dark),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SettingsFile {
    version: u32,
    #[serde(flatten)]
    settings: Settings,
}

pub struct SettingsStore {
    path: Result<PathBuf, CommandError>,
    current: RwLock<Settings>,
    /// Shared by the transfer queues of all connections, so the limits hold for all of them together.
    limits: Limits,
    /// Set when the file could not be read; saving would overwrite what a newer version wrote.
    unwritable: Option<String>,
}

impl SettingsStore {
    /// Falls back to the defaults when the file is missing or unreadable, and says why in the activity log.
    pub fn load(app: &AppHandle) -> Self {
        let path = config_file(app, FILE_NAME);
        let read = match &path {
            Ok(path) => read_settings(path),
            Err(error) => Err(ReadError::Other(error.clone())),
        };
        let (settings, unwritable) = match read {
            Ok(settings) => (settings, None),
            Err(ReadError::Newer(message)) => (Settings::default(), Some(message)),
            Err(ReadError::Other(error)) => {
                Event::new(Level::Warning, "Could not read the settings, using the defaults")
                    .detail(error.message())
                    .record(app);
                (Settings::default(), None)
            }
        };
        app.set_theme(settings.native_theme());
        let limits = Limits::default();
        settings.apply_limits(&limits);
        Self {
            path,
            current: RwLock::new(settings),
            limits,
            unwritable,
        }
    }

    pub fn get(&self) -> Settings {
        self.current
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn limits(&self) -> Limits {
        self.limits.clone()
    }
}

#[tauri::command]
pub fn get_settings(store: State<'_, SettingsStore>) -> Settings {
    store.get()
}

/// Saves the whole set, applies the theme and tells every window.
#[tauri::command]
pub async fn update_settings(
    settings: Settings,
    app: AppHandle,
    store: State<'_, SettingsStore>,
) -> Result<Settings, CommandError> {
    if let Some(reason) = &store.unwritable {
        return Err(CommandError::other(reason.clone()));
    }
    let settings = settings.normalized();
    let path = store.path.clone()?;
    let file = SettingsFile {
        version: FILE_VERSION,
        settings: settings.clone(),
    };
    tauri::async_runtime::spawn_blocking(move || {
        let text = serde_json::to_string_pretty(&file).map_err(|error| file_error(&path, error))?;
        write_atomically(&path, &text)
    })
    .await
    .map_err(|error| CommandError::other(error.to_string()))??;

    *store.current.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = settings.clone();
    app.set_theme(settings.native_theme());
    settings.apply_limits(&store.limits);
    // Fails only while the app is closing, when nobody is listening anymore.
    let _ = app.emit("settings-changed", &settings);
    Ok(settings)
}

/// Brings the settings window to the front, opening it first if needed.
#[tauri::command]
pub async fn open_settings(app: AppHandle) -> Result<(), CommandError> {
    open_settings_window(&app).map_err(|error| CommandError::other(format!("could not open the settings: {error}")))
}

pub fn open_settings_window(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        window.unminimize()?;
        return window.set_focus();
    }
    // The page sizes the window to the tab it shows.
    let builder = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App("index.html".into()))
        .title("Settings")
        .inner_size(640.0, 420.0)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .center();
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(16.0, 21.0));
    builder.build()?;
    Ok(())
}

/// The default macOS menu with "Settings…" (⌘,) in the app menu, where Mac users look for it.
#[cfg(target_os = "macos")]
pub fn app_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() {
        // After "About Transferry" and its separator.
        app_menu.insert_items(
            &[
                &MenuItem::with_id(app, MENU_ID, "Settings…", true, Some("CmdOrCtrl+,"))?,
                &PredefinedMenuItem::separator(app)?,
            ],
            2,
        )?;
    }
    Ok(menu)
}

enum ReadError {
    /// Written by a newer version of Transferry.
    Newer(String),
    Other(CommandError),
}

fn read_settings(path: &Path) -> Result<Settings, ReadError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Settings::default()),
        Err(error) => return Err(ReadError::Other(file_error(path, error))),
    };
    let file: SettingsFile = serde_json::from_str(&text).map_err(|error| ReadError::Other(file_error(path, error)))?;
    if file.version > FILE_VERSION {
        return Err(ReadError::Newer(format!(
            "{} was written by a newer version of Transferry",
            path.display()
        )));
    }
    Ok(file.settings.normalized())
}

#[cfg(test)]
mod tests {
    use super::*;
    use transferry_transfer::RateLimit;

    fn scratch_file(name: &str, content: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("transferry-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        if let Some(content) = content {
            fs::write(&path, content).unwrap();
        }
        path
    }

    #[test]
    fn missing_file_means_defaults() {
        let path = scratch_file("missing", None);
        assert_eq!(read_settings(&path).ok(), Some(Settings::default()));
    }

    #[test]
    fn missing_keys_keep_their_defaults() {
        let path = scratch_file(
            "partial",
            Some(r#"{"version": 1, "theme": "dark", "somethingNewer": true}"#),
        );
        let settings = read_settings(&path).ok().unwrap();
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.concurrent_transfers, 3);
        assert_eq!(settings.keep_alive_seconds, 30);
    }

    #[test]
    fn values_out_of_range_are_clamped() {
        let path = scratch_file(
            "range",
            Some(r#"{"version": 1, "concurrentTransfers": 0, "keepAliveSeconds": 99999, "downloadFolder": ""}"#),
        );
        let settings = read_settings(&path).ok().unwrap();
        assert_eq!(settings.concurrent_transfers, 1);
        assert_eq!(settings.keep_alive_seconds, MAX_KEEP_ALIVE_SECONDS);
        assert_eq!(settings.download_folder, None);
        assert_eq!(settings.keep_alive(), Some(Duration::from_secs(MAX_KEEP_ALIVE_SECONDS)));
    }

    #[test]
    fn zero_keep_alive_turns_it_off() {
        let settings = Settings {
            keep_alive_seconds: 0,
            ..Settings::default()
        };
        assert_eq!(settings.keep_alive(), None);
    }

    #[test]
    fn limits_are_kilobytes_per_second_and_zero_is_none() {
        let settings = Settings {
            download_limit: 500,
            upload_limit: 0,
            ..Settings::default()
        };
        let limits = Limits {
            download: RateLimit::default(),
            upload: RateLimit::new(NonZeroU64::new(1)),
        };
        settings.apply_limits(&limits);
        assert_eq!(limits.download.bytes_per_second(), NonZeroU64::new(500_000));
        assert_eq!(limits.upload.bytes_per_second(), None);
    }

    #[test]
    fn refuses_a_file_from_a_newer_version() {
        let path = scratch_file("newer", Some(r#"{"version": 99}"#));
        assert!(matches!(read_settings(&path), Err(ReadError::Newer(_))));
    }

    #[test]
    fn round_trips_through_the_file_format() {
        let settings = Settings {
            theme: ThemeChoice::Light,
            concurrent_transfers: 5,
            download_folder: Some(PathBuf::from("/tmp/somewhere")),
            keep_alive_seconds: 0,
            download_limit: 500,
            upload_limit: 0,
        };
        let path = scratch_file("round-trip", None);
        let file = SettingsFile {
            version: FILE_VERSION,
            settings: settings.clone(),
        };
        write_atomically(&path, &serde_json::to_string_pretty(&file).unwrap()).unwrap();
        assert_eq!(read_settings(&path).ok(), Some(settings));
    }
}
