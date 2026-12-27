//! One memoR per session folder: memoR started again hands the files it was given to the
//! running one, which opens them and comes to the front, and then exits.
//!
//! The running memoR, the one that holds the session lock, keeps a hidden message-only
//! window on a thread of its own. A later start finds that window by name and sends the
//! paths in a `WM_COPYDATA` message. Message-only windows are seen only within the user's
//! own desktop, and the name comes from the session folder, so separate profiles (tests,
//! other users) never hand files to each other. The window answers on its own thread,
//! so the handover works even while the UI thread is busy.
//!
//! Anything running as the same user could send such a message, or make a window of that
//! name; such a program could as well start memoR with any file or read the files itself,
//! so the messages are checked for being well formed, not for who sent them.
//!
//! Every memoR with a window also holds a named mutex, [`RUNNING_MUTEX`], by which the
//! installer tells that memoR is running.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Where paths handed over by later starts arrive. An empty list asks only to come to the
/// front. Dropping it closes the hidden window, so later starts no longer find it.
pub struct Inbox {
    receiver: async_channel::Receiver<Vec<PathBuf>>,
    /// Whether the window takes files: shut while memoR is closing, so that no file is
    /// taken that would never be opened.
    open: Arc<Mutex<bool>>,
    /// The hidden window, once its thread has made it (0 until then).
    #[cfg(windows)]
    window: Arc<std::sync::atomic::AtomicIsize>,
}

impl Inbox {
    /// The next paths handed over; `None` once the window has gone.
    pub async fn recv(&self) -> Option<Vec<PathBuf>> {
        self.receiver.recv().await.ok()
    }

    /// Stops taking files, and returns those taken but not received yet. A later start then
    /// opens its own window. Holding the same lock as the window's thread, which takes a
    /// message only while the inbox is open, makes sure no path is taken after this and lost.
    pub fn shut(&self) -> Vec<PathBuf> {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = false;
        let mut paths = Vec::new();
        while let Ok(more) = self.receiver.try_recv() {
            paths.extend(more);
        }
        paths
    }

    /// Takes files again, after closing was called off.
    pub fn reopen(&self) {
        *self.open.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }
}

#[cfg(windows)]
impl Drop for Inbox {
    fn drop(&mut self) {
        windows_impl::close_window(self.window.load(std::sync::atomic::Ordering::Acquire));
    }
}

/// The mutex every memoR with a window holds until it exits. The installer and the
/// uninstaller (`AppMutex` in scripts/memor.iss) ask for memoR to be closed while it exists,
/// rather than replace or remove memor.exe under a running memoR. Unlike the hidden window,
/// it does not depend on the session folder, so a memoR on any profile counts.
pub const RUNNING_MUTEX: &str = "memoR.Running";

/// Holds [`RUNNING_MUTEX`] until dropped, at the end of `main`.
#[must_use]
pub struct Running {
    #[cfg(windows)]
    mutex: Option<windows::Win32::Foundation::HANDLE>,
}

#[cfg(windows)]
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(mutex) = self.mutex.take() {
            // SAFETY: a handle this owns, closed only here.
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(mutex) };
        }
    }
}

/// Takes [`RUNNING_MUTEX`]. Failing to take it changes nothing but that the installer cannot
/// tell memoR is running.
#[cfg(windows)]
pub fn mark_running() -> Running {
    Running {
        mutex: create_mutex(RUNNING_MUTEX).ok(),
    }
}

/// Creates the named mutex, or opens it when it already exists, without owning it.
#[cfg(windows)]
fn create_mutex(name: &str) -> windows::core::Result<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::PCWSTR;

    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `name` is NUL-terminated and outlives the call.
    unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
}

#[cfg(not(windows))]
pub fn mark_running() -> Running {
    Running {}
}

