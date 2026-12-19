//! Text encodings, line endings and crash-safe writes for one document.
//!
//! A file is read as UTF-8 (with or without BOM), UTF-16 (with a BOM), Shift_JIS or EUC-JP,
//! and written back in the same encoding unless the user picks another. Inside the editor
//! every line break is LF; the file's own line ending is remembered and restored on save.
//! Nothing here touches GPUI: callers run these blocking functions on background tasks.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use encoding_rs::{EUC_JP, EncoderResult, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE};

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const UTF16LE_BOM: &[u8] = &[0xFF, 0xFE];
const UTF16BE_BOM: &[u8] = &[0xFE, 0xFF];
/// The save confirmation names at most this many characters that the encoding cannot hold.
const UNENCODABLE_SHOWN: usize = 5;

/// How a document's text is stored as bytes. Shift_JIS is Windows' code page 932, what
/// Notepad calls ANSI on Japanese Windows (encoding_rs follows the WHATWG Encoding Standard,
/// whose Shift_JIS is that code page).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    ShiftJis,
    EucJp,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    /// Every encoding, in the order the encoding list shows them.
    pub const ALL: [Encoding; 6] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::ShiftJis,
        Encoding::EucJp,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
    ];

    /// Name shown in the status bar and the encoding list.
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::ShiftJis => "Shift_JIS",
            Encoding::EucJp => "EUC-JP",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
        }
    }

    /// Reopening keeps a UTF-8 file's BOM whichever UTF-8 is picked, so the encoding list
    /// offers only one of them for reopening.
    pub fn reopenable(self) -> bool {
        self != Encoding::Utf8Bom
    }

    /// Written before the text. UTF-16 always gets one, so the file can be told apart.
    fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8Bom => UTF8_BOM,
            Encoding::Utf16Le => UTF16LE_BOM,
            Encoding::Utf16Be => UTF16BE_BOM,
            Encoding::Utf8 | Encoding::ShiftJis | Encoding::EucJp => &[],
        }
    }

    fn codec(self) -> &'static encoding_rs::Encoding {
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => UTF_8,
            Encoding::ShiftJis => SHIFT_JIS,
            Encoding::EucJp => EUC_JP,
            Encoding::Utf16Le => UTF_16LE,
            Encoding::Utf16Be => UTF_16BE,
        }
    }
}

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
    pub encoding: Encoding,
    pub line_ending: LineEnding,
    /// Some bytes did not decode and became U+FFFD, so saving would lose them.
    pub lossy: bool,
    /// The file as it was read; `None` for bytes that did not come from a file.
    pub stamp: Option<FileStamp>,
}

/// A file as memoR last read or wrote it, to tell later whether another program has changed
/// it since. The bytes are what counts: a new modified time alone (a sync client touching
/// the file, an editor saving it unchanged) is not a change. The time and size only spare
/// reading the file again when neither has moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileStamp {
    /// Last write time in nanoseconds since the Unix epoch; 0 if the system gave none.
    pub modified: u64,
    pub len: u64,
    /// FNV-1a of the bytes, which stays the same across Rust versions, as a hash kept in
    /// the session must.
    pub hash: u64,
}

impl FileStamp {
    fn new(metadata: &fs::Metadata, bytes: &[u8]) -> Self {
        Self {
            modified: modified_nanos(metadata),
            len: bytes.len() as u64,
            hash: fnv1a(bytes),
        }
    }

    /// Whether both stamps describe the same bytes.
    pub fn same_bytes(&self, other: &FileStamp) -> bool {
        self.len == other.len && self.hash == other.hash
    }
}

fn modified_nanos(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| {
            u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
        })
}

pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What is at a file's path now, compared with a [`FileStamp`] taken earlier.
#[derive(Debug)]
pub enum DiskState {
    /// The same bytes, possibly with a new modified time.
    Same(FileStamp),
    /// Other bytes, which are given so the file need not be read twice.
    Changed(FileStamp, Vec<u8>),
    /// Nothing is there, or a folder is.
    Missing,
}

