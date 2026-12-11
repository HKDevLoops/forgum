//! Cross-platform IPC socket for daemon control.
//!
//! - Unix: Unix domain socket (`SOCK_STREAM`)
//! - Windows: Named pipe (`\\.\pipe\forgum-{session}`)

use std::io;
use std::path::Path;

#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};

use crate::error::PlatformError;

/// A bound and listening IPC socket.
#[allow(missing_debug_implementations)]
pub struct DaemonSocket {
    inner: SocketInner,
}

// SAFETY: On Windows, the contained pipe_name is a Vec<u16> safe to send
// between threads. On Unix, UnixListener is already Send.
#[allow(unsafe_code)]
unsafe impl Send for DaemonSocket {}

enum SocketInner {
    #[cfg(unix)]
    Unix {
        listener: std::os::unix::net::UnixListener,
        _path: std::path::PathBuf,
    },
    #[cfg(windows)]
    Windows { pipe_name: Vec<u16> },
}

impl DaemonSocket {
    /// Bind a new socket at the given path.
    ///
    /// On Unix, removes any stale socket file before binding to avoid
    /// `EADDRINUSE`. Sets the listener to non-blocking mode so
    /// [`accept`](Self::accept) never blocks the caller.
    ///
    /// On Windows, stores the pipe name derived from `path`. The actual
    /// pipe instance is created on each [`accept`](Self::accept) call.
    pub fn bind(path: &Path) -> Result<Self, PlatformError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            // Ensure the parent directory exists and is restricted to user-only (0o700)
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);

                // Verify directory ownership on Unix to prevent unauthorized access, directory hijacking, or symlink TOCTOU (CWE-59)
                #[allow(unsafe_code)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if let Ok(meta) = std::fs::symlink_metadata(parent) {
                        if meta.file_type().is_symlink() {
                            return Err(PlatformError::Io(std::io::Error::new(
                                std::io::ErrorKind::PermissionDenied,
                                "runtime directory is a symlink — refusing to bind",
                            )));
                        }
                        let current_uid = unsafe { libc::getuid() };
                        if meta.uid() == current_uid {
                            let _ = std::fs::set_permissions(
                                parent,
                                std::fs::Permissions::from_mode(0o700),
                            );
                        } else if meta.uid() == 0 && (meta.mode() & 0o1000) != 0 {
                            // Sticky system temporary directory owned by root (e.g. /tmp, /var/tmp)
                            // Valid and safe; do not modify system-wide permissions.
                        } else {
                            return Err(PlatformError::Io(std::io::Error::new(
                                std::io::ErrorKind::PermissionDenied,
                                format!(
                                    "runtime directory {:?} is not owned by current user (UID {}, owned by UID {})",
                                    parent, current_uid, meta.uid()
                                ),
                            )));
                        }
                    }
                }
            }

            // Remove stale socket file from a previous unclean shutdown,
            // but only after verifying it is not a symlink (TOCTOU guard).
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                if meta.file_type().is_symlink() {
                    return Err(PlatformError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "socket path is a symlink — refusing to bind",
                    )));
                }
                let _ = std::fs::remove_file(path);
            }

            let listener =
                std::os::unix::net::UnixListener::bind(path).map_err(PlatformError::Io)?;
            listener.set_nonblocking(true).map_err(PlatformError::Io)?;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));

            Ok(Self {
                inner: SocketInner::Unix {
                    listener,
                    _path: path.to_path_buf(),
                },
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;

            let pipe_name: Vec<u16> = std::ffi::OsStr::new(&path_to_pipe_name(path))
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            Ok(Self {
                inner: SocketInner::Windows { pipe_name },
            })
        }
    }

    /// Accept a new connection.
    ///
    /// On Unix this is non-blocking (returns `Ok(None)` immediately if no
    /// client is waiting). On Windows, creates a new named pipe instance and
    /// blocks until a client connects.
    pub fn accept(&self) -> Result<Option<SocketConnection>, PlatformError> {
        match &self.inner {
            #[cfg(unix)]
            SocketInner::Unix { listener, .. } => match listener.accept() {
                Ok((stream, _addr)) => {
                    // Set read and write timeouts (3s) to prevent slowloris / head-of-line blocking DoS (CWE-400)
                    let timeout = Some(std::time::Duration::from_secs(3));
                    let _ = stream.set_read_timeout(timeout);
                    let _ = stream.set_write_timeout(timeout);

                    // Peer Credential Verification (CWE-285):
                    // Ensure the connecting peer UID strictly matches current daemon UID.
                    #[allow(unsafe_code)]
                    {
                        #[cfg(target_os = "linux")]
                        {
                            use std::os::unix::io::AsRawFd;
                            let fd = stream.as_raw_fd();
                            let mut ucred: libc::ucred = unsafe { std::mem::zeroed() };
                            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
                            let ret = unsafe {
                                libc::getsockopt(
                                    fd,
                                    libc::SOL_SOCKET,
                                    libc::SO_PEERCRED,
                                    &mut ucred as *mut _ as *mut libc::c_void,
                                    &mut len,
                                )
                            };
                            if ret != 0 {
                                // Fail closed: a failed credential query must
                                // never degrade into "trust everything" (W-05).
                                return Ok(None);
                            }
                            let my_uid = unsafe { libc::getuid() };
                            if ucred.uid != my_uid {
                                return Ok(None);
                            }
                        }
                        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                        {
                            use std::os::unix::io::AsRawFd;
                            let fd = stream.as_raw_fd();
                            let mut euid: libc::uid_t = 0;
                            let mut egid: libc::gid_t = 0;
                            let ret = unsafe { libc::getpeereid(fd, &mut euid, &mut egid) };
                            if ret != 0 {
                                // Fail closed (W-05): never trust on query failure.
                                return Ok(None);
                            }
                            let my_uid = unsafe { libc::getuid() };
                            if euid != my_uid {
                                return Ok(None);
                            }
                        }
                    }

                    Ok(Some(SocketConnection::Unix(BufReader::new(stream))))
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
                Err(e) => Err(PlatformError::Io(e)),
            },
            #[cfg(windows)]
            SocketInner::Windows { pipe_name, .. } => {
                // Win32 FILE_FLAG_FIRST_PIPE_INSTANCE (0x00080000) guarantees that the server pipe is the
                // first instance, preventing pipe squatting / hijacking attacks.
                const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;

                // Create a new pipe instance and wait for a client to connect.
                // Each call creates a fresh instance so multiple clients can be
                // served sequentially.
                #[allow(unsafe_code)]
                let new_handle = unsafe {
                    windows_sys::Win32::System::Pipes::CreateNamedPipeW(
                        pipe_name.as_ptr(),
                        windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX
                            | FILE_FLAG_FIRST_PIPE_INSTANCE,
                        windows_sys::Win32::System::Pipes::PIPE_TYPE_BYTE
                            | windows_sys::Win32::System::Pipes::PIPE_READMODE_BYTE
                            | windows_sys::Win32::System::Pipes::PIPE_WAIT,
                        1,    // max instances
                        4096, // out buffer size
                        4096, // in buffer size
                        0,    // default timeout
                        std::ptr::null(),
                    )
                };

                if new_handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
                    return Err(PlatformError::Io(io::Error::last_os_error()));
                }

                // Wait for a client to connect to this new instance.
                #[allow(unsafe_code)]
                let ok = unsafe {
                    windows_sys::Win32::System::Pipes::ConnectNamedPipe(
                        new_handle,
                        std::ptr::null_mut(),
                    )
                };

                if ok == 0 {
                    let err = io::Error::last_os_error();
                    // I-03: a client can connect between CreateNamedPipeW and
                    // ConnectNamedPipe; the OS then reports ERROR_PIPE_CONNECTED,
                    // which means the connection succeeded.
                    const ERROR_PIPE_CONNECTED: i32 = 535;
                    if err.raw_os_error() != Some(ERROR_PIPE_CONNECTED) {
                        #[allow(unsafe_code)]
                        unsafe {
                            windows_sys::Win32::Foundation::CloseHandle(new_handle);
                        }
                        return Err(PlatformError::Io(err));
                    }
                }

                // Peer Credential Verification (Windows):
                // Verify that the connecting client is an authentic Forgum process to prevent PID spoofing and unauthorized IPC (CWE-285).
                #[allow(unsafe_code)]
                {
                    let mut client_pid: u32 = 0;
                    let ret = unsafe {
                        windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId(
                            new_handle,
                            &mut client_pid,
                        )
                    };
                    if ret == 0 || client_pid == 0 || !crate::spawn::is_forgum_process(client_pid) {
                        // Fail closed (W-05): no PID means no verified peer.
                        unsafe {
                            windows_sys::Win32::System::Pipes::DisconnectNamedPipe(new_handle);
                            windows_sys::Win32::Foundation::CloseHandle(new_handle);
                        }
                        return Ok(None);
                    }
                }

                Ok(Some(SocketConnection::Windows(new_handle)))
            }
        }
    }

    /// Remove the socket file (Unix) or do nothing (Windows).
    ///
    /// On Unix this removes the `.sock` file from the filesystem. On Windows,
    /// named pipes are kernel objects that are cleaned up when all handles are
    /// closed, so this is a no-op.
    pub fn cleanup(&self) {
        #[cfg(unix)]
        {
            let SocketInner::Unix { _path, .. } = &self.inner;
            let _ = std::fs::remove_file(_path);
        }
    }
}

