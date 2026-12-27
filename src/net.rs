//! One HTTPS GET at a time through WinHTTP, which comes with Windows: it uses the proxy and
//! the certificates set up there, and adds no crate. Only `update` goes online.
//!
//! Blocking, so it is called from background tasks only.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The server could not be reached, or stopped answering.
    Offline,
    /// It answered with something other than 200.
    Status(u32),
    /// Anything else: a certificate that does not check out, more bytes than allowed, or the
    /// receiver giving up.
    Failed,
}

/// Fetches `url` and hands what comes to `receive`, piece by piece. Fails when more than
/// `limit` bytes come, when it takes longer than `within`, or when `receive` returns `false`.
/// Too few bytes may go unnoticed, so the caller has to check that all of it came.
#[cfg(windows)]
pub fn get(
    url: &str,
    limit: u64,
    within: Duration,
    receive: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(), Error> {
    use std::time::Instant;
    use windows::Win32::Networking::WinHttp::*;
    use windows::core::{HSTRING, PCWSTR, w};

    let started = Instant::now();
    let (server, path) = split(url).ok_or(Error::Failed)?;
    // Only the program's name and version: GitHub refuses requests without one.
    let agent = HSTRING::from(concat!("memoR/", env!("CARGO_PKG_VERSION")));
    let (host, path) = (HSTRING::from(server.host), HSTRING::from(path));

    // SAFETY: every string is NUL-terminated and outlives its call, every handle comes from
    // the call before and is closed once by `Handle`, children before their parents (locals
    // drop in reverse), and the buffers are as long as said.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 30_000).map_err(classify)?;
        // Before Windows 11, older protocols are on unless this is set.
        let tls_1_2 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
        session
            .set(
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                tls_1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
            )
            // A Windows without TLS 1.3 refuses the two together.
            .or_else(|_| session.set(WINHTTP_OPTION_SECURE_PROTOCOLS, tls_1_2))?;
        // Downloads redirect to another host, which has to be HTTPS as well. This is the
        // default, spelled out because the check rests on it.
        session.set(
            WINHTTP_OPTION_REDIRECT_POLICY,
            WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
        )?;
        let connection = Handle::new(WinHttpConnect(session.0, &host, server.port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            if server.secure {
                WINHTTP_FLAG_SECURE
            } else {
                WINHTTP_OPEN_REQUEST_FLAGS(0)
            },
        ))?;
        request.set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES)?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(classify)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(classify)?;

        let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(classify)?;
        if status != 200 {
            return Err(Error::Status(status));
        }

        let mut buffer = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
            .map_err(classify)?;
            if read == 0 {
                return Ok(());
            }
            total += u64::from(read);
            if total > limit || !receive(&buffer[..read as usize]) {
                return Err(Error::Failed);
            }
            // The time-outs above are for each step, so a trickle would never end by them.
            if started.elapsed() > within {
                return Err(Error::Offline);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn get(_: &str, _: u64, _: Duration, _: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
    Err(Error::Failed)
}

#[cfg(windows)]
struct Server<'a> {
    host: &'a str,
    port: u16,
    secure: bool,
}

/// The server and the path of an `https://host/path` address, the only kind memoR asks for.
#[cfg(windows)]
fn split(url: &str) -> Option<(Server<'_>, &str)> {
    if !url.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }
    // The tests bring a server of their own, on this PC and without a certificate.
    #[cfg(test)]
    if let Some(rest) = url.strip_prefix("http://127.0.0.1:") {
        let (port, path) = rest.split_at(rest.find('/')?);
        let server = Server {
            host: "127.0.0.1",
            port: port.parse().ok()?,
            secure: false,
        };
        return Some((server, path));
    }
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b".-".contains(&byte);
    (!host.is_empty() && host.bytes().all(plain)).then_some((
        Server {
            host,
            port: 443,
            secure: true,
        },
        path,
    ))
}

#[cfg(windows)]
struct Handle(*mut core::ffi::c_void);

#[cfg(windows)]
impl Handle {
    fn new(raw: *mut core::ffi::c_void) -> Result<Self, Error> {
        if raw.is_null() {
            return Err(classify(windows::core::Error::from_thread()));
        }
        Ok(Self(raw))
    }

    fn set(&self, option: u32, value: u32) -> Result<(), Error> {
        use windows::Win32::Networking::WinHttp::WinHttpSetOption;
        // SAFETY: the handle is open while `self` lives, and these options take a DWORD.
        unsafe { WinHttpSetOption(Some(self.0), option, Some(&value.to_ne_bytes())) }
            .map_err(classify)
    }
}

#[cfg(windows)]
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this owns, closed only here.
        let _ = unsafe { windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0) };
    }
}

#[cfg(windows)]
fn classify(error: windows::core::Error) -> Error {
    use windows::Win32::Networking::WinHttp::{
        ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR,
        ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_TIMEOUT,
    };
    let offline = [
        ERROR_WINHTTP_CANNOT_CONNECT,
        ERROR_WINHTTP_CONNECTION_ERROR,
        ERROR_WINHTTP_NAME_NOT_RESOLVED,
        ERROR_WINHTTP_TIMEOUT,
    ];
    if offline
        .iter()
        .any(|code| error.code() == windows::core::HRESULT::from_win32(*code))
    {
        Error::Offline
    } else {
        Error::Failed
    }
}

#[cfg(all(test, windows))]
pub mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    /// Answers one request with `response` and closes. Returns the address to ask.
    pub fn serve_once(response: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
                request.push(byte[0]);
            }
            let _ = stream.write_all(&response);
        });
        format!("http://127.0.0.1:{port}/file")
    }

    pub fn response(status: &str, body: &[u8]) -> Vec<u8> {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        [head.as_bytes(), body].concat()
    }

    fn fetch(url: &str, limit: u64) -> Result<Vec<u8>, Error> {
        let mut body = Vec::new();
        get(url, limit, Duration::from_secs(10), &mut |piece| {
            body.extend_from_slice(piece);
            true
        })
        .map(|()| body)
    }

    #[test]
    fn only_plain_https_addresses_are_asked() {
        let (server, path) = split("https://api.github.com/repos/a?b=c").unwrap();
        assert_eq!(
            (server.host, server.port, server.secure),
            ("api.github.com", 443, true)
        );
        assert_eq!(path, "/repos/a?b=c");
        for bad in [
            "http://github.com/",
            "https://github.com",
            "https:///path",
            "https://github.com@evil.example/",
            "https://github.com:80/",
            "https://github.com/a b",
            "https://github.com/\r\nHost: evil",
            "file:///C:/",
        ] {
            assert!(split(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_body_comes_whole_and_within_the_limit() {
        let body = vec![b'x'; 200_000];
        let ok = || serve_once(response("200 OK", &body));
        assert_eq!(fetch(&ok(), 200_000), Ok(body.clone()));
        assert_eq!(fetch(&ok(), 199_999), Err(Error::Failed));
        assert_eq!(
            get(&ok(), 200_000, Duration::from_secs(10), &mut |_| false),
            Err(Error::Failed)
        );
    }

    #[test]
    fn failures_are_told_apart() {
        let missing = serve_once(response("404 Not Found", b"{}"));
        assert_eq!(fetch(&missing, 100), Err(Error::Status(404)));
        // Nothing listens on a port just given back.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(
            fetch(&format!("http://127.0.0.1:{port}/"), 100),
            Err(Error::Offline)
        );
    }
}
