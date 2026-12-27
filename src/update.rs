//! Finding, downloading and installing a new version of memoR. See DESIGN.md "アップデート".
//!
//! GitHub names the latest release and the SHA-256 of its files. The installer is downloaded,
//! checked against that, and started once memoR has closed; it is the same one users download
//! by hand, and starts the new memoR when it is done. A memoR that the installer did not put
//! there, such as one unpacked from the zip, only points to the page of the release.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::net;

/// Where memoR is published. A fork that publishes its own releases changes only this.
macro_rules! repository {
    () => {
        "Termnix-IT/memoR"
    };
}
/// Tells the latest release that is neither a draft nor a pre-release.
const FEED: &str = concat!(
    "https://api.github.com/repos/",
    repository!(),
    "/releases/latest"
);
/// Followed by the tag and the name of a file of that release.
const DOWNLOADS: &str = concat!("https://github.com/", repository!(), "/releases/download/");
/// For people to read, and to download from by hand.
pub const RELEASE_PAGE: &str = concat!("https://github.com/", repository!(), "/releases/latest");

/// The key Windows lists installed programs under. The name is `AppId` in scripts/memor.iss
/// with Inno Setup's `_is1` after it.
#[cfg(windows)]
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{02482EF8-EDF4-45E5-A151-600EF5FE015C}_is1";

const FEED_LIMIT: u64 = 4 * 1024 * 1024;
const FEED_TIME: Duration = Duration::from_secs(60);
/// The installer is about 8 MB. A release that says far more than that is not one of memoR's.
const INSTALLER_LIMIT: u64 = 200 * 1024 * 1024;
const INSTALLER_TIME: Duration = Duration::from_secs(60 * 60);

/// `major.minor.patch`, the only form memoR's versions take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        });
        let version = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Self(version))
    }

    fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml has a plain version")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// A version newer than this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// `None` when memoR cannot install it by itself, and the user has to get it from
    /// [`RELEASE_PAGE`].
    pub installer: Option<Asset>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    url: String,
    name: String,
    pub size: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckError {
    Offline,
    /// Nothing has been published yet.
    NoRelease,
    /// GitHub answers only so many questions an hour from one address.
    TooMany,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadError {
    Offline,
    /// The file could not be written.
    Disk,
    /// What came is not the file GitHub described.
    Mismatch,
    Failed,
}

/// Asks GitHub for a version newer than this one. `None` when this is the latest.
pub fn check() -> Result<Option<Release>, CheckError> {
    let mut release = check_at(FEED, Version::current())?;
    if let Some(release) = &mut release
        && !installed_here()
    {
        release.installer = None;
    }
    Ok(release)
}

fn check_at(feed: &str, current: Version) -> Result<Option<Release>, CheckError> {
    let mut answer = Vec::new();
    net::get(feed, FEED_LIMIT, FEED_TIME, &mut |piece| {
        answer.extend_from_slice(piece);
        true
    })
    .map_err(|error| match error {
        net::Error::Offline => CheckError::Offline,
        net::Error::Status(404) => CheckError::NoRelease,
        net::Error::Status(403 | 429) => CheckError::TooMany,
        net::Error::Status(_) | net::Error::Failed => CheckError::Failed,
    })?;
    let release = read_feed(&answer).ok_or(CheckError::Failed)?;
    Ok((release.version > current).then_some(release))
}

#[derive(serde::Deserialize)]
struct FeedRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<FeedAsset>,
}

#[derive(serde::Deserialize)]
struct FeedAsset {
    name: String,
    size: u64,
    digest: Option<String>,
}

fn read_feed(answer: &[u8]) -> Option<Release> {
    let feed: FeedRelease = serde_json::from_slice(answer).ok()?;
    let tag = feed.tag_name;
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(&tag))?;
    // The name OutputBaseFilename gives in scripts/memor.iss. The address is put together
    // here rather than taken from the answer, so it can only be a file of this repository.
    let name = format!("memoR-{version}-windows-x64-setup.exe");
    let installer = feed.assets.into_iter().find_map(|asset| {
        let fits = asset.name == name && (1..=INSTALLER_LIMIT).contains(&asset.size);
        let sha256 = parse_sha256(asset.digest.as_deref()?.strip_prefix("sha256:")?)?;
        fits.then(|| Asset {
            url: format!("{DOWNLOADS}{tag}/{name}"),
            name: name.clone(),
            size: asset.size,
            sha256,
        })
    });
    Some(Release { version, installer })
}

fn parse_sha256(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut sha256 = [0; 32];
    for (at, byte) in sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(sha256)
}

