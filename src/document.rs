//! Text encoding, line endings and crash-safe writes for one document.
//!
//! memoR reads and writes UTF-8 only (with or without BOM). Inside the editor every line
//! break is LF; the file's own line ending is remembered and restored on save.
//! Nothing here touches GPUI: callers run these blocking functions on background tasks.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    #[default]
    Crlf,
    Lf,
}

impl LineEnding {
    /// Name shown in the status bar.
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Crlf => "CRLF",
            LineEnding::Lf => "LF",
        }
    }
}

/// A file's text with LF line breaks, plus what is needed to write it back the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    pub bom: bool,
    pub line_ending: LineEnding,
}

#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    /// Not valid UTF-8. Such files are not opened, so a save cannot corrupt them.
    NotUtf8,
    /// A folder, such as one dropped on the window.
    Folder,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Io(error) => write!(f, "{error}"),
            OpenError::NotUtf8 => f.write_str("the file is not valid UTF-8"),
            OpenError::Folder => f.write_str("the path is a folder"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            OpenError::Io(error) => Some(error),
            OpenError::NotUtf8 | OpenError::Folder => None,
        }
    }
}

/// Decodes file bytes. The line ending is whichever of CRLF and lone LF occurs more often
/// (CRLF on a tie); a file without line breaks gets `default_line_ending`. A lone CR (classic
/// Mac) becomes LF too but does not count toward either side.
pub fn decode(bytes: &[u8], default_line_ending: LineEnding) -> Result<Decoded, OpenError> {
    let (bom, body) = match bytes.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    let source = std::str::from_utf8(body).map_err(|_| OpenError::NotUtf8)?;

    let mut text = String::with_capacity(source.len());
    let (mut crlf, mut lf) = (0usize, 0usize);
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    crlf += 1;
                }
                text.push('\n');
            }
            '\n' => {
                lf += 1;
                text.push('\n');
            }
            other => text.push(other),
        }
    }

    let line_ending = if crlf == 0 && lf == 0 {
        default_line_ending
    } else if crlf >= lf {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    };
    Ok(Decoded {
        text,
        bom,
        line_ending,
    })
}

/// Encodes editor text for writing. Any CRLF or lone CR in `text` is treated as one line break.
pub fn encode(text: &str, bom: bool, line_ending: LineEnding) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + if bom { BOM.len() } else { 0 });
    if bom {
        out.extend_from_slice(BOM);
    }
    let newline: &[u8] = match line_ending {
        LineEnding::Crlf => b"\r\n",
        LineEnding::Lf => b"\n",
    };
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' | b'\n' => {
                out.extend_from_slice(&bytes[start..i]);
                out.extend_from_slice(newline);
                // CR LF is a single break.
                i += if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            _ => i += 1,
        }
    }
    out.extend_from_slice(&bytes[start..]);
    out
}

pub fn read_file(path: &Path, default_line_ending: LineEnding) -> Result<Decoded, OpenError> {
    // Windows reports reading a folder as "access denied", which would mislead.
    if fs::metadata(path).map_err(OpenError::Io)?.is_dir() {
        return Err(OpenError::Folder);
    }
    let bytes = fs::read(path).map_err(OpenError::Io)?;
    decode(&bytes, default_line_ending)
}