/// Compares a file with how it was when `known` was taken. The file is read only when its
/// modified time or size has moved, which suits a quick look at every open file. Before
/// overwriting a file, use [`verify`].
pub fn probe(path: &Path, known: &FileStamp) -> io::Result<DiskState> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => return Ok(DiskState::Missing),
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(DiskState::Missing),
        Err(error) => return Err(error),
    };
    // A file system without modified times gives 0, which says nothing.
    if known.modified != 0
        && modified_nanos(&metadata) == known.modified
        && metadata.len() == known.len
    {
        return Ok(DiskState::Same(*known));
    }
    compare(read_stamped(path), known)
}

/// Compares a file's bytes with `known`, always reading them: a program can change a file
/// and keep its size and modified time. A read that fails for a moment (an antivirus scanner
/// holding the file) is tried again.
pub fn verify(path: &Path, known: &FileStamp) -> io::Result<DiskState> {
    if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(DiskState::Missing);
    }
    compare(retry_transient(|| read_stamped(path)), known)
}

/// The stamp of the file at `path` as it is now, read in full; `None` if there is no file.
pub fn stamp_of(path: &Path) -> io::Result<Option<FileStamp>> {
    if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(None);
    }
    match retry_transient(|| read_stamped(path)) {
        Ok((stamp, _)) => Ok(Some(stamp)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn compare(read: io::Result<(FileStamp, Vec<u8>)>, known: &FileStamp) -> io::Result<DiskState> {
    let (stamp, bytes) = match read {
        Ok(read) => read,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(DiskState::Missing),
        Err(error) => return Err(error),
    };
    Ok(if stamp.same_bytes(known) {
        DiskState::Same(stamp)
    } else {
        DiskState::Changed(stamp, bytes)
    })
}

/// Reads a file's bytes with a stamp taken from the same open handle, so the stamp never
/// describes newer bytes than the ones read. (A writer racing the read leaves the stamp
/// older, which only makes the next check read the file again.)
fn read_stamped(path: &Path) -> io::Result<(FileStamp, Vec<u8>)> {
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.read_to_end(&mut bytes)?;
    Ok((FileStamp::new(&metadata, &bytes), bytes))
}

#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    /// Has NUL bytes without a UTF-16 BOM, so it is most likely not text. Such files are not
    /// opened, so a save cannot corrupt them.
    NotText,
    /// A folder, such as one dropped on the window.
    Folder,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Io(error) => write!(f, "{error}"),
            OpenError::NotText => f.write_str("the file is not text"),
            OpenError::Folder => f.write_str("the path is a folder"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            OpenError::Io(error) => Some(error),
            OpenError::NotText | OpenError::Folder => None,
        }
    }
}

/// The text has characters that the chosen encoding cannot hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unencodable {
    /// The first few such characters, each once, in the order they appear.
    pub chars: Vec<char>,
}

/// Decodes file bytes, guessing the encoding: a BOM names it; otherwise valid UTF-8 is
/// UTF-8 and valid Shift_JIS is Shift_JIS. Bytes that are neither are read as whichever of
/// the two loses fewer characters, and the result is marked `lossy`.
///
/// The line ending is whichever of CRLF and lone LF occurs more often (CRLF on a tie); a file
/// without line breaks gets `default_line_ending`. A lone CR (classic Mac) becomes LF too but
/// does not count toward either side.
pub fn decode(bytes: &[u8], default_line_ending: LineEnding) -> Result<Decoded, OpenError> {
    let (encoding, text, lossy) = detect(bytes)?;
    let (text, line_ending) = to_lf(&text, default_line_ending);
    Ok(Decoded {
        text,
        encoding,
        line_ending,
        lossy,
        stamp: None,
    })
}

/// Decodes file bytes in an encoding the user picked. A BOM of that encoding is dropped, and
/// a UTF-8 BOM makes the result [`Encoding::Utf8Bom`] so that saving keeps it.
///
/// As in [`decode`], bytes without a BOM that contain NUL are not text, unless the picked
/// encoding is UTF-16; otherwise a file replaced by a binary one would open as text.
pub fn decode_as(
    bytes: &[u8],
    encoding: Encoding,
    default_line_ending: LineEnding,
) -> Result<Decoded, OpenError> {
    let encoding = match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom if bytes.starts_with(UTF8_BOM) => Encoding::Utf8Bom,
        Encoding::Utf8 | Encoding::Utf8Bom => Encoding::Utf8,
        other => other,
    };
    let utf16 = matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be);
    let has_bom = [UTF8_BOM, UTF16LE_BOM, UTF16BE_BOM]
        .iter()
        .any(|bom| bytes.starts_with(bom));
    if !utf16 && !has_bom && bytes.contains(&0) {
        return Err(OpenError::NotText);
    }
    let body = bytes.strip_prefix(encoding.bom()).unwrap_or(bytes);
    let (text, lossy) = encoding.codec().decode_without_bom_handling(body);
    let (text, line_ending) = to_lf(&text, default_line_ending);
    Ok(Decoded {
        text,
        encoding,
        line_ending,
        lossy,
        stamp: None,
    })
}