/// An installer downloaded and checked.
pub struct Installer {
    path: PathBuf,
    /// Kept open so that nothing can change or replace the file between the check and the
    /// start: Windows lets others read it only.
    _checked: File,
}

/// Downloads the installer and checks that it is the file GitHub described. `progress` counts
/// the bytes that have come.
pub fn download(asset: &Asset, progress: &AtomicU64) -> Result<Installer, DownloadError> {
    download_to(&folder().ok_or(DownloadError::Disk)?, asset, progress)
}

fn download_to(
    folder: &Path,
    asset: &Asset,
    progress: &AtomicU64,
) -> Result<Installer, DownloadError> {
    let path = folder.join(&asset.name);
    let result = fetch(folder, &path, asset, progress);
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

fn fetch(
    folder: &Path,
    path: &Path,
    asset: &Asset,
    progress: &AtomicU64,
) -> Result<Installer, DownloadError> {
    fs::create_dir_all(folder).map_err(|_| DownloadError::Disk)?;
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(DownloadError::Disk),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    // Another memoR's `clean_up`, or this one's, must not take it while it is written.
    let mut file = open_alone(path, &mut options).map_err(|_| DownloadError::Disk)?;
    let mut written = Ok(());
    let came = net::get(&asset.url, asset.size, INSTALLER_TIME, &mut |piece| {
        written = file.write_all(piece);
        progress.fetch_add(piece.len() as u64, Ordering::Relaxed);
        written.is_ok()
    });
    written
        .and_then(|()| file.sync_all())
        .map_err(|_| DownloadError::Disk)?;
    drop(file);
    came.map_err(|error| match error {
        net::Error::Offline => DownloadError::Offline,
        net::Error::Status(_) | net::Error::Failed => DownloadError::Failed,
    })?;
    // Read back through the handle that then keeps the file as it is.
    let mut checked =
        open_alone(path, OpenOptions::new().read(true)).map_err(|_| DownloadError::Disk)?;
    let (size, sha256) = sha256(&mut checked).map_err(|_| DownloadError::Disk)?;
    if size != asset.size || sha256 != asset.sha256 {
        return Err(DownloadError::Mismatch);
    }
    Ok(Installer {
        path: path.to_path_buf(),
        _checked: checked,
    })
}

/// Opens the file so that until it is closed, others can read and run it, but not write to
/// it, rename it or delete it.
fn open_alone(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.share_mode(windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0);
    }
    options.open(path)
}

/// `%LOCALAPPDATA%\memoR\updates`, which holds nothing but downloaded installers: Windows
/// looks for a program's DLLs beside it first.
fn folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("memoR").join("updates"))
}

/// Removes installers that have served, and any part of one left by a memoR that closed while
/// downloading. One that is running or in another memoR's hands stays.
pub fn clean_up() {
    if let Some(folder) = folder() {
        clean_up_in(&folder);
    }
}

fn clean_up_in(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let version = (name.strip_prefix("memoR-"))
            .and_then(|name| name.strip_suffix("-windows-x64-setup.exe"));
        if version.is_some_and(|version| Version::parse(version).is_some()) {
            let _ = fs::remove_file(entry.path());
        }
    }
    // Only when nothing else is in it.
    let _ = fs::remove_dir(folder);
}

impl Installer {
    /// Starts the installer. memoR must have closed: its session has to be saved, and the
    /// installer waits for [`crate::instance::RUNNING_MUTEX`] to go.
    fn start(self) -> io::Result<()> {
        let mut command = std::process::Command::new(&self.path);
        // Shows how far it is and asks nothing, but still tells when it cannot go on, such as
        // while another memoR runs. Not to be stopped halfway, with some files replaced.
        // The last one is memoR's own (DeinitializeSetup in scripts/memor.iss).
        command.args([
            "/SILENT",
            "/SP-",
            "/NOCANCEL",
            "/NORESTART",
            "/STARTMEMOR=1",
        ]);
        // Not wherever memoR was started from: Windows looks for DLLs there as well.
        if let Some(folder) = self.path.parent() {
            command.current_dir(folder);
        }
        command.spawn().map(drop)
    }
}

static ON_EXIT: Mutex<Option<Installer>> = Mutex::new(None);

/// Has [`run_on_exit`] start the installer. For when the window has closed for good.
pub fn install_on_exit(installer: Installer) {
    *ON_EXIT.lock().unwrap_or_else(PoisonError::into_inner) = Some(installer);
}

/// Starts the installer if there is one to start. Called last, after `running` is let go, as
/// the installer does not go on while a memoR runs.
pub fn run_on_exit(running: crate::instance::Running) {
    let installer = ON_EXIT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    drop(running);
    if installer.is_some_and(|installer| installer.start().is_err()) {
        tell("アップデートを始められませんでした。\nmemoRを開き直して、もう一度お試しください。");
    }
}

