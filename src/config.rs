//! `%APPDATA%\memoR\config.toml`: appearance, editor defaults and Vault mode.
//!
//! The file is created with defaults on first run so users can edit it right away. A file
//! that cannot be read or parsed is never overwritten; memoR starts with defaults instead.

use std::path::{Path, PathBuf};

use crate::document::{self, LineEnding};
use crate::workspace::FileFilter;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub appearance: Appearance,
    pub editor: EditorConfig,
    pub vault: VaultConfig,
    pub files: FilesConfig,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub font_family: String,
    pub font_fallbacks: Vec<String>,
    pub font_size: f32,
    pub line_height: f32,
    pub editor_max_width: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font_family: "BIZ UDPGothic".into(),
            font_fallbacks: vec!["Noto Sans JP".into(), "Yu Gothic UI".into()],
            font_size: 15.0,
            line_height: 1.65,
            editor_max_width: 760.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    pub soft_wrap: bool,
    pub default_line_ending: LineEnding,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            soft_wrap: true,
            default_line_ending: LineEnding::Crlf,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VaultConfig {
    pub enabled: bool,
    pub root_path: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FilesConfig {
    /// The kinds of file the sidebar, Ctrl+P and the Vault search list (see
    /// `workspace::FileFilter`).
    pub extensions: Vec<String>,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            extensions: ["txt", "md", "markdown", "log"].map(String::from).into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConfigStatus {
    /// Read from an existing file.
    Loaded,
    /// There was no file, so one was written with defaults.
    Created,
    /// There was no file and it could not be written; defaults are in use.
    CreateFailed(String),
    /// The file exists but could not be read or parsed; defaults are in use and the file is
    /// left untouched.
    Invalid(String),
}

/// Written on first run. Parsing it gives `Config::default()` (checked by a test).
pub const DEFAULT_CONFIG_TOML: &str = r#"# memoRの設定ファイルです。値を書き換えて保存し、memoRを起動し直すと反映されます。

[appearance]
font_family = "BIZ UDPGothic"
font_fallbacks = ["Noto Sans JP", "Yu Gothic UI"]
font_size = 15.0   # 拡大率が100%のときの本文の文字の大きさ
line_height = 1.65
editor_max_width = 760

[editor]
soft_wrap = true   # 長い行を折り返すかどうか。Alt+Zで切り替えた後は、最後の状態を引き継いで起動します
default_line_ending = "crlf"   # "crlf" または "lf"

[vault]
enabled = false
root_path = ""   # 例: 'D:\Notes'（\を含むパスは'で囲みます）

[files]
extensions = ["txt", "md", "markdown", "log"]   # サイドバー、Ctrl+P、全文検索に出すファイルの拡張子。["*"]にすると、すべてのファイルを出します
"#;

/// `%APPDATA%\memoR\config.toml`, or `None` when `APPDATA` is not set.
pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("memoR").join("config.toml"))
}

pub fn load_or_create() -> (Config, ConfigStatus) {
    match config_path() {
        Some(path) => load_or_create_at(&path),
        None => (
            Config::default(),
            ConfigStatus::CreateFailed("APPDATA is not set".into()),
        ),
    }
}

pub fn load_or_create_at(path: &Path) -> (Config, ConfigStatus) {
    match std::fs::read(path) {
        Ok(bytes) => match parse(&bytes) {
            Ok(config) => (config, ConfigStatus::Loaded),
            Err(reason) => (Config::default(), ConfigStatus::Invalid(reason)),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let created = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| document::write_atomic(path, DEFAULT_CONFIG_TOML.as_bytes()));
            match created {
                Ok(_) => (Config::default(), ConfigStatus::Created),
                Err(error) => (
                    Config::default(),
                    ConfigStatus::CreateFailed(error.to_string()),
                ),
            }
        }
        Err(error) => (Config::default(), ConfigStatus::Invalid(error.to_string())),
    }
}