/// Tells `WM_COPYDATA` messages meant for memoR from any others ("memR" and a format
/// number).
#[cfg_attr(not(windows), allow(dead_code))]
const MAGIC: usize = 0x6D65_6D52_0001;
/// More paths than this in one message are not opened; Explorer starts one memoR per file.
const MAX_PATHS: usize = 256;
/// The longest path Windows allows, in UTF-16 units.
const MAX_PATH_UNITS: usize = 32_767;

/// The window's name, the same for every memoR that uses `session_dir`. FNV-1a, unlike
/// Rust's own hasher, gives the same name in every build, so an older memoR still running
/// receives files from a newer one.
#[cfg_attr(not(windows), allow(dead_code))]
fn window_name(session_dir: &Path) -> String {
    let key = session_dir.to_string_lossy().to_lowercase();
    format!(
        "memoR.instance.{:016x}",
        crate::document::fnv1a(key.as_bytes())
    )
}

/// Paths as sent: UTF-16, each followed by a NUL.
#[cfg_attr(not(windows), allow(dead_code))]
fn encode_paths(paths: &[PathBuf]) -> Vec<u16> {
    #[cfg(windows)]
    use std::os::windows::ffi::OsStrExt as _;
    let mut units = Vec::new();
    for path in paths {
        #[cfg(windows)]
        units.extend(path.as_os_str().encode_wide());
        #[cfg(not(windows))]
        units.extend(path.to_string_lossy().encode_utf16());
        units.push(0);
    }
    units
}

/// The paths in a message, or `None` if it is not one that memoR sends: too many paths or
/// too long a path, or a path that is not a plain absolute one (the sender resolves
/// relative ones against its own folder, which the receiver cannot know). Device paths
/// such as `\\.\COM1` are turned away too.
#[cfg_attr(not(windows), allow(dead_code))]
fn decode_paths(units: &[u16]) -> Option<Vec<PathBuf>> {
    if units.last().is_some_and(|&unit| unit != 0) {
        return None;
    }
    // Counted before anything is copied, so a message with too many paths costs nothing.
    if units.iter().filter(|&&unit| unit == 0).count() > MAX_PATHS {
        return None;
    }
    units
        .split(|&unit| unit == 0)
        .filter(|path| !path.is_empty())
        .map(|path| {
            (path.len() <= MAX_PATH_UNITS)
                .then(|| path_from_wide(path))
                .filter(|path| is_plain_absolute(path))
        })
        .collect()
}

/// An absolute path on a drive or a network share, with or without the `\\?\` prefix.
#[cfg(windows)]
fn is_plain_absolute(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(prefix)) if matches!(
                prefix.kind(),
                Prefix::Disk(_) | Prefix::UNC(..) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
            )
        )
}

#[cfg(not(windows))]
fn is_plain_absolute(path: &Path) -> bool {
    path.is_absolute()
}

#[cfg(windows)]
fn path_from_wide(units: &[u16]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt as _;
    std::ffi::OsString::from_wide(units).into()
}

#[cfg(not(windows))]
fn path_from_wide(units: &[u16]) -> PathBuf {
    String::from_utf16_lossy(units).into()
}

#[cfg(windows)]
pub use windows_impl::{hand_over, listen};