/// A plain message box: memoR's own window has closed by now.
#[cfg(windows)]
fn tell(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
    use windows::core::{HSTRING, w};
    // SAFETY: both texts are NUL-terminated and outlive the call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("memoR"),
            MB_OK | MB_ICONWARNING,
        )
    };
}

#[cfg(not(windows))]
fn tell(message: &str) {
    eprintln!("memoR: {message}");
}

/// Whether the installer put this memoR here, so that it would replace this one. Run for any
/// other copy, it would leave that as it is and install a second one.
fn installed_here() -> bool {
    let here = std::env::current_exe().ok();
    let here = here.as_deref().and_then(Path::parent);
    match (here, install_folder()) {
        (Some(here), Some(installed)) => {
            matches!((here.canonicalize(), installed.canonicalize()), (Ok(a), Ok(b)) if a == b)
        }
        _ => false,
    }
}

#[cfg(windows)]
fn install_folder() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, w};

    let mut path = vec![0u16; 32_768];
    let mut bytes = (path.len() * size_of::<u16>()) as u32;
    // SAFETY: the names are NUL-terminated, and `bytes` is the length of `path`.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(UNINSTALL_KEY),
            w!("InstallLocation"),
            RRF_RT_REG_SZ,
            None,
            Some(path.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    let end = path.iter().position(|unit| *unit == 0)?;
    let path = PathBuf::from(String::from_utf16(&path[..end]).ok()?);
    path.is_absolute().then_some(path)
}

#[cfg(not(windows))]
fn install_folder() -> Option<PathBuf> {
    None
}

/// The length and the SHA-256 of the file, by Windows' own cryptography.
#[cfg(windows)]
fn sha256(file: &mut File) -> io::Result<(u64, [u8; 32])> {
    use std::io::Read as _;
    use windows::Win32::Security::Cryptography::{
        BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
        BCryptFinishHash, BCryptHashData,
    };

    struct Hash(BCRYPT_HASH_HANDLE);
    impl Drop for Hash {
        fn drop(&mut self) {
            // SAFETY: a hash this owns, destroyed only here.
            let _ = unsafe { BCryptDestroyHash(self.0) };
        }
    }

    let mut hash = BCRYPT_HASH_HANDLE::default();
    // SAFETY: the handle is written before it is used, and destroyed once by `Hash`.
    unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, None, None, 0) }.ok()?;
    let hash = Hash(hash);
    let mut buffer = vec![0; 64 * 1024];
    let mut size = 0;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        // SAFETY: the hash is open, and the slice says its own length.
        unsafe { BCryptHashData(hash.0, &buffer[..read], 0) }.ok()?;
    }
    let mut sha256 = [0; 32];
    // SAFETY: as above; a SHA-256 is 32 bytes long.
    unsafe { BCryptFinishHash(hash.0, &mut sha256, 0) }.ok()?;
    Ok((size, sha256))
}