impl Drop for DaemonSocket {
    fn drop(&mut self) {
        self.cleanup();
    }
}

impl DaemonSocket {
    /// Connect to an existing socket as a client.
    ///
    /// On Unix, connects to the Unix domain socket at `path`.
    /// On Windows, opens the named pipe derived from `path`.
    ///
    /// Returns a [`SocketConnection`] that can be used to send commands and
    /// read responses.
    pub fn connect(path: &Path) -> Result<SocketConnection, PlatformError> {
        #[cfg(unix)]
        {
            use std::os::unix::net::UnixStream;
            let stream = UnixStream::connect(path).map_err(PlatformError::Io)?;
            let timeout = Some(std::time::Duration::from_secs(5));
            let _ = stream.set_read_timeout(timeout);
            let _ = stream.set_write_timeout(timeout);
            Ok(SocketConnection::Unix(BufReader::new(stream)))
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};

            const GENERIC_READ_U32: u32 = 0x80000000;
            const GENERIC_WRITE_U32: u32 = 0x40000000;

            let pipe_name: Vec<u16> = std::ffi::OsStr::new(&path_to_pipe_name(path))
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            #[allow(unsafe_code)]
            let handle = unsafe {
                CreateFileW(
                    pipe_name.as_ptr(),
                    GENERIC_READ_U32 | GENERIC_WRITE_U32,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };

            if handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
                return Err(PlatformError::Io(io::Error::last_os_error()));
            }

            // Server Process Verification (Windows):
            // Verify that the named pipe server is an authentic Forgum process (CWE-285).
            #[allow(unsafe_code)]
            {
                let mut server_pid: u32 = 0;
                let ret = unsafe {
                    windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId(
                        handle,
                        &mut server_pid,
                    )
                };
                if ret == 0 || server_pid == 0 || !crate::spawn::is_forgum_process(server_pid) {
                    // Fail closed (W-05): an unverifiable server is rejected.
                    unsafe {
                        windows_sys::Win32::Foundation::CloseHandle(handle);
                    }
                    return Err(PlatformError::Io(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "connected named pipe server is not a verified forgum process",
                    )));
                }
            }

