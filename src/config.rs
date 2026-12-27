//! `%APPDATA%\memoR\config.toml`: appearance, editor defaults and Vault mode.
//!
//! The settings screen changes them, and memoR writes the file (see [`save`]); there is none
//! until the first change. A file that cannot be parsed is never overwritten: memoR starts with
//! defaults, and sets the file aside when a setting is changed.

use std::fs::OpenOptions;
use std::io::{self, ErrorKind};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::document::{self, LineEnding};
use crate::theme::DEFAULT_FONT_FAMILIES;
use crate::workspace::FileFilter;

/// The ranges the UI can lay out.
pub const FONT_SIZE: RangeInclusive<f32> = 8.0..=48.0;
pub const LINE_HEIGHT: RangeInclusive<f32> = 1.0..=3.0;
pub const EDITOR_MAX_WIDTH: RangeInclusive<f32> = 320.0..=4000.0;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub appearance: Appearance,
    pub editor: EditorConfig,
    pub vault: VaultConfig,
    pub files: FilesConfig,
    pub update: UpdateConfig,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub font_family: String,
    pub font_fallbacks: Vec<String>,
    #[serde(serialize_with = "short")]
    pub font_size: f32,
    #[serde(serialize_with = "short")]
    pub line_height: f32,
    #[serde(serialize_with = "short")]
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
    pub line_numbers: bool,
    pub default_line_ending: LineEnding,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            soft_wrap: true,
            line_numbers: false,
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
    /// `workspace::FileFilter`). With `*` among them every file is listed, and the others are
    /// what comes back once it is taken out.
    pub extensions: Vec<String>,
}

impl FilesConfig {
    /// The extensions without `*`, or the default ones if there are no others.
    pub fn named(&self) -> Vec<String> {
        let mut named = self.extensions.clone();
        named.retain(|extension| !FileFilter::is_all(extension));
        if named.is_empty() {
            named = Self::default().extensions;
        }
        named
    }
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            extensions: ["txt", "md", "markdown", "log"].map(String::from).into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// Ask GitHub for a new version each time memoR starts.
    pub check_on_start: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            check_on_start: true,
        }
    }
}

/// One setting changed in the settings screen, or with Alt+Z.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    FontFamily(String),
    /// The font for characters the body font lacks: the first of the fallbacks.
    FallbackFont(String),
    FontSize(f32),
    LineHeight(f32),
    EditorMaxWidth(f32),
    SoftWrap(bool),
    LineNumbers(bool),
    DefaultLineEnding(LineEnding),
    VaultEnabled(bool),
    VaultRoot(String),
    Extensions(Vec<String>),
    CheckOnStart(bool),
}

impl Change {
    pub fn apply(&self, config: &mut Config) {
        match self.clone() {
            Change::FontFamily(family) => config.appearance.font_family = family,
            Change::FallbackFont(family) => {
                let fallbacks = &mut config.appearance.font_fallbacks;
                // The ones after the first stay, in case the first is not installed here.
                if !fallbacks.is_empty() {
                    fallbacks.remove(0);
                }
                fallbacks.retain(|known| !known.eq_ignore_ascii_case(&family));
                fallbacks.insert(0, family);
            }
            Change::FontSize(size) => config.appearance.font_size = size,
            Change::LineHeight(height) => config.appearance.line_height = height,
            Change::EditorMaxWidth(width) => config.appearance.editor_max_width = width,
            Change::SoftWrap(on) => config.editor.soft_wrap = on,
            Change::LineNumbers(on) => config.editor.line_numbers = on,
            Change::DefaultLineEnding(ending) => config.editor.default_line_ending = ending,
            Change::VaultEnabled(on) => config.vault.enabled = on,
            Change::VaultRoot(path) => config.vault.root_path = path,
            Change::Extensions(extensions) => config.files.extensions = extensions,
            Change::CheckOnStart(on) => config.update.check_on_start = on,
        }
        config.clamp();
    }
}

/// The first line of the file, for whoever opens it.
const HEADER: &str = "# memoRの設定です。設定画面（Ctrl+,）で設定を変えると、memoRがこのファイルを書き換えます。\n\n";

/// `%APPDATA%\memoR\config.toml`, or `None` when `APPDATA` is not set.
pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("memoR").join("config.toml"))
}

