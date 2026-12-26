//! Read-only Vault operations. Call the directory readers off the UI thread.

use std::cmp::Ordering;
use std::fs::{self, Metadata};
use std::io;
use std::path::{self, Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ignore::gitignore::Gitignore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
}

/// Which files are listed: those with one of these extensions, so that images, PDFs and the
/// like, which memoR cannot open, do not bury the notes. Folders are always listed, as
/// finding out what is in them would mean reading them all.
#[derive(Clone, Debug)]
pub struct FileFilter {
    /// Without the period, in lower case. `None` lists every file.
    extensions: Option<Arc<[String]>>,
}

impl FileFilter {
    /// `extensions` as written in config.toml: `md`, `.md` and `*.md` mean the same, and `*`
    /// lists every file.
    pub fn new(extensions: &[String]) -> Self {
        let all = extensions.iter().any(|extension| Self::is_all(extension));
        let extensions: Vec<String> = extensions
            .iter()
            .map(|extension| Self::bare(extension).to_lowercase())
            .filter(|extension| !extension.is_empty())
            .collect();
        Self {
            extensions: (!all).then(|| extensions.into()),
        }
    }

    /// Whether `extension` names nothing: not an extension, and not every file either.
    pub fn is_blank(extension: &str) -> bool {
        !Self::is_all(extension) && Self::bare(extension).is_empty()
    }

    pub fn is_all(extension: &str) -> bool {
        matches!(extension.trim(), "*" | "*.*")
    }

    fn bare(extension: &str) -> &str {
        extension.trim().trim_start_matches(['*', '.'])
    }

    pub fn shows(&self, file: &Path) -> bool {
        let Some(extensions) = &self.extensions else {
            return true;
        };
        file.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extensions.contains(&extension.to_lowercase()))
    }

    /// Whether some files may be left out.
    pub fn is_partial(&self) -> bool {
        self.extensions.is_some()
    }
}

// Load only this directory's rules. In particular, never consult Git config,
// .git/info/exclude, .ignore or a .gitignore symlink pointing out of the Vault.
fn add_rules(dir: &Path, rules: &mut Vec<Gitignore>) {
    let file = dir.join(".gitignore");
    if fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
        let (matcher, _) = Gitignore::new(file);
        if !matcher.is_empty() {
            rules.push(matcher);
        }
    }
}

fn visible_kind(path: &Path, metadata: &Metadata, rules: &[Gitignore]) -> Option<EntryKind> {
    if path.file_name()?.as_encoded_bytes().starts_with(b".") {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0 {
            return None;
        }
    }
    // DirEntry::metadata and symlink_metadata both describe the link itself.
    let kind = if metadata.is_dir() {
        EntryKind::Dir
    } else if metadata.is_file() {
        EntryKind::File
    } else {
        return None;
    };
    // A nearer .gitignore can explicitly re-include an entry with '!'.
    for matcher in rules.iter().rev() {
        match matcher.matched(path, metadata.is_dir()) {
            ignore::Match::Ignore(_) => return None,
            ignore::Match::Whitelist(_) => break,
            ignore::Match::None => {}
        }
    }
    Some(kind)
}

