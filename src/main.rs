//! memoR entry point: reads the command line and takes the session, or hands the files to
//! the memoR that has it; then loads config and session off the UI thread and opens the
//! window. See DESIGN.md for the overall design.

// Release builds are GUI-only; debug builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod config;
mod document;
mod file_ops;
mod fuzzy;
mod instance;
mod markdown;
mod net;
mod search;
mod session;
mod theme;
mod ui;
mod update;
mod workspace;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, AppContext as _};
use gpui_platform::application;

use config::Config;
use document::{Decoded, OpenError};
use session::{LoadError, SessionFile, SessionStore};

/// Everything read before the first frame. Built on a background thread.
pub struct Boot {
    pub config: Config,
    /// config.toml is there but could not be read, so `config` holds the defaults.
    pub config_broken: bool,
    pub session: SessionAccess,
    pub restored: Option<SessionFile>,
    /// The last session could not be restored; the window starts empty.
    pub restore_failed: bool,
    /// Body of the tab that was active last time; the other tabs load when shown.
    pub active_body: Option<TabBody>,
    /// Files named on the command line, read in order.
    pub cli_files: Vec<(PathBuf, Result<Decoded, OpenError>)>,
    pub vault: Vault,
    /// Files handed over by memoR started again, while this one owns the session.
    pub handover: Option<instance::Inbox>,
}

pub enum Vault {
    /// Notepad mode.
    Off,
    /// Vault mode on this folder.
    Ready(PathBuf),
    /// Vault mode is on but `root_path` is not a folder, so the window runs in Notepad mode.
    Missing,
}

/// The configured Vault folder, checked at startup and when the settings change. Not on the UI
/// thread: the folder may be on a network drive that is slow to answer.
fn find_vault(config: &config::VaultConfig) -> Vault {
    if !config.enabled {
        return Vault::Off;
    }
    match vault_root(&config.root_path) {
        Some(root) if root.is_dir() => Vault::Ready(root),
        _ => Vault::Missing,
    }
}

/// A relative path would depend on where memoR was started from, so only an absolute one
/// counts. `.`, `..` and a trailing `\` are dropped, so paths built from the root compare
/// equal to the same files reached from a dialog or the command line.
fn vault_root(configured: &str) -> Option<PathBuf> {
    let root = Path::new(configured.trim());
    if !root.is_absolute() {
        return None;
    }
    let root = std::path::absolute(root).ok()?;
    Some(root.components().collect())
}

pub enum SessionAccess {
    /// This process owns the session and saves to it.
    Owned(Arc<SessionStore>),
    /// Another memoR holds the session lock.
    Locked,
    /// The session folder could not be used.
    Unavailable(std::io::Error),
}

pub enum TabBody {
    /// Text saved in the session (untitled or unsaved tabs).
    Buffer(std::io::Result<String>),
    /// A clean file tab, read again from disk.
    File(Result<Decoded, OpenError>),
}

/// Takes the session lock, which decides whether this process owns the session.
fn open_session(dir: Option<PathBuf>) -> SessionAccess {
    match dir {
        None => SessionAccess::Unavailable(std::io::Error::other("LOCALAPPDATA is not set")),
        Some(dir) => match SessionStore::open(dir) {
            Ok(Some(store)) => SessionAccess::Owned(Arc::new(store)),
            Ok(None) => SessionAccess::Locked,
            Err(error) => SessionAccess::Unavailable(error),
        },
    }
}