#[cfg(windows)]
mod windows_impl {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::mpsc::RecvTimeoutError;
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW,
        GetMessageW, GetWindowThreadProcessId, HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage,
        RegisterClassW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WNDCLASSW,
    };
    use windows::core::PCWSTR;

    use super::{Inbox, MAGIC, MAX_PATHS, decode_paths, encode_paths, window_name};

    /// A message larger than this is not memoR's. The paths come from a command line, which
    /// Windows limits to 32,767 characters; resolving relative ones makes them longer, so
    /// this leaves plenty of room.
    const MAX_BYTES: usize = 1024 * 1024;
    /// Handed-over lists not yet taken by the UI. A start that finds the inbox full opens
    /// its own window.
    const INBOX_CAPACITY: usize = 16;
    /// How long the first memoR waits for its hidden window before going on without
    /// knowing whether it was made. Making it takes well under a millisecond.
    const READY_TIMEOUT: Duration = Duration::from_millis(200);
    /// How long a later start keeps looking for the window. The running memoR makes it just
    /// after taking the session lock, so this only covers two starts at the same moment.
    const FIND_TIMEOUT: Duration = Duration::from_millis(500);
    const FIND_RETRY: Duration = Duration::from_millis(20);
    /// How long to wait for the running memoR to take the paths.
    const SEND_TIMEOUT_MS: u32 = 5_000;

    /// What the window's thread passes handed-over paths through, and whether the inbox
    /// takes them.
    type Outbox = (async_channel::Sender<Vec<PathBuf>>, Arc<Mutex<bool>>);

    thread_local! {
        /// The window's thread's end of the inbox.
        static OUTBOX: RefCell<Option<Outbox>> = const { RefCell::new(None) };
    }

    /// Starts receiving files from later starts. Call this once the session lock is held.
    /// Returns `None` if the window could not be made; later starts then run on their own.
    pub fn listen(session_dir: &Path) -> Option<Inbox> {
        let name = wide(&window_name(session_dir));
        let (sender, receiver) = async_channel::bounded(INBOX_CAPACITY);
        let open = Arc::new(Mutex::new(true));
        let window = Arc::new(AtomicIsize::new(0));
        let (ready_sender, ready) = std::sync::mpsc::channel();
        let (thread_open, thread_window) = (open.clone(), window.clone());
        std::thread::Builder::new()
            .name("memor-instance".into())
            .spawn(move || {
                OUTBOX.with(|outbox| *outbox.borrow_mut() = Some((sender, thread_open)));
                // SAFETY: plain Win32 calls; `name` outlives the window, which lives as long
                // as this thread, and the class is registered before the window is made.
                let made = unsafe { make_window(&name) };
                if let Some(hwnd) = made {
                    thread_window.store(hwnd.0 as isize, Ordering::Release);
                }
                let _ = ready_sender.send(made.is_some());
                if made.is_none() {
                    return;
                }
                let mut message = MSG::default();
                // SAFETY: a standard message loop on the thread that owns the window. It
                // ends when the window is destroyed (0) or on an error (-1).
                unsafe {
                    while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                        DispatchMessageW(&message);
                    }
                }
            })
            .ok()?;
        let inbox = Inbox {
            receiver,
            open,
            window,
        };
        // Waiting keeps a start that comes right after from missing the window, but not for
        // long: the first window matters more than the handover.
        match ready.recv_timeout(READY_TIMEOUT) {
            Ok(true) | Err(RecvTimeoutError::Timeout) => Some(inbox),
            Ok(false) | Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    /// Closes the hidden window, which ends its thread. `raw` is 0 if it was never made.
    pub(super) fn close_window(raw: isize) {
        if raw != 0 {
            // SAFETY: posting only queues the message; a window already gone makes it fail.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(raw as *mut core::ffi::c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    unsafe fn make_window(name: &[u16]) -> Option<HWND> {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.ok()?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            return None;
        }
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(name.as_ptr()),
                PCWSTR(name.as_ptr()),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )
        }
        .ok()
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_COPYDATA && lparam.0 != 0 {
            // SAFETY: for WM_COPYDATA, lparam points at a COPYDATASTRUCT that stays valid
            // while the message is handled.
            let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            // SAFETY: as above, for the bytes it points at.
            return LRESULT(unsafe { receive(data) } as isize);
        }
        if message == WM_DESTROY {
            // The inbox has gone (WM_CLOSE destroys the window by default): end the loop.
            // SAFETY: called on the thread whose message loop should end.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        // SAFETY: every other message goes to the default handler unchanged.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Passes the paths in a message to the UI. `true` tells the sender they were taken.
    unsafe fn receive(data: &COPYDATASTRUCT) -> bool {
        let size = data.cbData as usize;
        if data.dwData != MAGIC
            || size > MAX_BYTES
            || !size.is_multiple_of(2)
            || (size > 0 && data.lpData.is_null())
        {
            return false;
        }
        let units = if size == 0 {
            Vec::new()
        } else {
            // SAFETY: the sender's buffer holds `cbData` bytes; it is copied out, read as
            // UTF-16 without assuming alignment.
            let bytes = unsafe {
                std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)
            };
            let (pairs, _) = bytes.as_chunks::<2>();
            pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect()
        };
        let Some(paths) = decode_paths(&units) else {
            return false;
        };
        // Turned away while memoR is closing, when the inbox is full, and once the window has
        // gone; the sender then opens its own window instead.
        OUTBOX.with(|outbox| {
            outbox.borrow().as_ref().is_some_and(|(sender, open)| {
                let open = open.lock().unwrap_or_else(PoisonError::into_inner);
                *open && sender.try_send(paths).is_ok()
            })
        })
    }

    /// Hands `paths` to the memoR that holds the session lock and lets it come to the
    /// front. `true` means it took them, and this process can exit.
    pub fn hand_over(session_dir: &Path, paths: &[PathBuf]) -> bool {
        let units = encode_paths(paths);
        if paths.len() > MAX_PATHS || units.len() * 2 > MAX_BYTES {
            return false;
        }
        let name = wide(&window_name(session_dir));
        let deadline = Instant::now() + FIND_TIMEOUT;
        let hwnd = loop {
            // SAFETY: `name` is NUL-terminated and outlives the call.
            match unsafe { FindWindowExW(Some(HWND_MESSAGE), None, PCWSTR(name.as_ptr()), None) } {
                Ok(hwnd) if !hwnd.is_invalid() => break hwnd,
                _ if Instant::now() < deadline => std::thread::sleep(FIND_RETRY),
                _ => return false,
            }
        };
        let mut process_id = 0;
        // SAFETY: `hwnd` came from FindWindowExW; a stale one only makes these calls fail.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut process_id));
            // Windows lets only the program the user just started bring a window to the
            // front; pass that right on, so the running memoR can come forward.
            if process_id != 0 {
                let _ = AllowSetForegroundWindow(process_id);
            }
        }
        let data = COPYDATASTRUCT {
            dwData: MAGIC,
            cbData: (units.len() * 2) as u32,
            lpData: units.as_ptr() as *mut core::ffi::c_void,
        };
        let mut answer = 0usize;
        // SAFETY: `data` and `units` outlive the call, which copies them across.
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_COPYDATA,
                WPARAM(0),
                LPARAM(&data as *const COPYDATASTRUCT as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                SEND_TIMEOUT_MS,
                Some(&mut answer),
            )
        };
        sent.0 != 0 && answer == 1
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_later_start_hands_its_files_to_the_listening_one() {
            let dir = tempfile::tempdir().unwrap();
            let inbox = listen(dir.path()).unwrap();
            let paths = vec![
                PathBuf::from(r"C:\メモ\a.txt"),
                PathBuf::from(r"\\server\share\b.md"),
            ];
            assert!(hand_over(dir.path(), &paths));
            assert_eq!(inbox.receiver.recv_blocking().unwrap(), paths);
            // Starting without files only asks to come to the front.
            assert!(hand_over(dir.path(), &[]));
            assert_eq!(
                inbox.receiver.recv_blocking().unwrap(),
                Vec::<PathBuf>::new()
            );

            // While closing, files are turned away; those already taken are given back.
            assert!(hand_over(dir.path(), &paths[..1]));
            assert_eq!(inbox.shut(), paths[..1]);
            assert!(!hand_over(dir.path(), &paths));
            inbox.reopen();
            assert!(hand_over(dir.path(), &paths));
            assert_eq!(inbox.receiver.recv_blocking().unwrap(), paths);

            // Dropping the inbox closes the window, so the later start opens its own.
            drop(inbox);
            assert!(!hand_over(dir.path(), &paths));
        }

        #[test]
        fn a_full_inbox_turns_files_away() {
            let dir = tempfile::tempdir().unwrap();
            let inbox = listen(dir.path()).unwrap();
            let paths = vec![PathBuf::from(r"C:\a.txt")];
            for _ in 0..INBOX_CAPACITY {
                assert!(hand_over(dir.path(), &paths));
            }
            assert!(!hand_over(dir.path(), &paths));
            assert_eq!(inbox.shut().len(), INBOX_CAPACITY);
        }

        #[test]
        fn nobody_listening_means_no_handover() {
            let dir = tempfile::tempdir().unwrap();
            assert!(!hand_over(dir.path(), &[PathBuf::from(r"C:\a.txt")]));
        }
    }
}

