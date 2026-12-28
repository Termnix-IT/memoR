//! The SVG icons, built into the executable so that memor.exe needs no files beside it.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Paths to pass to `svg().path(...)`.
pub mod icon {
    /// The app icon in one color, by the pixels it was drawn for.
    pub const APP_MARK_16: &str = "icons/app-mark-16.svg";
    pub const APP_MARK_24: &str = "icons/app-mark-24.svg";
    pub const APP_MARK_32: &str = "icons/app-mark-32.svg";
    pub const ARROW_DOWN: &str = "icons/arrow-down.svg";
    pub const ARROW_UP: &str = "icons/arrow-up.svg";
    pub const CHECK: &str = "icons/check.svg";
    pub const CHEVRON_DOWN: &str = "icons/chevron-down.svg";
    pub const CHEVRON_RIGHT: &str = "icons/chevron-right.svg";
    pub const EDIT_LOCK: &str = "icons/edit-lock.svg";
    pub const EDIT_UNLOCK: &str = "icons/edit-unlock.svg";
    pub const FILE_ADD: &str = "icons/file-add.svg";
    pub const FILE_MARKDOWN: &str = "icons/file-markdown.svg";
    pub const FILE_TEXT: &str = "icons/file-text.svg";
    pub const FOLDER: &str = "icons/folder.svg";
    pub const FOLDER_ADD: &str = "icons/folder-add.svg";
    pub const FOLDER_OPEN: &str = "icons/folder-open.svg";
    pub const FULL_WIDTH: &str = "icons/full-width.svg";
    pub const NOTICE_ERROR: &str = "icons/notice-error.svg";
    pub const PREVIEW: &str = "icons/preview.svg";
    pub const SEARCH: &str = "icons/search.svg";
    pub const SETTINGS: &str = "icons/settings.svg";
    pub const SIDEBAR_TOGGLE: &str = "icons/sidebar-toggle.svg";
    pub const TAB_ADD: &str = "icons/tab-add.svg";
    pub const TAB_CLOSE: &str = "icons/tab-close.svg";
    pub const VAULT: &str = "icons/vault.svg";
}

macro_rules! files {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_bytes!(concat!("../assets/", $path)))),*]
    };
}

const FILES: &[(&str, &[u8])] = files![
    "icons/app-mark-16.svg",
    "icons/app-mark-24.svg",
    "icons/app-mark-32.svg",
    "icons/arrow-down.svg",
    "icons/arrow-up.svg",
    "icons/check.svg",
    "icons/chevron-down.svg",
    "icons/chevron-right.svg",
    "icons/edit-lock.svg",
    "icons/edit-unlock.svg",
    "icons/file-add.svg",
    "icons/file-markdown.svg",
    "icons/file-text.svg",
    "icons/folder.svg",
    "icons/folder-add.svg",
    "icons/folder-open.svg",
    "icons/full-width.svg",
    "icons/notice-error.svg",
    "icons/preview.svg",
    "icons/search.svg",
    "icons/settings.svg",
    "icons/sidebar-toggle.svg",
    "icons/tab-add.svg",
    "icons/tab-close.svg",
    "icons/vault.svg",
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        // Match whole folder names, so "icon" does not list "icons/...".
        let folder = path.trim_end_matches('/');
        Ok(FILES
            .iter()
            .filter(|(name, _)| {
                folder.is_empty()
                    || name
                        .strip_prefix(folder)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_built_in() {
        for path in [
            icon::APP_MARK_16,
            icon::APP_MARK_24,
            icon::APP_MARK_32,
            icon::CHECK,
            icon::CHEVRON_DOWN,
            icon::CHEVRON_RIGHT,
            icon::EDIT_LOCK,
            icon::EDIT_UNLOCK,
            icon::FILE_MARKDOWN,
            icon::FILE_TEXT,
            icon::FOLDER,
            icon::FOLDER_OPEN,
            icon::FULL_WIDTH,
            icon::PREVIEW,
            icon::SEARCH,
            icon::SETTINGS,
            icon::SIDEBAR_TOGGLE,
            icon::TAB_ADD,
            icon::TAB_CLOSE,
            icon::VAULT,
        ] {
            let bytes = Assets.load(path).unwrap().expect(path);
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }

    #[test]
    fn listing_matches_whole_folder_names() {
        assert_eq!(Assets.list("icons").unwrap().len(), FILES.len());
        assert_eq!(Assets.list("icons/").unwrap().len(), FILES.len());
        assert!(Assets.list("icon").unwrap().is_empty());
    }
}