fn load_boot(
    args: Vec<PathBuf>,
    mut session: SessionAccess,
    mut handover: Option<instance::Inbox>,
) -> Boot {
    let (config, config_broken) = config::load();
    let default_line_ending = config.editor.default_line_ending;

    let (mut restored, mut restore_failed, mut unreadable) = (None, false, None);
    if let SessionAccess::Owned(store) = &session {
        match store.load() {
            Ok(file) => restored = file,
            // The broken file and its buffers were set aside, so starting empty loses nothing.
            Err(LoadError::Corrupt(_)) => restore_failed = true,
            // The old session may be intact but out of reach for now (a lock, permissions, or
            // a set-aside that failed). A new save would clean up its buffers, so this window
            // runs without a session and leaves the old one alone.
            Err(LoadError::Io(error)) => {
                restore_failed = true;
                unreadable = Some(error);
            }
        }
    }
    if let Some(error) = unreadable {
        session = SessionAccess::Unavailable(error);
        // The session lock is let go, so a later start may take it and listen in turn:
        // files must go to that memoR, not to this one.
        handover = None;
    }
    let mut active_body = None;
    if let SessionAccess::Owned(store) = &session
        && let Some(record) = restored.as_ref().and_then(|file| {
            file.tabs
                .get(file.active.min(file.tabs.len().saturating_sub(1)))
        })
    {
        active_body = Some(if record.has_buffer {
            TabBody::Buffer(store.read_buffer(&record.id))
        } else if let Some(path) = &record.path {
            let encoding = record.encoding_picked.then_some(record.encoding);
            TabBody::File(document::read_file(path, encoding, default_line_ending))
        } else {
            TabBody::Buffer(Ok(String::new()))
        });
    }

    let cli_files = args
        .into_iter()
        .map(|path| {
            let result = document::read_file(&path, None, default_line_ending);
            (path, result)
        })
        .collect();

    let vault = find_vault(&config.vault);
    Boot {
        config,
        config_broken,
        session,
        restored,
        restore_failed,
        active_body,
        cli_files,
        vault,
        handover,
    }
}

fn main() {
    // Relative paths are resolved now, while the working directory is the caller's.
    let args: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .map(|path| std::path::absolute(&path).unwrap_or(path))
        .collect();

    // Taken before GPUI starts, so that memoR started again hands its files to the running
    // one and exits without a window ever showing. Opening the lock file takes well under a
    // millisecond.
    let session_dir = SessionStore::default_dir();
    let session = open_session(session_dir.clone());
    let mut handover = None;
    if let Some(dir) = &session_dir {
        match &session {
            SessionAccess::Owned(_) => handover = instance::listen(dir),
            // When the handover fails (the running memoR is closing, say), this process
            // carries on in its own window, as it did before.
            SessionAccess::Locked if instance::hand_over(dir, &args) => return,
            SessionAccess::Locked | SessionAccess::Unavailable(_) => {}
        }
    }
    // Only a memoR that goes on to open a window keeps the installer waiting.
    let running = instance::mark_running();

    application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            ui::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            cx.spawn(async move |cx| {
                let boot = cx
                    .background_spawn(async move { load_boot(args, session, handover) })
                    .await;
                cx.update(|cx| {
                    let appearance = &boot.config.appearance;
                    theme::init(
                        cx,
                        &appearance.families(),
                        appearance.font_size,
                        appearance.line_height,
                        appearance.editor_max_width,
                    );
                    ui::open_main_window(boot, cx);
                });
            })
            .detach();
        });

    // The window has closed and the session is saved, so memoR itself can be replaced now.
    update::run_on_exit(running);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn the_vault_root_is_absolute_and_tidy() {
        // Compare the text: `Path` equality would ignore a trailing `\` by itself.
        let root = |configured: &str| vault_root(configured).map(|p| p.into_os_string());
        let tidy = Some(r"C:\Notes".into());
        assert_eq!(root(r"C:\Notes"), tidy);
        assert_eq!(root(r" C:\Notes\ "), tidy);
        assert_eq!(root(r"C:\Notes\."), tidy);
        assert_eq!(root(r"C:\Notes\sub\.."), tidy);
        assert_eq!(root(r"C:/Notes/"), tidy);
        assert_eq!(root(r"C:\"), Some(r"C:\".into()));
        assert_eq!(root(r"Notes"), None);
        assert_eq!(root(""), None);
    }
}