            Ok(SocketConnection::Windows(handle))
        }
    }
}

/// A single accepted IPC connection.
#[allow(missing_debug_implementations)]
pub enum SocketConnection {
    #[cfg(unix)]
    Unix(BufReader<std::os::unix::net::UnixStream>),
    #[cfg(windows)]
    Windows(windows_sys::Win32::Foundation::HANDLE),
}

impl SocketConnection {
    /// Read a newline-delimited command from the client.
    ///
    /// Returns `Ok(Some(line))` on success, `Ok(None)` on EOF.
    pub fn read_line(&mut self) -> Result<Option<String>, PlatformError> {
        // Enforce strict upper bound on IPC command line length (64 KB)
        // to prevent unbounded heap allocations and memory exhaustion DoS (CWE-400 / Mandate 2.I).
        const MAX_IPC_LINE_LENGTH: usize = 65_536;

        match self {
            #[cfg(unix)]
            Self::Unix(reader) => {
                let mut line = String::new();
                use std::io::Read;
                let mut limited = reader.by_ref().take(MAX_IPC_LINE_LENGTH as u64 + 1);
                match limited.read_line(&mut line) {
                    Ok(0) => Ok(None),
                    Ok(n) if n > MAX_IPC_LINE_LENGTH => Err(PlatformError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "IPC command line exceeds 64KB maximum limit",
                    ))),
                    Ok(_) => {
                        // Trim the trailing newline.
                        if line.ends_with('\n') {
                            line.pop();
                            if line.ends_with('\r') {
                                line.pop();
                            }
                        }
                        Ok(Some(line))
                    }
                    Err(ref e)
                        if e.kind() == io::ErrorKind::TimedOut
                            || e.kind() == io::ErrorKind::WouldBlock =>
                    {
                        Err(PlatformError::Io(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "IPC connection timed out waiting for line delimiter",
                        )))
                    }
                    Err(e) => Err(PlatformError::Io(e)),
                }
            }
            #[cfg(windows)]
            Self::Windows(handle) => {
                use std::time::{Duration, Instant};
                // Time-bounded read: the Unix branch has a 3s socket timeout;
                // the Windows pipe branch must not let a slowloris client
                // stall the single control thread forever (CWE-400, W-06).
                const READ_DEADLINE: Duration = Duration::from_secs(3);
                let deadline = Instant::now() + READ_DEADLINE;
                let mut line = Vec::new();
                let mut buf = [0u8; 1];

                loop {
                    if line.len() >= MAX_IPC_LINE_LENGTH {
                        return Err(PlatformError::Io(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "IPC command line exceeds 64KB maximum limit",
                        )));
                    }
                    // PeekNamedPipe never blocks: wait for a byte against the
                    // deadline instead of blocking inside ReadFile.
                    let mut available = 0u32;
                    // SAFETY: handle is a valid server pipe handle; a null
                    // buffer with zero length is a legal peek request, and
                    // available is a valid output pointer.
                    #[allow(unsafe_code)]
                    let peeked = unsafe {
                        windows_sys::Win32::System::Pipes::PeekNamedPipe(
                            *handle,
                            std::ptr::null_mut(),
                            0,
                            std::ptr::null_mut(),
                            &mut available,
                            std::ptr::null_mut(),
                        )
                    };
                    if peeked == 0 {
                        // Broken pipe: treat like EOF.
                        if line.is_empty() {
                            return Ok(None);
                        }
                        break;
                    }
                    if available == 0 {
                        if Instant::now() >= deadline {
                            return Err(PlatformError::Io(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "IPC connection timed out waiting for line delimiter",
                            )));
                        }
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    let mut bytes_read = 0u32;
                    // SAFETY: handle is valid (server pipe handle), buf is a
                    // valid 1-byte buffer, and bytes_read is a valid pointer
                    // for the output count. We pass null for OVERLAPPED
                    // since this is a blocking pipe, and we only read after
                    // PeekNamedPipe reported a byte is available.
                    #[allow(unsafe_code)]
                    let ok = unsafe {
                        windows_sys::Win32::Storage::FileSystem::ReadFile(
                            *handle,
                            buf.as_mut_ptr(),
                            1,
                            &mut bytes_read,
                            std::ptr::null_mut(),
                        )
                    };

                    if ok == 0 || bytes_read == 0 {
                        if line.is_empty() {
                            return Ok(None);
                        }
                        break;
                    }

                    if buf[0] == b'\n' {
                        break;
                    }
                    line.push(buf[0]);
                }

                // Strip trailing \r if present.
                if line.last() == Some(&b'\r') {
                    line.pop();
                }

                String::from_utf8(line)
                    .map(Some)
                    .map_err(|e| PlatformError::Io(io::Error::new(io::ErrorKind::InvalidData, e)))
            }
        }
    }

    /// Write a response to the client.
    pub fn write_response(&mut self, data: &str) -> Result<(), PlatformError> {
        match self {
            #[cfg(unix)]
            Self::Unix(reader) => {
                let stream = reader.get_mut();
                stream
                    .write_all(data.as_bytes())
                    .map_err(PlatformError::Io)?;
                stream.flush().map_err(PlatformError::Io)?;
                Ok(())
            }
            #[cfg(windows)]
            Self::Windows(handle) => {
                let bytes = data.as_bytes();
                let mut bytes_written = 0u32;
                // SAFETY: handle is valid (server pipe handle), bytes is a
                // valid buffer of known length, and bytes_written is a valid
                // output parameter. We pass null for OVERLAPPED since this
                // is a blocking pipe.
                #[allow(unsafe_code)]
                let ok = unsafe {
                    windows_sys::Win32::Storage::FileSystem::WriteFile(
                        *handle,
                        bytes.as_ptr(),
                        bytes.len() as u32,
                        &mut bytes_written,
                        std::ptr::null_mut(),
                    )
                };

                if ok == 0 {
                    return Err(PlatformError::Io(io::Error::last_os_error()));
                }
                Ok(())
            }
        }
    }
}

