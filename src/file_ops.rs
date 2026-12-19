//! Changes to files and folders made from the tree: making notes and folders, renaming
//! without replacing anything, and moving to the Recycle Bin. Nothing here asks for an item
//! to be deleted for good: an item that cannot go to the Recycle Bin is left where it is.
//! That rests on what the shell reports before it deletes; when it deletes for good anyway,
//! `move_to_recycle_bin` says so afterwards. Call these off the UI thread.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;

/// Why a name cannot be used for a file or folder on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// Holds a control character, such as a line break or a tab pasted in.
    ControlCharacter,
    /// Holds one of `\ / : * ? " < > |`.
    BadCharacter,
    /// Ends in a space or a period, which Windows drops without telling.
    BadEnding,
    /// A device name such as `CON` or `COM1`, with or without an extension.
    Reserved,
    TooLong,
}

/// The characters Windows refuses in a name, as shown to the user.
pub const BAD_CHARACTERS: &str = r#"\ / : * ? " < > |"#;

/// The longest name Windows takes, in UTF-16 code units.
const MAX_NAME_UNITS: usize = 255;

/// Whether `name` can name a file or folder as it is, without Windows changing it.
pub fn check_name(name: &str) -> Result<(), NameProblem> {
    if name.is_empty() {
        return Err(NameProblem::Empty);
    }
    // Told apart, as the list of characters shown for the others has none of these.
    if name.chars().any(|ch| ch < ' ') {
        return Err(NameProblem::ControlCharacter);
    }
    if name.chars().any(|ch| r#"\/:*?"<>|"#.contains(ch)) {
        return Err(NameProblem::BadCharacter);
    }
    if name.ends_with(['.', ' ']) {
        return Err(NameProblem::BadEnding);
    }
    if is_reserved(name) {
        return Err(NameProblem::Reserved);
    }
    if name.encode_utf16().count() > MAX_NAME_UNITS {
        return Err(NameProblem::TooLong);
    }
    Ok(())
}

/// Device names stay device names whatever follows the first period, and with spaces before
/// it.
fn is_reserved(name: &str) -> bool {
    // Only the spaces Windows drops: `CON　.md`, with an ideographic space, is a fine name.
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let upper = base.to_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        _ => {
            // By `get`, which declines to cut a character in two, as `split_at` would panic.
            let (Some(stem), Some(digit)) = (upper.get(..3), upper.get(3..)) else {
                return false;
            };
            matches!(stem, "COM" | "LPT")
                && matches!(
                    digit,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        }
    }
}

/// How many bytes at the start of `name` to select for typing over: the part before the
/// extension for a file, so typing keeps `.md`, and all of it for a folder or for a file
/// whose name starts with its only period.
pub fn stem_len(name: &str, is_file: bool) -> usize {
    if !is_file {
        return name.len();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => dot,
        _ => name.len(),
    }
}

/// The first of `無題.md`, `無題 (2).md`, `無題 (3).md`, ... (with `base` and `extension`)
/// that `taken` does not claim, numbered the way Explorer numbers new files.
pub fn unused_name(base: &str, extension: Option<&str>, taken: impl Fn(&str) -> bool) -> String {
    let with = |stem: String| match extension {
        Some(extension) => format!("{stem}.{extension}"),
        None => stem,
    };
    let first = with(base.to_string());
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|number| with(format!("{base} ({number})")))
        .find(|name| !taken(name))
        .unwrap_or(first)
}

/// Makes an empty file, failing if anything by that name is already there.
pub fn create_file(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(drop)
}

/// Makes a folder, failing if anything by that name is already there.
pub fn create_dir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

/// Renames a file or folder in place. Unlike `std::fs::rename`, which replaces a file that
/// already has the new name, this fails with `AlreadyExists` instead. A change of case only
/// renames the item itself.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    platform::rename(from, to)
}

#[derive(Debug)]
pub enum TrashError {
    /// The item cannot go to the Recycle Bin (on a network share, say, or too large for it),
    /// so it was left alone rather than deleted for good.
    NotRecyclable,
    /// The shell says it deleted the item without putting it in the Recycle Bin, against
    /// what it was asked. The callers keep every tab of it open: their text may be the only
    /// copy left.
    DeletedForGood,
    Failed(io::Error),
}