/// List just one level, loading the same rules a scan would encounter on the way.
pub fn list_dir(root: &Path, dir: &Path, filter: &FileFilter) -> io::Result<Vec<TreeEntry>> {
    let dir = path::absolute(dir)?;
    let entries = fs::read_dir(&dir)?;
    let mut rules = Vec::new();
    // Use the spelling of dir even if root differs in case or has a verbatim
    // prefix. Never search ancestors above the supplied root.
    let components = parts(&dir);
    let depth = root_len(root, &components).map_or(0, |n| components.len() - n);
    let ancestors: Vec<_> = dir.ancestors().take(depth + 1).collect();
    for (level, ancestor) in ancestors.into_iter().rev().enumerate() {
        if level > 0 {
            let Ok(metadata) = fs::symlink_metadata(ancestor) else {
                return Ok(Vec::new());
            };
            if visible_kind(ancestor, &metadata, &rules) != Some(EntryKind::Dir) {
                return Ok(Vec::new());
            }
        }
        add_rules(ancestor, &mut rules);
    }

    let mut result = Vec::new();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if let Some(kind) = visible_kind(&path, &metadata, &rules)
            && (kind == EntryKind::Dir || filter.shows(&path))
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            result.push((name.to_lowercase(), TreeEntry { name, path, kind }));
        }
    }
    result.sort_unstable_by(|(left, a), (right, b)| {
        (a.kind == EntryKind::File)
            .cmp(&(b.kind == EntryKind::File))
            .then_with(|| natural_cmp(left, right))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(result.into_iter().map(|(_, entry)| entry).collect())
}

/// Orders paths relative to the Vault root (`/` between folders) as the tree lists them:
/// at each level folders come before files, then names in the tree's order.
pub fn tree_order(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.split('/').peekable(), b.split('/').peekable());
    loop {
        match (left.next(), right.next()) {
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => {
                let (x_folder, y_folder) = (left.peek().is_some(), right.peek().is_some());
                return y_folder
                    .cmp(&x_folder)
                    .then_with(|| natural_cmp(&x.to_lowercase(), &y.to_lowercase()))
                    .then_with(|| x.cmp(y));
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

// Compare digit runs by magnitude without converting them to fixed-size integers.
fn natural_cmp(mut a: &str, mut b: &str) -> Ordering {
    fn number(s: &str) -> (&str, &str) {
        let (digits, rest) = s.split_at(s.bytes().take_while(u8::is_ascii_digit).count());
        (digits.trim_start_matches('0'), rest)
    }

    while let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) {
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let (left, rest_a) = number(a);
            let (right, rest_b) = number(b);
            a = rest_a;
            b = rest_b;
            left.len().cmp(&right.len()).then_with(|| left.cmp(right))
        } else {
            a = &a[x.len_utf8()..];
            b = &b[y.len_utf8()..];
            x.cmp(&y)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// Depth-first, with cancellation between directory entries, even excluded ones.
pub fn scan_files(
    root: &Path,
    filter: &FileFilter,
    cancel: &AtomicBool,
    limit: usize,
) -> Vec<String> {
    scan_until(root, filter, limit, || cancel.load(Relaxed))
}

fn scan_until(
    root: &Path,
    filter: &FileFilter,
    limit: usize,
    mut cancelled: impl FnMut() -> bool,
) -> Vec<String> {
    let mut files = Vec::new();
    // The root may itself be a link the user chose, as the tree allows; links inside it
    // are still skipped.
    if limit == 0 || cancelled() || !fs::metadata(root).is_ok_and(|m| m.is_dir()) {
        return files;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return files;
    };
    let mut rules = Vec::new();
    // Each frame remembers how many matchers to keep when leaving the directory.
    let mut stack = vec![(entries, 0)];
    add_rules(root, &mut rules);
    while files.len() < limit && !cancelled() {
        let Some((entries, inherited)) = stack.last_mut() else {
            break;
        };
        let Some(entry) = entries.next() else {
            rules.truncate(*inherited);
            stack.pop();
            continue;
        };
        let Ok(entry) = entry else { continue };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        match visible_kind(&path, &metadata, &rules) {
            Some(EntryKind::Dir) => {
                if let Ok(children) = fs::read_dir(&path) {
                    stack.push((children, rules.len()));
                    add_rules(&path, &mut rules);
                }
            }
            Some(EntryKind::File) if filter.shows(&path) => {
                if let Ok(relative) = path.strip_prefix(root) {
                    let name = relative.to_string_lossy();
                    files.push(if cfg!(windows) {
                        name.replace('\\', "/")
                    } else {
                        name.into_owned()
                    });
                }
            }
            Some(EntryKind::File) | None => {}
        }
    }
    files
}

fn parts(path: &Path) -> Vec<String> {
    let absolute = path::absolute(path);
    absolute
        .as_deref()
        .unwrap_or(path)
        .components()
        .filter_map(|part| {
            Some(match part {
                Component::RootDir | Component::CurDir => return None,
                Component::Prefix(prefix) => match prefix.kind() {
                    Prefix::VerbatimDisk(drive) => format!("{}:", char::from(drive)),
                    Prefix::VerbatimUNC(server, share) => {
                        format!(
                            r"\\{}\{}",
                            server.to_string_lossy(),
                            share.to_string_lossy()
                        )
                    }
                    Prefix::Verbatim(name) => name.to_string_lossy().into_owned(),
                    _ => prefix.as_os_str().to_string_lossy().into_owned(),
                },
                _ => part.as_os_str().to_string_lossy().into_owned(),
            })
        })
        .collect()
}

fn root_len(root: &Path, components: &[String]) -> Option<usize> {
    let base = parts(root);
    let prefix = components.get(..base.len())?;
    base.iter()
        .zip(prefix)
        .all(|(a, b)| a == b || a.to_lowercase() == b.to_lowercase())
        .then_some(base.len())
}

/// Compare whole components without changing the spelling shown to the user.
pub fn breadcrumb(root: Option<&Path>, file: &Path) -> Vec<String> {
    let mut components = parts(file);
    if let Some(n) = root.and_then(|root| root_len(root, &components)) {
        components.drain(..n);
    }
    components
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn all() -> FileFilter {
        FileFilter::new(&["*".into()])
    }

    fn names(root: &Path, dir: &Path) -> Vec<String> {
        list_dir(root, dir, &all())
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect()
    }

    fn scan(root: &Path) -> Vec<String> {
        let mut files = scan_files(root, &all(), &AtomicBool::new(false), usize::MAX);
        files.sort();
        files
    }

    #[test]
    fn only_the_chosen_kinds_of_file_are_listed() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("photos.d")).unwrap();
        for name in [
            "a.md",
            "B.TXT",
            "c.png",
            "README",
            "photos.d/d.jpg",
            "photos.d/e.md",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        let filter = FileFilter::new(&["md".into(), ".txt".into()]);
        let listed: Vec<_> = list_dir(root, root, &filter)
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(listed, ["photos.d", "a.md", "B.TXT"]);
        let mut files = scan_files(root, &filter, &AtomicBool::new(false), usize::MAX);
        files.sort();
        assert_eq!(files, ["B.TXT", "a.md", "photos.d/e.md"]);
        // The limit counts only the files listed.
        assert_eq!(
            scan_files(root, &filter, &AtomicBool::new(false), 3).len(),
            3
        );

        assert!(FileFilter::new(&["*.md".into()]).shows(Path::new("a.md")));
        assert!(!FileFilter::new(&["*.md".into()]).shows(Path::new("a.txt")));
        assert!(all().shows(Path::new("README")));
        // A blank among them does not list everything.
        let filter = FileFilter::new(&["md".into(), "".into(), ".".into()]);
        assert!(filter.shows(Path::new("a.md")) && !filter.shows(Path::new("a.png")));
    }

    #[test]
    fn lists_one_level_in_natural_order_with_directories_first() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        for folder in ["z10", "Z2", ".cache"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        for name in [
            "z10/child",
            "2.md",
            "10.md",
            "a10",
            "A20",
            "A2",
            "a02",
            ".hidden",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        let entries = list_dir(root, root, &all()).unwrap();
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["Z2", "z10", "2.md", "10.md", "A2", "a02", "a10", "A20"]
        );
        for (i, entry) in entries.iter().enumerate() {
            assert_eq!(entry.path, root.join(&entry.name));
            assert!(entry.path.is_absolute());
            assert_eq!(
                entry.kind,
                if i < 2 {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                }
            );
        }
        assert!(list_dir(root, &root.join("missing"), &all()).is_err());
        assert_eq!(
            natural_cmp("資料2", "資料100000000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn tree_and_scan_obey_only_local_gitignores_without_a_repository() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("vault");
        let dir = root.join("notes/2026");
        fs::create_dir_all(&dir).unwrap();
        fs::write(tmp.path().join(".gitignore"), "visible.md\n").unwrap();
        fs::write(
            root.join(".gitignore"),
            "*.tmp\n/notes/2026/root.md\nbuild/\n",
        )
        .unwrap();
        fs::write(
            root.join("notes/.gitignore"),
            "/2026/middle.md\n!keep.tmp\n",
        )
        .unwrap();
        fs::write(dir.join(".gitignore"), "local.md\n").unwrap();
        fs::write(root.join(".ignore"), "*.md\n").unwrap();
        for file in [
            "root.md",
            "middle.md",
            "local.md",
            "x.tmp",
            "keep.tmp",
            "visible.md",
            ".secret",
        ] {
            fs::write(dir.join(file), "").unwrap();
        }
        for folder in ["build", ".hidden"] {
            fs::create_dir(dir.join(folder)).unwrap();
            fs::write(dir.join(folder).join("child.md"), "").unwrap();
            assert!(names(&root, &dir.join(folder)).is_empty());
        }
        fs::write(root.join("keep.tmp"), "").unwrap();
        assert_eq!(names(&root, &root), ["notes"]);
        assert_eq!(names(&root, &dir), ["keep.tmp", "visible.md"]);
        assert_eq!(
            scan(&root),
            ["notes/2026/keep.tmp", "notes/2026/visible.md"]
        );
    }

    #[test]
    fn scan_stops_at_limit_or_cancellation_and_preserves_partial_results() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        for file in ["a", "b", "c"] {
            fs::write(root.join(file), "").unwrap();
        }
        let cancel = AtomicBool::new(false);
        assert!(scan_files(root, &all(), &cancel, 0).is_empty());
        assert_eq!(scan_files(root, &all(), &cancel, 2).len(), 2);
        cancel.store(true, Relaxed);
        assert!(scan_files(root, &all(), &cancel, 10).is_empty());

        // Interrupt after opening the directory and processing its first entry,
        // without relying on thread scheduling or sleeps.
        let mut polls = 0;
        let partial = scan_until(root, &all(), 10, || {
            polls += 1;
            polls > 2
        });
        assert_eq!(partial.len(), 1);
        assert!(root.join(&partial[0]).is_file());
    }

    #[cfg(windows)]
    #[test]
    fn windows_hidden_attribute_also_excludes_non_dot_names() {
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .attributes(0x2)
            .open(root.join("hidden.md"))
            .unwrap();
        fs::write(root.join("normal.md"), "").unwrap();
        assert_eq!(names(root, root), ["normal.md"]);
        assert_eq!(scan(root), ["normal.md"]);
    }

    #[test]
    fn directory_symlinks_do_not_escape_the_vault() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("vault");
        let outside = tmp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("outside.md"), "").unwrap();
        let link = root.join("link");
        #[cfg(windows)]
        {
            // Creating symlinks requires Developer Mode or a specific privilege.
            if let Err(err) = std::os::windows::fs::symlink_dir(&outside, &link) {
                if err.raw_os_error() == Some(1314) {
                    eprintln!("Skipping symlink assertions: {err}");
                    return;
                }
                panic!("{err}");
            }
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(scan(&root).is_empty());
        assert!(names(&root, &root).is_empty());
        // A link chosen as the root itself is followed, by the tree and the scan alike.
        assert_eq!(scan(&link), ["outside.md"]);
        assert_eq!(names(&link, &link), ["outside.md"]);
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_followed_only_as_the_root() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("vault");
        let outside = tmp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("outside.md"), "").unwrap();
        // Junctions need no privilege, unlike directory symlinks.
        let junction = |link: &Path| {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(&outside)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
        };
        junction(&root.join("inside"));
        let root_link = tmp.path().join("vault-link");
        junction(&root_link);
        assert!(scan(&root).is_empty());
        assert!(names(&root, &root).is_empty());
        assert_eq!(scan(&root_link), ["outside.md"]);
        assert_eq!(names(&root_link, &root_link), ["outside.md"]);
    }

    #[test]
    fn breadcrumb_compares_whole_components_and_preserves_case() {
        let root = Path::new("Vault");
        let file = Path::new("VAULT/Notes/2026/todo.md");
        assert_eq!(breadcrumb(Some(root), file), ["Notes", "2026", "todo.md"]);
        let outside = Path::new("Vault-other/a.txt");
        assert_eq!(breadcrumb(Some(root), outside), breadcrumb(None, outside));
    }

    #[cfg(windows)]
    #[test]
    fn breadcrumb_handles_drives_and_verbatim_windows_paths() {
        let root = Path::new(r"C:\Vault");
        let file = Path::new(r"\\?\C:\VAULT\notes\a.txt");
        assert_eq!(breadcrumb(Some(root), file), ["notes", "a.txt"]);
        assert_eq!(breadcrumb(None, file), ["C:", "VAULT", "notes", "a.txt"]);
        assert_eq!(
            breadcrumb(Some(root), Path::new(r"D:\Vault\a.txt")),
            ["D:", "Vault", "a.txt"]
        );
        assert_eq!(
            breadcrumb(
                Some(Path::new(r"\\server\share\Vault")),
                Path::new(r"\\?\UNC\server\share\vault\a.txt")
            ),
            ["a.txt"]
        );
    }

    #[test]
    fn scanned_paths_sort_as_the_tree_lists_them() {
        let mut paths = vec![
            "z.md",
            "a.md",
            "読書/本のメモ 10.md",
            "読書/本のメモ 9.md",
            "2026/12/b.md",
            "2026/a.md",
            "B/x.md",
        ];
        paths.sort_by(|a, b| tree_order(a, b));
        assert_eq!(
            paths,
            vec![
                "2026/12/b.md",
                "2026/a.md",
                "B/x.md",
                "読書/本のメモ 9.md",
                "読書/本のメモ 10.md",
                "a.md",
                "z.md",
            ]
        );
    }
}