fn detect(bytes: &[u8]) -> Result<(Encoding, String, bool), OpenError> {
    let with_bom = [
        (UTF8_BOM, Encoding::Utf8Bom),
        (UTF16LE_BOM, Encoding::Utf16Le),
        (UTF16BE_BOM, Encoding::Utf16Be),
    ];
    for (bom, encoding) in with_bom {
        if let Some(body) = bytes.strip_prefix(bom) {
            let (text, lossy) = encoding.codec().decode_without_bom_handling(body);
            return Ok((encoding, text.into_owned(), lossy));
        }
    }
    // Text has no NUL bytes; UTF-16, which has many, was recognized by its BOM above.
    if bytes.contains(&0) {
        return Err(OpenError::NotText);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok((Encoding::Utf8, text.to_owned(), false));
    }
    if let Some(text) = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes) {
        return Ok((Encoding::ShiftJis, text.into_owned(), false));
    }
    let (utf8, _) = UTF_8.decode_without_bom_handling(bytes);
    let (shift_jis, _) = SHIFT_JIS.decode_without_bom_handling(bytes);
    let replaced = |text: &str| {
        text.chars()
            .filter(|&ch| ch == char::REPLACEMENT_CHARACTER)
            .count()
    };
    // A U+FFFD written in the file (EF BF BD) is text, not bytes that failed to decode.
    // Shift_JIS has no code for U+FFFD, so there every one of them is a failure.
    let written = bytes
        .windows(3)
        .filter(|&bytes| bytes == "\u{FFFD}".as_bytes())
        .count();
    Ok(
        if replaced(&utf8).saturating_sub(written) < replaced(&shift_jis) {
            (Encoding::Utf8, utf8.into_owned(), true)
        } else {
            (Encoding::ShiftJis, shift_jis.into_owned(), true)
        },
    )
}

/// Turns every line break into LF and says which line ending the text used.
fn to_lf(source: &str, default_line_ending: LineEnding) -> (String, LineEnding) {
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
    (text, line_ending)
}

/// Encodes editor text for writing. Any CRLF or lone CR in `text` is treated as one line
/// break. Fails, naming the characters, when `encoding` cannot hold all of the text, or would
/// turn some of it into other characters; U+FFFD, which stands for bytes that did not decode,
/// becomes `?` instead.
pub fn encode(
    text: &str,
    encoding: Encoding,
    line_ending: LineEnding,
) -> Result<Vec<u8>, Unencodable> {
    let text = with_line_ending(text, line_ending);
    let bom = encoding.bom();
    let mut out = Vec::with_capacity(bom.len() + text.len());
    out.extend_from_slice(bom);
    match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => out.extend_from_slice(text.as_bytes()),
        // encoding_rs only decodes UTF-16; the standard library writes it.
        Encoding::Utf16Le => out.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
        Encoding::Utf16Be => out.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
        Encoding::ShiftJis | Encoding::EucJp => encode_legacy(encoding.codec(), &text, &mut out)?,
    }
    Ok(out)
}