#[cfg(not(windows))]
pub fn listen(_: &Path) -> Option<Inbox> {
    None
}

#[cfg(not(windows))]
pub fn hand_over(_: &Path, _: &[PathBuf]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_running_memor_can_be_told_by_its_mutex() {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
        use windows::core::PCWSTR;

        // A name of this test's own, so that a memoR running on this PC cannot make it pass.
        let name = format!("memoR.Test.{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // Opened the way Inno Setup looks for AppMutex.
        let open =
            || unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(wide.as_ptr())) };
        assert!(open().is_err(), "no mutex before it is created");

        let created = create_mutex(&name).expect("the mutex is created");
        let opened = open().expect("the mutex can be found");
        unsafe { CloseHandle(opened) }.unwrap();
        unsafe { CloseHandle(created) }.unwrap();
        assert!(
            open().is_err(),
            "the mutex is gone once its handles are closed"
        );
    }

    #[cfg(windows)]
    #[test]
    fn paths_round_trip_and_odd_ones_are_turned_away() {
        let paths = vec![
            PathBuf::from(r"C:\メモ\a.txt"),
            PathBuf::from(r"D:\b 🍣.md"),
        ];
        assert_eq!(decode_paths(&encode_paths(&paths)), Some(paths));
        assert_eq!(decode_paths(&[]), Some(Vec::new()));
        // Relative paths, text without its final NUL, and too many paths.
        assert_eq!(decode_paths(&encode_paths(&[PathBuf::from("a.txt")])), None);
        assert_eq!(decode_paths(&[u16::from(b'C')]), None);
        let many = vec![PathBuf::from(r"C:\a.txt"); MAX_PATHS + 1];
        assert_eq!(decode_paths(&encode_paths(&many)), None);
        // Long-path and network forms are fine; devices and other namespaces are not.
        for fine in [r"\\?\C:\a.txt", r"\\?\UNC\server\share\a.txt"] {
            let path = vec![PathBuf::from(fine)];
            assert_eq!(decode_paths(&encode_paths(&path)), Some(path));
        }
        for odd in [r"\\.\COM1", r"\\?\GLOBALROOT\Device\HarddiskVolume1\a.txt"] {
            assert_eq!(decode_paths(&encode_paths(&[PathBuf::from(odd)])), None);
        }
        let long = PathBuf::from(format!(r"C:\{}", "a".repeat(MAX_PATH_UNITS)));
        assert_eq!(decode_paths(&encode_paths(&[long])), None);
    }

    #[test]
    fn the_window_name_follows_the_session_folder_whatever_its_case() {
        let name = window_name(Path::new(r"C:\Users\a\AppData\Local\memoR\session"));
        assert_eq!(
            name,
            window_name(Path::new(r"c:\users\A\appdata\local\memor\SESSION"))
        );
        assert_ne!(name, window_name(Path::new(r"D:\profile\memoR\session")));
        assert!(name.starts_with("memoR.instance."));
    }
}