#[cfg(windows)]
impl Drop for SocketConnection {
    fn drop(&mut self) {
        let Self::Windows(handle) = self;
        // SAFETY: The handle is a valid server pipe handle or INVALID.
        // CloseHandle on INVALID_HANDLE_VALUE is a no-op per MSDN.
        #[allow(unsafe_code)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(*handle);
        }
    }
}

/// Convert a filesystem path to a Windows named pipe path.
///
/// Given `/tmp/Forgum/ctrl-session.sock` or
/// `C:\Users\...\Forgum\ctrl-session.pipe`, returns
/// `\\.\pipe\ctrl-session.sock` (or `.pipe`).
#[cfg(windows)]
fn path_to_pipe_name(path: &Path) -> String {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("forgum-ipc");
    let safe_name: String = file_name
        .chars()
        .filter(|&c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        .collect();
    let effective = if safe_name.is_empty() {
        "forgum-ipc"
    } else {
        &safe_name
    };
    format!("\\\\.\\pipe\\{}", effective)
}

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;

    #[test]
    fn path_to_pipe_name_extracts_filename() {
        let path = Path::new(r"C:\Users\test\AppData\Local\Forgum\ctrl-session.pipe");
        assert_eq!(path_to_pipe_name(path), r"\\.\pipe\ctrl-session.pipe");
    }

    #[test]
    fn path_to_pipe_name_unix_style_path() {
        let path = Path::new("/tmp/Forgum/ctrl-abc.sock");
        assert_eq!(path_to_pipe_name(path), r"\\.\pipe\ctrl-abc.sock");
    }
}

#[cfg(test)]
#[cfg(unix)]
mod unix_tests {
    use super::*;

    #[test]
    fn unix_bind_accept_cleanup_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let sock_path = tmp.path().join("test.sock");

        let socket = DaemonSocket::bind(&sock_path).unwrap();
        assert!(sock_path.exists());

        // Non-blocking accept with no client -> None.
        let conn = socket.accept().unwrap();
        assert!(conn.is_none());

        socket.cleanup();
        assert!(!sock_path.exists());
    }

    #[test]
    fn unix_stale_socket_removed_on_bind() {
        let tmp = tempfile::tempdir().unwrap();
        let sock_path = tmp.path().join("stale.sock");

        // Create a stale socket file.
        std::fs::write(&sock_path, b"stale").unwrap();
        assert!(sock_path.exists());

        // bind() should remove the stale file and succeed.
        let socket = DaemonSocket::bind(&sock_path).unwrap();
        assert!(sock_path.exists());
        socket.cleanup();
    }
}