/// The settings, and whether the file is there but could not be read. Defaults are in use
/// then, as they are before the first change makes the file.
pub fn load() -> (Config, bool) {
    config_path().map_or_else(Default::default, |path| load_from(&path))
}

fn load_from(path: &Path) -> (Config, bool) {
    match std::fs::read(path) {
        Ok(bytes) => match parse(&bytes) {
            Ok(config) => (config, false),
            Err(_) => (Config::default(), true),
        },
        Err(error) => (Config::default(), error.kind() != ErrorKind::NotFound),
    }
}

/// Makes `changes` in the file, in order.
pub fn save(changes: &[Change]) -> io::Result<()> {
    let path = config_path().ok_or_else(|| io::Error::other("APPDATA is not set"))?;
    save_to(&path, changes)
}

/// The file is read again first, so that what another memoR saved meanwhile, and what a newer
/// version keeps there, stay. A file that cannot be parsed is set aside under another name.
fn save_to(path: &Path, changes: &[Change]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // One memoR at a time, from reading the file to replacing it, or the later one would undo
    // what the other changed in between. Where files cannot be locked, saving still goes on.
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    let _ = lock.lock();
    let (mut table, mut config) = match std::fs::read(path) {
        Ok(bytes) => match (parse_table(&bytes), parse(&bytes)) {
            (Ok(table), Ok(config)) => (table, config),
            _ => {
                set_aside(path)?;
                Default::default()
            }
        },
        Err(error) if error.kind() == ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(error),
    };
    for change in changes {
        change.apply(&mut config);
    }
    merge(
        &mut table,
        toml::Table::try_from(&config).map_err(io::Error::other)?,
    );
    let text = toml::to_string(&table).map_err(io::Error::other)?;
    document::write_atomic(path, format!("{HEADER}{text}").as_bytes())?;
    Ok(())
}

/// Lays `new` over `table`, leaving alone the keys only `table` has.
fn merge(table: &mut toml::Table, new: toml::Table) {
    for (key, value) in new {
        match (table.get_mut(&key), value) {
            (Some(toml::Value::Table(old)), toml::Value::Table(new)) => merge(old, new),
            (_, value) => {
                table.insert(key, value);
            }
        }
    }
}

/// Renames the file to `config.broken.toml`, or with a number if that is taken.
fn set_aside(path: &Path) -> io::Result<()> {
    let free = (1..)
        .map(|number| match number {
            1 => path.with_extension("broken.toml"),
            _ => path.with_extension(format!("broken-{number}.toml")),
        })
        .find(|path| !path.exists())
        .expect("an unused number");
    std::fs::rename(path, free)
}

/// The text without a BOM, which Windows Notepad used to add.
fn text_of(bytes: &[u8]) -> Result<&str, String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    std::str::from_utf8(bytes).map_err(|_| "config.toml is not UTF-8".to_string())
}

fn parse_table(bytes: &[u8]) -> Result<toml::Table, String> {
    toml::from_str(text_of(bytes)?).map_err(|error| error.to_string())
}

fn parse(bytes: &[u8]) -> Result<Config, String> {
    let mut config: Config = toml::from_str(text_of(bytes)?).map_err(|error| error.to_string())?;
    config.clamp();
    Ok(config)
}

/// Writes 1.65 as `1.65`, not as the nearest `f32` spelled out as an `f64`.
fn short<S: serde::Serializer>(value: &f32, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64((f64::from(*value) * 1000.).round() / 1000.)
}

impl Appearance {
    /// The body font, then what stands in for it, best first.
    pub fn families(&self) -> Vec<String> {
        std::iter::once(&self.font_family)
            .chain(&self.font_fallbacks)
            .cloned()
            .chain(DEFAULT_FONT_FAMILIES.map(String::from))
            .collect()
    }
}

impl Config {
    /// Pulls numbers into ranges the UI can lay out, instead of rejecting the whole file.
    fn clamp(&mut self) {
        let defaults = Appearance::default();
        let a = &mut self.appearance;
        a.font_size = clamp_or(a.font_size, FONT_SIZE, defaults.font_size);
        a.line_height = clamp_or(a.line_height, LINE_HEIGHT, defaults.line_height);
        a.editor_max_width = clamp_or(
            a.editor_max_width,
            EDITOR_MAX_WIDTH,
            defaults.editor_max_width,
        );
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

fn clamp_or(value: f32, range: RangeInclusive<f32>, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(*range.start(), *range.end())
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_change_makes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memoR").join("config.toml");
        assert_eq!(load_from(&path), (Config::default(), false));
        assert!(!path.exists());
        save_to(&path, &[Change::FontSize(17.)]).unwrap();
        let mut expected = Config::default();
        expected.appearance.font_size = 17.;
        assert_eq!(load_from(&path), (expected, false));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(HEADER) && text.contains("line_height = 1.65\n"));
    }