fn parse(bytes: &[u8]) -> Result<Config, String> {
    // Accept a BOM: Windows Notepad used to add one.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| "config.toml is not UTF-8".to_string())?;
    let mut config: Config = toml::from_str(text).map_err(|error| error.to_string())?;
    config.clamp();
    Ok(config)
}

impl Config {
    /// Pulls numbers into ranges the UI can lay out, instead of rejecting the whole file.
    fn clamp(&mut self) {
        let defaults = Appearance::default();
        let a = &mut self.appearance;
        a.font_size = clamp_or(a.font_size, 8.0, 48.0, defaults.font_size);
        a.line_height = clamp_or(a.line_height, 1.0, 3.0, defaults.line_height);
        a.editor_max_width = clamp_or(a.editor_max_width, 320.0, 4000.0, defaults.editor_max_width);
        // An empty list would hide every file without a sign of why, and so would one of
        // blanks, which name no extension.
        self.files
            .extensions
            .retain(|extension| !FileFilter::is_blank(extension));
        if self.files.extensions.is_empty() {
            self.files = FilesConfig::default();
        }
    }
}

fn clamp_or(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_matches_default_config() {
        assert_eq!(parse(DEFAULT_CONFIG_TOML.as_bytes()), Ok(Config::default()));
    }

    #[test]
    fn creates_the_file_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memoR").join("config.toml");
        let (config, status) = load_or_create_at(&path);
        assert_eq!(status, ConfigStatus::Created);
        assert_eq!(config, Config::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DEFAULT_CONFIG_TOML);
        // The second run reads what the first one wrote.
        assert_eq!(load_or_create_at(&path).1, ConfigStatus::Loaded);
    }

    #[test]
    fn fills_missing_keys_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[editor]\ndefault_line_ending = \"lf\"\n[vault]\nenabled = true\nroot_path = 'D:\\Notes'\nunknown = 1\n",
        )
        .unwrap();
        let (config, status) = load_or_create_at(&path);
        assert_eq!(status, ConfigStatus::Loaded);
        assert_eq!(config.editor.default_line_ending, LineEnding::Lf);
        assert!(config.editor.soft_wrap);
        assert!(config.vault.enabled);
        assert_eq!(config.vault.root_path, "D:\\Notes");
        assert_eq!(config.appearance, Appearance::default());
        assert_eq!(config.files, FilesConfig::default());
    }

    #[test]
    fn an_empty_list_of_extensions_takes_the_default() {
        let config = parse(b"[files]\nextensions = []\n").unwrap();
        assert_eq!(config.files, FilesConfig::default());
        let config = parse(b"[files]\nextensions = ['', ' ', '.', '*.']\n").unwrap();
        assert_eq!(config.files.extensions, FilesConfig::default().extensions);
        let config = parse(b"[files]\nextensions = ['org', '']\n").unwrap();
        assert_eq!(config.files.extensions, ["org"]);
    }

    #[test]
    fn clamps_out_of_range_numbers() {
        let config =
            parse(b"[appearance]\nfont_size = 200\nline_height = 0.2\neditor_max_width = 10\n")
                .unwrap();
        assert_eq!(config.appearance.font_size, 48.0);
        assert_eq!(config.appearance.line_height, 1.0);
        assert_eq!(config.appearance.editor_max_width, 320.0);
    }

    #[test]
    fn leaves_a_broken_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let broken = "[appearance\nfont_size = ";
        std::fs::write(&path, broken).unwrap();
        let (config, status) = load_or_create_at(&path);
        assert!(matches!(status, ConfigStatus::Invalid(_)));
        assert_eq!(config, Config::default());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }

    #[test]
    fn accepts_a_bom() {
        let config = parse(b"\xEF\xBB\xBF[editor]\nsoft_wrap = false\n").unwrap();
        assert!(!config.editor.soft_wrap);
    }
}