fn encode_legacy(
    codec: &'static encoding_rs::Encoding,
    text: &str,
    out: &mut Vec<u8>,
) -> Result<(), Unencodable> {
    let mut encoder = codec.new_encoder();
    let start = out.len();
    let room = encoder
        .max_buffer_length_from_utf8_without_replacement(text.len())
        .unwrap_or(text.len());
    out.resize(start + room, 0);
    let (mut read, mut written) = (0, start);
    let mut missing = Vec::new();
    loop {
        let (result, read_now, written_now) =
            encoder.encode_from_utf8_without_replacement(&text[read..], &mut out[written..], true);
        read += read_now;
        written += written_now;
        match result {
            EncoderResult::InputEmpty => break,
            // Not expected with the room asked for above, but harmless.
            EncoderResult::OutputFull => out.resize(out.len() * 2 + 16, 0),
            // The character has been read; carry on after it.
            EncoderResult::Unmappable(ch) => {
                let substitute = if ch == char::REPLACEMENT_CHARACTER {
                    // U+FFFD marks bytes that did not decode, which are gone already. It is
                    // written as `?`, as Windows writes characters that a code page lacks.
                    Some(vec![b'?'])
                } else if codec == SHIFT_JIS {
                    user_defined_sjis(ch).map(Vec::from)
                } else {
                    None
                };
                if let Some(bytes) = substitute {
                    if out.len() < written + bytes.len() {
                        out.resize(written + bytes.len(), 0);
                    }
                    out[written..written + bytes.len()].copy_from_slice(&bytes);
                    written += bytes.len();
                } else if missing.len() < UNENCODABLE_SHOWN && !missing.contains(&ch) {
                    missing.push(ch);
                }
            }
        }
    }
    if missing.is_empty() {
        out.truncate(written);
        // Some characters are written as others: U+00A5 YEN SIGN as 0x5C, which reads back as
        // a backslash, and U+2212 MINUS SIGN as the full-width hyphen-minus. Saving would
        // change them without a word, so they count as characters the encoding lacks. Every
        // character was written as one that reads back alone, so the two line up.
        let (read_back, _) = codec.decode_without_bom_handling(&out[start..]);
        for (wrote, read) in text.chars().zip(read_back.chars()) {
            if wrote != read
                && wrote != char::REPLACEMENT_CHARACTER
                && missing.len() < UNENCODABLE_SHOWN
                && !missing.contains(&wrote)
            {
                missing.push(wrote);
            }
        }
    }
    if !missing.is_empty() {
        return Err(Unencodable { chars: missing });
    }
    Ok(())
}

/// Shift_JIS bytes for a character of Windows' user-defined area (0xF040 to 0xF9FC). The
/// Encoding Standard reads that area as U+E000 to U+E757 but does not write it back, while
/// Windows does both, so files with such characters would otherwise not save as they came.
fn user_defined_sjis(ch: char) -> Option<[u8; 2]> {
    let index = u32::from(ch)
        .checked_sub(0xE000)
        .filter(|&index| index < 10 * 188)?;
    let (lead, trail) = (index / 188, index % 188);
    // Trail bytes run from 0x40 to 0xFC, skipping 0x7F.
    let trail = if trail < 0x3F {
        trail + 0x40
    } else {
        trail + 0x41
    };
    Some([0xF0 + lead as u8, trail as u8])
}

/// Writes every line break in `text` as `line_ending`.
fn with_line_ending(text: &str, line_ending: LineEnding) -> String {
    let newline = match line_ending {
        LineEnding::Crlf => "\r\n",
        LineEnding::Lf => "\n",
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // CR and LF are ASCII, so splitting at them never cuts a character.
    while let Some(at) = rest.find(['\r', '\n']) {
        out.push_str(&rest[..at]);
        out.push_str(newline);
        // CR LF is a single break.
        let width = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = &rest[at + width..];
    }
    out.push_str(rest);
    out
}

/// Reads a file, guessing its encoding, or in `encoding` when one is given.
pub fn read_file(
    path: &Path,
    encoding: Option<Encoding>,
    default_line_ending: LineEnding,
) -> Result<Decoded, OpenError> {
    // Windows reports reading a folder as "access denied", which would mislead.
    if fs::metadata(path).map_err(OpenError::Io)?.is_dir() {
        return Err(OpenError::Folder);
    }
    let (stamp, bytes) = read_stamped(path).map_err(OpenError::Io)?;
    decode_file(&bytes, stamp, encoding, default_line_ending)
}

/// Decodes bytes read from a file, guessing the encoding unless one is given.
pub fn decode_file(
    bytes: &[u8],
    stamp: FileStamp,
    encoding: Option<Encoding>,
    default_line_ending: LineEnding,
) -> Result<Decoded, OpenError> {
    let mut decoded = match encoding {
        Some(encoding) => decode_as(bytes, encoding, default_line_ending),
        None => decode(bytes, default_line_ending),
    }?;
    decoded.stamp = Some(stamp);
    Ok(decoded)
}

/// Writes `bytes` to `path` without ever leaving a half-written file: the data goes to a
/// temporary file in the same folder, is flushed to disk, and then replaces `path`.
/// The folder must already exist. Returns the stamp of the written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<FileStamp> {
    write_atomic_guarded(path, bytes, || Ok::<(), std::convert::Infallible>(())).map_err(|error| {
        match error {
            GuardedWriteError::Io(error) => error,
            GuardedWriteError::Refused(never) => match never {},
        }
    })
}