/// Moves a file or folder to the Recycle Bin, where the user can restore it. It stops
/// rather than delete for good, as far as the shell lets it know; see `DeletedForGood`.
pub fn move_to_recycle_bin(path: &Path) -> Result<(), TrashError> {
    platform::move_to_recycle_bin(path)
}

#[cfg(windows)]
mod platform {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use windows::Win32::Foundation::E_ABORT;
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOF_ALLOWUNDO, FOF_NO_UI, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
        IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
        SHCreateItemFromParsingName, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };
    use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, implement};

    use super::TrashError;

    pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
        // No MOVEFILE_REPLACE_EXISTING: a name already taken fails instead of being replaced.
        unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), MOVE_FILE_FLAGS(0)) }
            .map_err(|error| io::Error::from_raw_os_error(win32_code(error.code())))
    }

    /// The Win32 error inside an HRESULT made from one, for `io::ErrorKind`.
    fn win32_code(code: HRESULT) -> i32 {
        const FACILITY_WIN32: u32 = 7;
        let bits = code.0 as u32;
        if (bits >> 16) & 0x1FFF == FACILITY_WIN32 {
            (bits & 0xFFFF) as i32
        } else {
            code.0
        }
    }

    pub fn move_to_recycle_bin(path: &Path) -> Result<(), TrashError> {
        // A path the shell would read as another item is not handed to it.
        let path = shell_path(path).ok_or_else(|| {
            TrashError::Failed(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the shell would not find this path as it is",
            ))
        })?;
        // The shell's file operations need a single-threaded apartment, which a thread of
        // the background executor may not be; a thread of its own always can be one.
        std::thread::Builder::new()
            .name("memoR recycle".into())
            .spawn(move || {
                // SAFETY: COM is set up on this new thread and torn down after every COM object
                // made on it has been released, at the end of `recycle`.
                let init = unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                };
                if init.is_err() {
                    return Err(TrashError::Failed(io::Error::from_raw_os_error(init.0)));
                }
                let result = recycle(&path);
                unsafe { CoUninitialize() };
                result
            })
            .map_err(TrashError::Failed)?
            .join()
            .unwrap_or_else(|_| Err(TrashError::Failed(io::Error::other("recycling panicked"))))
    }

    /// `path` as the shell parses it: without the `\\?\` prefix that `canonicalize` adds,
    /// which the shell does not take. `None` when that would make it name another item, or
    /// none: a name the prefix kept from Windows' clean-up (one ending in a period or a
    /// space, `..` among them), a device name such as `NUL`, a name that is not valid
    /// Unicode, a path that is not under a drive or a share (such as `\\?\Volume{...}`,
    /// which would become a relative one), or the drive or share itself.
    pub(super) fn shell_path(path: &Path) -> Option<PathBuf> {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return None;
        };
        let mut plain = match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => format!("{}:", drive as char),
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                let (server, share) = (server.to_str()?, share.to_str()?);
                if !plain_name(server) || !plain_name(share) {
                    return None;
                }
                format!(r"\\{server}\{share}")
            }
            _ => return None,
        };
        if components.next() != Some(Component::RootDir) {
            return None;
        }
        let mut names = 0;
        for component in components {
            let Component::Normal(name) = component else {
                return None;
            };
            let name = name.to_str()?;
            if !plain_name(name) || super::is_reserved(name) {
                return None;
            }
            plain.push('\\');
            plain.push_str(name);
            names += 1;
        }
        (names > 0).then(|| PathBuf::from(plain))
    }

    /// Whether Windows reads `name` as it is once the `\\?\` prefix is gone.
    /// Also refuses what no file name holds: a server name of `?` would turn `\\?\UNC\?\x`
    /// into `\\?\x`, and a colon names a stream of a file rather than the file.
    fn plain_name(name: &str) -> bool {
        !name.is_empty()
            && !name.ends_with(['.', ' '])
            && !name
                .chars()
                .any(|ch| ch < ' ' || r#"\/:*?"<>|"#.contains(ch))
    }

    fn recycle(path: &Path) -> Result<(), TrashError> {
        let failed = |error: windows::core::Error| {
            TrashError::Failed(io::Error::from_raw_os_error(win32_code(error.code())))
        };
        let outcome = Arc::new(Outcome::default());
        unsafe {
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(failed)?;
            operation
                .SetOperationFlags(FOF_NO_UI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE)
                .map_err(failed)?;
            let item: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(path), None).map_err(failed)?;
            let sink: IFileOperationProgressSink = RecycleOnly {
                outcome: outcome.clone(),
            }
            .into();
            operation.DeleteItem(&item, &sink).map_err(failed)?;
            let performed = operation.PerformOperations();
            // Asked whether it gave up on anything whatever PerformOperations returned.
            let aborted = operation.GetAnyOperationsAborted();
            // The worst first: an item gone for good must not read as a mere failure.
            if outcome.deleted_for_good.load(Ordering::SeqCst) {
                return Err(TrashError::DeletedForGood);
            }
            if outcome.refused.load(Ordering::SeqCst) {
                return Err(TrashError::NotRecyclable);
            }
            performed.map_err(failed)?;
            if aborted.map_err(failed)?.as_bool() {
                return Err(TrashError::Failed(io::Error::other("the shell aborted")));
            }
            // Only the shell's own word that the item is in the Recycle Bin counts.
            if outcome.failed.load(Ordering::SeqCst) || outcome.recycled.load(Ordering::SeqCst) == 0
            {
                return Err(TrashError::Failed(io::Error::other(
                    "the shell did not report the item in the Recycle Bin",
                )));
            }
        }
        Ok(())
    }

    /// What the shell reported about the items it was asked to delete.
    #[derive(Default)]
    struct Outcome {
        /// An item would have been deleted for good, so the operation was called off.
        refused: AtomicBool,
        /// Items that the shell says are in the Recycle Bin now.
        recycled: AtomicUsize,
        /// An item the shell failed to delete.
        failed: AtomicBool,
        /// An item the shell deleted without a Recycle Bin item to show for it.
        deleted_for_good: AtomicBool,
    }

    /// Stops the shell from deleting an item for good. Asked to delete with the Recycle Bin,
    /// the shell deletes for good, without asking, an item that cannot go there; it says so
    /// by leaving out TSF_DELETE_RECYCLE_IF_POSSIBLE just before, which is when this calls
    /// it off. Electron moves items to the Recycle Bin the same way.
    ///
    /// Afterwards it checks what the shell did: an item deleted in the Recycle Bin comes
    /// back as the new item there, and one deleted for good as none.
    #[implement(IFileOperationProgressSink)]
    struct RecycleOnly {
        outcome: Arc<Outcome>,
    }

    impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
        fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
                self.outcome.refused.store(true, Ordering::SeqCst);
                return Err(E_ABORT.into());
            }
            Ok(())
        }

        fn PostDeleteItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            deleted: HRESULT,
            in_recycle_bin: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            if deleted.is_err() {
                self.outcome.failed.store(true, Ordering::SeqCst);
            } else if in_recycle_bin.is_null() {
                self.outcome.deleted_for_good.store(true, Ordering::SeqCst);
            } else {
                self.outcome.recycled.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }

        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: &PCWSTR,
            _: u32,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::io;
    use std::path::Path;

    use super::TrashError;

    pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
        if to.symlink_metadata().is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        std::fs::rename(from, to)
    }

    pub fn move_to_recycle_bin(_: &Path) -> Result<(), TrashError> {
        Err(TrashError::Failed(io::ErrorKind::Unsupported.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_windows_would_refuse_or_change_are_caught() {
        assert_eq!(check_name("2026-12-19 会議.md"), Ok(()));
        assert_eq!(check_name(".gitignore"), Ok(()));
        assert_eq!(check_name("  leading spaces stay"), Ok(()));
        assert_eq!(check_name(""), Err(NameProblem::Empty));
        for bad in [
            "a/b", r"a\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b",
        ] {
            assert_eq!(check_name(bad), Err(NameProblem::BadCharacter), "{bad}");
        }
        for bad in ["a\tb", "a\nb", "a/\tb"] {
            assert_eq!(
                check_name(bad),
                Err(NameProblem::ControlCharacter),
                "{bad:?}"
            );
        }
        assert_eq!(check_name("memo."), Err(NameProblem::BadEnding));
        assert_eq!(check_name("memo "), Err(NameProblem::BadEnding));
        assert_eq!(check_name("."), Err(NameProblem::BadEnding));
        assert_eq!(check_name(&"あ".repeat(256)), Err(NameProblem::TooLong));
        assert_eq!(check_name(&"あ".repeat(255)), Ok(()));
    }

    #[test]
    fn device_names_are_reserved_with_any_extension() {
        for reserved in [
            "CON", "con.md", "Nul.txt", "COM1", "lpt9.md", "AUX .md", "COM¹",
        ] {
            assert_eq!(
                check_name(reserved),
                Err(NameProblem::Reserved),
                "{reserved}"
            );
        }
        for fine in [
            "CONSOLE.md",
            "CON\u{3000}.md",
            "COM10",
            "COM0",
            "LPT",
            "コン.md",
            "aux-notes.md",
            // Characters of more than one byte where a device name would end.
            "会議メモ.md",
            "a会.md",
            "COM会",
        ] {
            assert_eq!(check_name(fine), Ok(()), "{fine}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_paths_the_shell_reads_as_they_are_reach_it() {
        use std::path::PathBuf;
        let shell = |path: &str| platform::shell_path(Path::new(path));
        assert_eq!(shell(r"C:\v\a.md"), Some(PathBuf::from(r"C:\v\a.md")));
        assert_eq!(
            shell(r"\\?\C:\v\会議.md"),
            Some(PathBuf::from(r"C:\v\会議.md"))
        );
        assert_eq!(
            shell(r"\\?\UNC\server\share\a.md"),
            Some(PathBuf::from(r"\\server\share\a.md"))
        );
        assert_eq!(
            shell(r"\\server\share$\a.md"),
            Some(PathBuf::from(r"\\server\share$\a.md"))
        );
        // Windows would read these as other names, as devices, or as a relative path.
        assert_eq!(shell(r"\\?\C:\v\memo."), None);
        assert_eq!(shell(r"\\?\C:\v\memo \a.md"), None);
        assert_eq!(shell(r"\\?\C:\v\..\a.md"), None);
        assert_eq!(shell(r"\\?\C:\v\NUL.txt"), None);
        assert_eq!(shell(r"\\?\Volume{0}\a.md"), None);
        assert_eq!(
            shell(r"\\?\UNC\?\GLOBALROOT\Device\HarddiskVolume1\a.md"),
            None
        );
        assert_eq!(shell(r"\\?\C:\v\a.md:stream"), None);
        assert_eq!(shell("C:\\v\\a\0b.md"), None);
        assert_eq!(shell(r"\\.\C:\a.md"), None);
        assert_eq!(shell(r"C:a.md"), None);
        assert_eq!(shell(r"v\a.md"), None);
        // A drive or a share is not an item to move.
        assert_eq!(shell(r"\\?\C:\"), None);
        assert_eq!(shell(r"\\server"), None);
        assert_eq!(shell(r"\\?\UNC\server"), None);
    }

    #[test]
    fn typing_over_a_file_name_keeps_its_extension() {
        assert_eq!(stem_len("会議.md", true), "会議".len());
        assert_eq!(stem_len("a.b.txt", true), 3);
        assert_eq!(stem_len("README", true), 6);
        assert_eq!(stem_len(".gitignore", true), 10);
        assert_eq!(stem_len("2026.12", false), 7);
    }

    #[test]
    fn new_names_are_numbered_like_explorer() {
        let taken = ["無題.md", "無題 (2).md"];
        let name = unused_name("無題", Some("md"), |name| taken.contains(&name));
        assert_eq!(name, "無題 (3).md");
        assert_eq!(
            unused_name("新しいフォルダ", None, |_| false),
            "新しいフォルダ"
        );
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("memor-file-ops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn making_an_item_never_replaces_one() {
        let dir = temp_dir("create");
        let file = dir.join("memo.md");
        fs::write(&file, "keep").unwrap();
        let error = create_file(&file).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
        assert_eq!(
            create_dir(&file).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        create_file(&dir.join("new.md")).unwrap();
        assert_eq!(fs::read(dir.join("new.md")).unwrap(), b"");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renaming_never_replaces_an_item_but_may_change_case() {
        let dir = temp_dir("rename");
        let (a, b) = (dir.join("a.md"), dir.join("b.md"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert_eq!(
            rename(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        let upper = dir.join("A.md");
        rename(&a, &upper).unwrap();
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"A.md".to_string()), "{names:?}");
        let folder = dir.join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("inside.md"), "x").unwrap();
        rename(&folder, &dir.join("renamed")).unwrap();
        assert!(dir.join("renamed").join("inside.md").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