    #[test]
    fn a_change_leaves_the_rest_of_the_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "later = 1\n[editor]\nsoft_wrap = false\nminimap = true\n[vault]\nroot_path = 'D:\\Notes'\n",
        )
        .unwrap();
        assert!(!load_from(&path).0.editor.line_numbers);
        save_to(
            &path,
            &[
                Change::LineNumbers(true),
                Change::LineHeight(1.5),
                Change::LineHeight(9.),
                Change::VaultEnabled(true),
            ],
        )
        .unwrap();
        let (config, broken) = load_from(&path);
        assert!(!broken && !config.editor.soft_wrap && config.vault.enabled);
        assert!(config.editor.line_numbers);
        assert_eq!(config.vault.root_path, "D:\\Notes");
        assert_eq!(config.appearance.line_height, 3.);
        let table = parse_table(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(table["later"].as_integer(), Some(1));
        assert_eq!(table["editor"]["minimap"].as_bool(), Some(true));
    }

    #[test]
    fn changes_saved_at_the_same_time_all_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for round in 0..20 {
            let size = 10. + round as f32;
            let wrap = round % 2 == 0;
            std::thread::scope(|scope| {
                scope.spawn(|| save_to(&path, &[Change::FontSize(size)]).unwrap());
                scope.spawn(|| save_to(&path, &[Change::SoftWrap(wrap)]).unwrap());
            });
            let (config, broken) = load_from(&path);
            assert!(!broken);
            assert_eq!(config.appearance.font_size, size);
            assert_eq!(config.editor.soft_wrap, wrap);
        }
    }

    #[test]
    fn listing_every_file_keeps_the_named_extensions() {
        let mut files = FilesConfig {
            extensions: ["*", "md", "org"].map(String::from).into(),
        };
        assert_eq!(files.named(), ["md", "org"]);
        files.extensions = vec!["*".into()];
        assert_eq!(files.named(), FilesConfig::default().extensions);
    }

    #[test]
    fn a_broken_file_is_set_aside_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for (broken, kept) in [
            ("[appearance\n", "config.broken.toml"),
            ("[editor]\nsoft_wrap = 3\n", "config.broken-2.toml"),
        ] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(load_from(&path), (Config::default(), true));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
            save_to(&path, &[Change::SoftWrap(false)]).unwrap();
            assert!(!load_from(&path).0.editor.soft_wrap);
            let kept = std::fs::read_to_string(dir.path().join(kept)).unwrap();
            assert_eq!(kept, broken);
        }
    }

    #[test]
    fn a_new_fallback_font_takes_the_place_of_the_first() {
        let mut config = Config::default();
        Change::FallbackFont("Meiryo".into()).apply(&mut config);
        assert_eq!(config.appearance.font_fallbacks, ["Meiryo", "Yu Gothic UI"]);
        Change::FallbackFont("yu gothic ui".into()).apply(&mut config);
        assert_eq!(config.appearance.font_fallbacks, ["yu gothic ui"]);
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
        let (config, broken) = load_from(&path);
        assert!(!broken);
        assert_eq!(config.editor.default_line_ending, LineEnding::Lf);
        assert!(config.editor.soft_wrap);
        assert!(config.vault.enabled);
        assert_eq!(config.vault.root_path, "D:\\Notes");
        assert_eq!(config.appearance, Appearance::default());
        assert_eq!(config.files, FilesConfig::default());
        assert!(config.update.check_on_start);
        save_to(&path, &[Change::CheckOnStart(false)]).unwrap();
        assert!(!load_from(&path).0.update.check_on_start);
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
    fn accepts_a_bom() {
        let config = parse(b"\xEF\xBB\xBF[editor]\nsoft_wrap = false\n").unwrap();
        assert!(!config.editor.soft_wrap);
    }
}