/// Why [`write_atomic_guarded`] did not replace the file.
#[derive(Debug)]
pub enum GuardedWriteError<E> {
    Io(io::Error),
    /// The guard refused.
    Refused(E),
}

impl<E> From<io::Error> for GuardedWriteError<E> {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// [`write_atomic`], asking `guard` whether `path` may still be replaced at the last moment:
/// after the new bytes are on disk and right before each attempt to swap them in. Another
/// program then has the least time to change the file unseen.
pub fn write_atomic_guarded<E>(
    path: &Path,
    bytes: &[u8],
    guard: impl FnMut() -> Result<(), E>,
) -> Result<FileStamp, GuardedWriteError<E>> {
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
        // A long name would make the temporary one longer than a name may be (255 UTF-16
        // units), so it is left out; the file is found by memoR's mark anyway. Its byte
        // count is never below its UTF-16 count.
        if file_name.len() <= 200 {
            name.push(file_name);
        }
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
            Err(error) => return Err(GuardedWriteError::Io(error)),
        }
    };

    let written = write_and_sync(&mut file, bytes);
    // Close the handle first; Windows cannot rename or delete the file cleanly while it is open.
    drop(file);
    // The stamp is taken from the temporary file, which no other program writes, once no
    // handle is open (Windows settles the modified time when the last writer closes). Renaming
    // keeps the modified time, so this is the stamp of `path` from then on.
    let result = written
        .and_then(|()| fs::metadata(&temp_path))
        .map(|metadata| FileStamp::new(&metadata, bytes))
        .map_err(GuardedWriteError::Io)
        .and_then(|stamp| replace(&temp_path, path, guard).map(|()| stamp));
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Renames `from` over `to`, if `guard` agrees each time. On Windows, `rename` replaces an
/// existing destination (MoveFileEx with MOVEFILE_REPLACE_EXISTING). Antivirus scanners,
/// indexers and sync clients briefly open files they see change, which makes the replace
/// fail with an access or sharing error, so it is retried for a moment (this runs on a
/// background thread).
fn replace<E>(
    from: &Path,
    to: &Path,
    mut guard: impl FnMut() -> Result<(), E>,
) -> Result<(), GuardedWriteError<E>> {
    retry_transient(|| {
        guard().map_err(GuardedWriteError::Refused)?;
        fs::rename(from, to).map_err(GuardedWriteError::Io)
    })
}

/// Runs `attempt` again, waiting a little longer each time, while it fails with an error
/// that should pass soon ([`is_transient`]); five retries wait 620 ms in all.
fn retry_transient<T, E: TransientError>(
    mut attempt: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let mut delay = std::time::Duration::from_millis(20);
    for _ in 0..5 {
        match attempt() {
            Err(error) if error.is_transient() => {
                std::thread::sleep(delay);
                delay *= 2;
            }
            result => return result,
        }
    }
    attempt()
}

trait TransientError {
    fn is_transient(&self) -> bool;
}

impl TransientError for io::Error {
    fn is_transient(&self) -> bool {
        is_transient(self)
    }
}

impl<E> TransientError for GuardedWriteError<E> {
    fn is_transient(&self) -> bool {
        matches!(self, GuardedWriteError::Io(error) if is_transient(error))
    }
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

    /// "メモ" (memo) and a CRLF, as Shift_JIS bytes.
    const SJIS_MEMO: &[u8] = b"\x83\x81\x83\x82\r\n";

    #[test]
    fn a_bom_names_the_encoding_and_is_stripped() {
        let d = decoded(b"\xEF\xBB\xBFabc");
        assert_eq!((d.encoding, d.text.as_str()), (Encoding::Utf8Bom, "abc"));
        let d = decoded(b"\xFF\xFEa\x00\x42\x30");
        assert_eq!((d.encoding, d.text.as_str()), (Encoding::Utf16Le, "aあ"));
        let d = decoded(b"\xFE\xFF\x00a\x30\x42");
        assert_eq!((d.encoding, d.text.as_str()), (Encoding::Utf16Be, "aあ"));
        assert!(!d.lossy);
    }