/// Writes `bytes` to `path` without ever leaving a half-written file: the data goes to a
/// temporary file in the same folder, is flushed to disk, and then replaces `path`.
/// The folder must already exist.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);

    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };

    // Try a few names in case a stale temporary file from a crash is in the way.
    let mut attempt = 0;
    let (temp_path, mut file) = loop {
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let mut name = std::ffi::OsString::from(".");
        name.push(file_name);
        name.push(format!(".memor-{}-{serial}.tmp", std::process::id()));
        let candidate = dir.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 8 => {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    };

    let written = write_and_sync(&mut file, bytes);
    // Close the handle first; Windows cannot rename or delete the file cleanly while it is open.
    drop(file);
    let result = written.and_then(|()| replace(&temp_path, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Renames `from` over `to`. On Windows, `rename` replaces an existing destination
/// (MoveFileEx with MOVEFILE_REPLACE_EXISTING). Antivirus scanners, indexers and sync clients
/// briefly open files they see change, which makes the replace fail with an access or
/// sharing error, so it is retried for a moment (this runs on a background thread).
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let mut delay = std::time::Duration::from_millis(20);
    for _ in 0..5 {
        match fs::rename(from, to) {
            Err(error) if is_transient(&error) => {
                std::thread::sleep(delay);
                delay *= 2;
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}

/// ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION or ERROR_LOCK_VIOLATION.
fn is_transient(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

fn write_and_sync(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(bytes: &[u8]) -> Decoded {
        decode(bytes, LineEnding::Crlf).unwrap()
    }

    #[test]
    fn detects_bom_and_strips_it() {
        let d = decoded(b"\xEF\xBB\xBFabc");
        assert!(d.bom);
        assert_eq!(d.text, "abc");
        assert!(!decoded(b"abc").bom);
    }

    #[test]
    fn picks_the_more_common_line_ending() {
        assert_eq!(decoded(b"a\r\nb\r\n").line_ending, LineEnding::Crlf);
        assert_eq!(decoded(b"a\nb\n").line_ending, LineEnding::Lf);
        assert_eq!(decoded(b"a\r\nb\nc\n").line_ending, LineEnding::Lf);
        assert_eq!(decoded(b"a\r\nb\r\nc\n").line_ending, LineEnding::Crlf);
        // A tie goes to CRLF, the Windows convention.
        assert_eq!(decoded(b"a\r\nb\n").line_ending, LineEnding::Crlf);
    }

    #[test]
    fn uses_the_default_without_line_breaks() {
        assert_eq!(
            decode(b"one line", LineEnding::Lf).unwrap().line_ending,
            LineEnding::Lf
        );
        assert_eq!(
            decode(b"", LineEnding::Crlf).unwrap().line_ending,
            LineEnding::Crlf
        );
    }

    #[test]
    fn normalizes_every_break_to_lf() {
        let d = decoded(b"a\r\nb\nc\rd");
        assert_eq!(d.text, "a\nb\nc\nd");
        // The lone CR counts for neither side: one CRLF against one LF is a tie.
        assert_eq!(d.line_ending, LineEnding::Crlf);
    }

    #[test]
    fn rejects_invalid_utf8() {
        // "あ" in Shift_JIS.
        assert!(matches!(
            decode(b"\x82\xa0", LineEnding::Crlf),
            Err(OpenError::NotUtf8)
        ));
        assert!(matches!(
            decode(b"\xEF\xBB\xBF\xff", LineEnding::Crlf),
            Err(OpenError::NotUtf8)
        ));
    }

    #[test]
    fn keeps_japanese_text() {
        let source = "日本語のメモ\r\n二行目\r\n".as_bytes();
        let d = decoded(source);
        assert_eq!(d.text, "日本語のメモ\n二行目\n");
    }

    #[test]
    fn encode_applies_bom_and_line_ending() {
        assert_eq!(encode("a\nb", false, LineEnding::Crlf), b"a\r\nb");
        assert_eq!(encode("a\nb", false, LineEnding::Lf), b"a\nb");
        assert_eq!(encode("a", true, LineEnding::Lf), b"\xEF\xBB\xBFa");
        // Stray CRs from pasted text still become one break each.
        assert_eq!(encode("a\r\nb\rc", false, LineEnding::Lf), b"a\nb\nc");
        assert_eq!(encode("a\r\nb\rc", false, LineEnding::Crlf), b"a\r\nb\r\nc");
    }

    #[test]
    fn round_trips_to_the_same_bytes() {
        let samples: [&[u8]; 6] = [
            b"",
            b"plain",
            "メモ\r\n二行目\r\n".as_bytes(),
            "メモ\n二行目\n".as_bytes(),
            // BOM, "メモ", CRLF.
            b"\xEF\xBB\xBF\xE3\x83\xA1\xE3\x83\xA2\r\n",
            b"\n\n\n",
        ];
        for bytes in samples {
            let d = decode(bytes, LineEnding::Lf).unwrap();
            assert_eq!(encode(&d.text, d.bom, d.line_ending), bytes, "{bytes:?}");
        }
    }

    #[test]
    fn write_atomic_creates_and_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("メモ.txt");
        write_atomic(&path, b"first").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        // Only the target remains: no temporary files are left behind.
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn write_atomic_fails_cleanly_without_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("a.txt");
        assert!(write_atomic(&path, b"x").is_err());
        assert!(!dir.path().join("missing").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn read_file_reports_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let result = read_file(&dir.path().join("none.txt"), LineEnding::Crlf);
        assert!(matches!(result, Err(OpenError::Io(e)) if e.kind() == io::ErrorKind::NotFound));
    }

    #[test]
    fn read_file_names_folders_as_such() {
        let dir = tempfile::tempdir().unwrap();
        let result = read_file(dir.path(), LineEnding::Crlf);
        assert!(matches!(result, Err(OpenError::Folder)));
    }
}