#[cfg(not(windows))]
fn sha256(_: &mut File) -> io::Result<(u64, [u8; 32])> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::net::tests::{response, serve_once};

    /// The SHA-256 of "abc", from FIPS 180-4.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn feed(tag: &str, name: &str, digest: &str) -> String {
        format!(
            r#"{{"tag_name": "{tag}", "body": "", "assets": [
                {{"name": "memoR.zip", "size": 1, "digest": null}},
                {{"name": "{name}", "size": 3, "digest": {digest},
                  "browser_download_url": "https://evil.example/setup.exe"}}]}}"#
        )
    }

    fn abc(url: String) -> Asset {
        Asset {
            url,
            name: "memoR-9.0.0-windows-x64-setup.exe".into(),
            size: 3,
            sha256: parse_sha256(ABC).unwrap(),
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert_eq!(version("0.3.0").to_string(), "0.3.0");
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.+3",
            "1.2.3-beta",
            "1..3",
            "1.2.99999999999",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        Version::current();
    }

    #[test]
    fn the_installer_is_known_by_name_and_digest() {
        let name = "memoR-9.1.0-windows-x64-setup.exe";
        let digest = format!("\"sha256:{ABC}\"");
        let release = read_feed(feed("v9.1.0", name, &digest).as_bytes()).unwrap();
        assert_eq!(release.version, version("9.1.0"));
        let installer = release.installer.unwrap();
        assert_eq!(installer.url, format!("{DOWNLOADS}v9.1.0/{name}"));
        assert_eq!(
            (installer.size, installer.sha256),
            (3, parse_sha256(ABC).unwrap())
        );
        // Without a digest to check it by, or under another name, it is not used.
        for (name, digest) in [
            (name, "null"),
            (name, "\"sha256:12\""),
            (name, "\"md5:00\""),
            ("memoR-9.0.0-windows-x64-setup.exe", digest.as_str()),
        ] {
            let release = read_feed(feed("v9.1.0", name, digest).as_bytes()).unwrap();
            assert_eq!(release.installer, None, "{name} {digest}");
        }
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"tag_name": "../../x"}"#,
            r#"{"tag_name": "latest"}"#,
        ] {
            assert_eq!(read_feed(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn only_a_newer_release_is_an_update() {
        let ask = |status: &str, body: &str, current: &str| {
            let feed = serve_once(response(status, body.as_bytes()));
            check_at(&feed, version(current)).map(|release| release.map(|found| found.version))
        };
        let latest = r#"{"tag_name": "v0.4.0"}"#;
        assert_eq!(ask("200 OK", latest, "0.3.0"), Ok(Some(version("0.4.0"))));
        assert_eq!(ask("200 OK", latest, "0.4.0"), Ok(None));
        assert_eq!(ask("200 OK", latest, "0.5.0"), Ok(None));
        assert_eq!(ask("200 OK", "<html>", "0.3.0"), Err(CheckError::Failed));
        assert_eq!(
            ask("404 Not Found", "{}", "0.3.0"),
            Err(CheckError::NoRelease)
        );
        assert_eq!(
            ask("403 Forbidden", "{}", "0.3.0"),
            Err(CheckError::TooMany)
        );
        assert_eq!(ask("500 Oops", "{}", "0.3.0"), Err(CheckError::Failed));
    }

    /// Against the real releases: the address, the redirect, the certificates and the digest.
    /// Run by hand: cargo test -- --ignored
    #[test]
    #[ignore = "goes online and downloads the latest installer"]
    fn the_published_installer_downloads() {
        let release = check_at(FEED, version("0.0.0")).unwrap().unwrap();
        let asset = release.installer.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let progress = AtomicU64::new(0);
        download_to(dir.path(), &asset, &progress).unwrap();
        assert_eq!(progress.load(Ordering::Relaxed), asset.size);
    }

    #[test]
    fn a_checked_installer_cannot_be_changed() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("updates");
        let asset = abc(serve_once(response("200 OK", b"abc")));
        let progress = AtomicU64::new(0);
        let installer = download_to(&folder, &asset, &progress).unwrap();
        assert_eq!(progress.load(Ordering::Relaxed), 3);
        assert_eq!(fs::read(&installer.path).unwrap(), b"abc");
        assert!(fs::write(&installer.path, b"xyz").is_err());
        assert!(fs::rename(&installer.path, folder.join("other.exe")).is_err());
        clean_up_in(&folder);
        assert!(installer.path.exists());
        drop(installer);
        clean_up_in(&folder);
        assert!(!folder.exists());
    }

    #[test]
    fn anything_but_the_described_file_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        let download = |response: Vec<u8>| {
            let asset = abc(serve_once(response));
            let result = download_to(dir.path(), &asset, &AtomicU64::new(0));
            assert!(!dir.path().join(&asset.name).exists());
            result.err()
        };
        assert_eq!(
            download(response("200 OK", b"abd")),
            Some(DownloadError::Mismatch)
        );
        assert_eq!(
            download(response("200 OK", b"ab")),
            Some(DownloadError::Mismatch)
        );
        assert_eq!(
            download(response("200 OK", b"abcd")),
            Some(DownloadError::Failed)
        );
        assert_eq!(
            download(response("404 Not Found", b"abc")),
            Some(DownloadError::Failed)
        );
        // The connection breaks off before the end.
        let cut = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab".to_vec();
        assert!(download(cut).is_some());
    }

    #[test]
    fn cleaning_up_leaves_a_download_under_way() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memoR-0.4.0-windows-x64-setup.exe");
        let file = open_alone(&path, OpenOptions::new().write(true).create_new(true)).unwrap();
        clean_up_in(dir.path());
        assert!(path.exists());
        drop(file);
    }

    #[test]
    fn cleaning_up_leaves_other_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let keep = dir.path().join("notes.txt");
        let named = dir.path().join("memoR-mine-windows-x64-setup.exe");
        let old = dir.path().join("memoR-0.4.0-windows-x64-setup.exe");
        fs::write(&keep, "mine").unwrap();
        fs::write(&named, "mine").unwrap();
        fs::write(&old, "old").unwrap();
        clean_up_in(dir.path());
        assert!(keep.exists() && named.exists() && !old.exists());
    }
}