    #[test]
    fn valid_utf8_comes_before_shift_jis() {
        // Plain ASCII is valid in both.
        assert_eq!(decoded(b"plain").encoding, Encoding::Utf8);
        assert_eq!(decoded("メモ".as_bytes()).encoding, Encoding::Utf8);
    }

    #[test]
    fn detects_shift_jis() {
        let d = decoded(SJIS_MEMO);
        assert_eq!(d.encoding, Encoding::ShiftJis);
        assert_eq!(d.text, "メモ\n");
        assert_eq!(d.line_ending, LineEnding::Crlf);
        assert!(!d.lossy);
        // Half-width katakana and an NEC special character (circled 1).
        assert_eq!(decoded(b"\xB1\x87\x40").text, "ｱ①");
    }

    #[test]
    fn bytes_that_fit_neither_take_the_closer_one() {
        // UTF-8 with one stray byte reads better as UTF-8.
        let mut bytes = "日本語のメモ".as_bytes().to_vec();
        bytes.push(0xFF);
        let d = decoded(&bytes);
        assert_eq!((d.encoding, d.lossy), (Encoding::Utf8, true));
        assert_eq!(d.text, "日本語のメモ\u{FFFD}");
        // Shift_JIS with one stray byte reads better as Shift_JIS.
        let mut bytes = SJIS_MEMO.to_vec();
        bytes.push(0xFF);
        let d = decoded(&bytes);
        assert_eq!((d.encoding, d.lossy), (Encoding::ShiftJis, true));
        // A U+FFFD that the UTF-8 file holds as text is not counted against it.
        let mut bytes = "\u{FFFD}\u{FFFD}あ".as_bytes().to_vec();
        bytes.push(0xFF);
        let d = decoded(&bytes);
        assert_eq!((d.encoding, d.lossy), (Encoding::Utf8, true));
        assert_eq!(d.text, "\u{FFFD}\u{FFFD}あ\u{FFFD}");
    }

    #[test]
    fn nul_bytes_without_a_bom_are_not_text() {
        assert!(matches!(
            decode(b"PK\x03\x04\x00\x00", LineEnding::Crlf),
            Err(OpenError::NotText)
        ));
    }

    #[test]
    fn decode_as_uses_the_picked_encoding() {
        // "あ" in EUC-JP reads as half-width katakana in Shift_JIS.
        let d = decoded(b"\xA4\xA2");
        assert_eq!((d.encoding, d.text.as_str()), (Encoding::ShiftJis, "､｢"));
        let d = decode_as(b"\xA4\xA2", Encoding::EucJp, LineEnding::Crlf).unwrap();
        assert_eq!(
            (d.encoding, d.text.as_str(), d.lossy),
            (Encoding::EucJp, "あ", false)
        );
        // Shift_JIS bytes read as UTF-8 lose characters.
        assert!(
            decode_as(SJIS_MEMO, Encoding::Utf8, LineEnding::Crlf)
                .unwrap()
                .lossy
        );
        // UTF-16 without a BOM can be picked by hand.
        let d = decode_as(b"a\x00", Encoding::Utf16Le, LineEnding::Crlf).unwrap();
        assert_eq!(d.text, "a");
    }

    #[test]
    fn decode_as_still_turns_down_nul_bytes_without_a_bom() {
        for encoding in [Encoding::Utf8, Encoding::ShiftJis, Encoding::EucJp] {
            assert!(matches!(
                decode_as(b"a\x00b", encoding, LineEnding::Crlf),
                Err(OpenError::NotText)
            ));
        }
        // A BOM marks text, as it does when the encoding is guessed.
        assert!(decode_as(b"\xFF\xFEa\x00", Encoding::ShiftJis, LineEnding::Crlf).is_ok());
    }

    #[test]
    fn decode_as_utf8_keeps_a_bom() {
        let d = decode_as(b"\xEF\xBB\xBFa", Encoding::Utf8, LineEnding::Crlf).unwrap();
        assert_eq!((d.encoding, d.text.as_str()), (Encoding::Utf8Bom, "a"));
        let d = decode_as(b"a", Encoding::Utf8Bom, LineEnding::Crlf).unwrap();
        assert_eq!(d.encoding, Encoding::Utf8);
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
    fn keeps_japanese_text() {
        let source = "日本語のメモ\r\n二行目\r\n".as_bytes();
        let d = decoded(source);
        assert_eq!(d.text, "日本語のメモ\n二行目\n");
    }

    #[test]
    fn encode_applies_encoding_and_line_ending() {
        let encode = |text, encoding, line_ending| encode(text, encoding, line_ending).unwrap();
        assert_eq!(encode("a\nb", Encoding::Utf8, LineEnding::Crlf), b"a\r\nb");
        assert_eq!(encode("a\nb", Encoding::Utf8, LineEnding::Lf), b"a\nb");
        assert_eq!(
            encode("a", Encoding::Utf8Bom, LineEnding::Lf),
            b"\xEF\xBB\xBFa"
        );
        assert_eq!(
            encode("メモ\n", Encoding::ShiftJis, LineEnding::Crlf),
            SJIS_MEMO
        );
        assert_eq!(encode("あ", Encoding::EucJp, LineEnding::Crlf), b"\xA4\xA2");
        assert_eq!(
            encode("aあ", Encoding::Utf16Le, LineEnding::Crlf),
            b"\xFF\xFEa\x00\x42\x30"
        );
        assert_eq!(
            encode("aあ", Encoding::Utf16Be, LineEnding::Crlf),
            b"\xFE\xFF\x00a\x30\x42"
        );
        // Stray CRs from pasted text still become one break each.
        assert_eq!(
            encode("a\r\nb\rc", Encoding::Utf8, LineEnding::Lf),
            b"a\nb\nc"
        );
        assert_eq!(
            encode("a\r\nb\rc", Encoding::Utf8, LineEnding::Crlf),
            b"a\r\nb\r\nc"
        );
    }

    #[test]
    fn encode_names_characters_the_encoding_cannot_hold() {
        let result = encode("寿司🍣と𠮷野家🍣", Encoding::ShiftJis, LineEnding::Crlf);
        assert_eq!(
            result,
            Err(Unencodable {
                chars: vec!['🍣', '𠮷']
            })
        );
        // At most a few are named, however many there are.
        let many: String = ('\u{1F600}'..='\u{1F64F}').collect();
        let named = encode(&many, Encoding::EucJp, LineEnding::Crlf).unwrap_err();
        assert_eq!(named.chars.len(), UNENCODABLE_SHOWN);
        // UTF-8 and UTF-16 hold everything.
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
        ] {
            assert!(encode("🍣𠮷", encoding, LineEnding::Crlf).is_ok());
        }
    }

    #[test]
    fn characters_that_would_read_back_as_others_cannot_be_held() {
        // ¥ would read back as a backslash, − as a full-width hyphen-minus, and ‾ as a tilde.
        for encoding in [Encoding::ShiftJis, Encoding::EucJp] {
            let named = encode("¥100、−5℃‾", encoding, LineEnding::Lf).unwrap_err();
            assert_eq!(named.chars, ['¥', '−', '‾']);
        }
        // Their full-width forms are in both encodings.
        assert!(encode("￥100、－5", Encoding::ShiftJis, LineEnding::Lf).is_ok());
        assert!(encode("￥100、－5", Encoding::EucJp, LineEnding::Lf).is_ok());
    }

    #[test]
    fn lost_bytes_are_written_as_question_marks_where_u_fffd_does_not_fit() {
        let text = "a\u{FFFD}b";
        for encoding in [Encoding::ShiftJis, Encoding::EucJp] {
            assert_eq!(encode(text, encoding, LineEnding::Lf).unwrap(), b"a?b");
        }
        let utf8 = encode(text, Encoding::Utf8, LineEnding::Lf).unwrap();
        assert_eq!(utf8, text.as_bytes());
    }

    #[test]
    fn round_trips_to_the_same_bytes() {
        let samples: [&[u8]; 11] = [
            b"",
            b"plain",
            "メモ\r\n二行目\r\n".as_bytes(),
            "メモ\n二行目\n".as_bytes(),
            // BOM, "メモ", CRLF.
            b"\xEF\xBB\xBF\xE3\x83\xA1\xE3\x83\xA2\r\n",
            b"\n\n\n",
            SJIS_MEMO,
            // Shift_JIS: half-width katakana, circled 1, a Windows-only kanji (髙).
            b"\xB1\x87\x40\xFB\xFC\r\n",
            // Shift_JIS: the first and last user-defined characters, with a kanji between.
            b"\xF0\x40\x8E\x9A\xF9\xFC",
            // UTF-16 LE and BE, "a", CRLF.
            b"\xFF\xFEa\x00\r\x00\n\x00",
            b"\xFE\xFF\x00a\x00\r\x00\n",
        ];
        for bytes in samples {
            let d = decode(bytes, LineEnding::Lf).unwrap();
            assert_eq!(
                encode(&d.text, d.encoding, d.line_ending).unwrap(),
                bytes,
                "{bytes:?}"
            );
        }
    }

    #[test]
    fn shift_jis_user_defined_characters_use_the_private_use_area() {
        let d = decoded(b"\xF0\x40\xF0\x7E\xF0\x80\xF9\xFC");
        assert_eq!(d.text, "\u{E000}\u{E03E}\u{E03F}\u{E757}");
        // EUC-JP has no such mapping, and the area ends at U+E757.
        assert!(encode("\u{E000}", Encoding::EucJp, LineEnding::Lf).is_err());
        assert!(encode("\u{E758}", Encoding::ShiftJis, LineEnding::Lf).is_err());
    }

    #[test]
    fn shift_jis_duplicates_are_written_in_one_form() {
        // "≒" has two codes in code page 932: JIS row 2 (81 E0) and NEC row 13 (87 90). Both
        // read as the same character, which is written back with the first code.
        let d = decode(b"\x87\x90", LineEnding::Crlf).unwrap();
        assert_eq!(d.text, "≒");
        assert_eq!(
            encode(&d.text, d.encoding, d.line_ending).unwrap(),
            b"\x81\xE0"
        );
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
        let result = read_file(&dir.path().join("none.txt"), None, LineEnding::Crlf);
        assert!(matches!(result, Err(OpenError::Io(e)) if e.kind() == io::ErrorKind::NotFound));
    }

    #[test]
    fn fnv1a_matches_the_published_values() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn reading_and_writing_agree_on_the_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let written = write_atomic(&path, "あいう\r\n".as_bytes()).unwrap();
        let read = read_file(&path, None, LineEnding::Crlf).unwrap();
        assert_eq!(read.stamp, Some(written));
        assert!(matches!(probe(&path, &written).unwrap(), DiskState::Same(s) if s == written));
    }

    #[test]
    fn probe_tells_changed_bytes_from_a_new_time_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let known = write_atomic(&path, b"one").unwrap();

        // The same bytes written again: a new time, but nothing to report.
        let mut older = known;
        older.modified -= 1;
        assert!(matches!(probe(&path, &older).unwrap(), DiskState::Same(s) if s == known));

        fs::write(&path, b"two").unwrap();
        match probe(&path, &known).unwrap() {
            DiskState::Changed(stamp, bytes) => {
                assert_eq!(bytes, b"two");
                assert!(!stamp.same_bytes(&known));
            }
            other => panic!("expected a change, got {other:?}"),
        }

        fs::remove_file(&path).unwrap();
        assert!(matches!(probe(&path, &known).unwrap(), DiskState::Missing));
        fs::create_dir(&path).unwrap();
        assert!(matches!(probe(&path, &known).unwrap(), DiskState::Missing));
    }

    #[test]
    fn verify_reads_the_bytes_even_when_time_and_size_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let known = write_atomic(&path, b"abc").unwrap();
        // Another program writes as many bytes and puts the modified time back.
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, b"xyz").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(matches!(probe(&path, &known).unwrap(), DiskState::Same(_)));
        assert!(matches!(
            verify(&path, &known).unwrap(),
            DiskState::Changed(_, _)
        ));
    }

    #[test]
    fn a_guard_that_refuses_leaves_the_file_and_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, b"theirs").unwrap();
        let result = write_atomic_guarded(&path, b"mine", || Err("changed"));
        assert!(matches!(result, Err(GuardedWriteError::Refused("changed"))));
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_with_the_longest_name_allowed_can_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{}.md", "a".repeat(252)));
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn read_file_names_folders_as_such() {
        let dir = tempfile::tempdir().unwrap();
        let result = read_file(dir.path(), None, LineEnding::Crlf);
        assert!(matches!(result, Err(OpenError::Folder)));
    }
}
