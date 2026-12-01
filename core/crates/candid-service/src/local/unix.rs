//! Private Unix socket for the App channel. Request dispatch and the change feed are transport-independent.

use super::{serve_connection, Core};
use crate::http::Conn;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Longest socket path macOS accepts is 103 bytes; keep a margin.
pub const MAX_SOCKET_PATH: usize = 100;

/// The default socket for a run directory.
pub fn default_socket(run_dir: &Path) -> PathBuf {
    run_dir.join("core.sock")
}

impl Conn for UnixStream {
    fn read_timeout(&self, t: Option<Duration>) -> std::io::Result<()> {
        self.set_read_timeout(t)
    }
    fn write_timeout(&self, t: Option<Duration>) -> std::io::Result<()> {
        self.set_write_timeout(t)
    }
    fn close(&self) {
        let _ = self.shutdown(std::net::Shutdown::Both);
    }
}

/// Creates the socket's directory 0700 when missing and refuses a directory others can write or another user owns.
fn private_parent(path: &Path) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    if !dir.exists() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        return Ok(());
    }
    let meta = std::fs::metadata(dir)?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    if meta.uid() != uid {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} 不属于当前用户", dir.display())));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Binds the socket 0600. A socket file nobody answers on is stale and replaced; a live one means another core is
/// running (`AddrInUse`).
pub fn bind_private(path: &Path) -> std::io::Result<UnixListener> {
    if path.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("套接字路径过长（{} 字节）", path.as_os_str().len())));
    }
    private_parent(path)?;
    if std::fs::symlink_metadata(path).is_ok() {
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "另一个核心进程正在运行"));
        }
        std::fs::remove_file(path)?;
    }
    // No umask juggling (it is process-wide): the directory is already 0700, so nobody else can reach the socket in
    // the moment before it is narrowed to 0600.
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// The Unix-socket server: one accept thread and a fixed pool of workers.
pub struct LocalServer {
    pub path: PathBuf,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
    workers: Vec<JoinHandle<()>>,
    inode: u64,
}

impl LocalServer {
    pub fn start(listener: UnixListener, path: &Path, workers: usize, core: Arc<Core>) -> std::io::Result<LocalServer> {
        let inode = std::fs::metadata(path).map(|m| m.ino()).unwrap_or(0);
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<UnixStream>();
        let rx = Arc::new(Mutex::new(rx));
        let mut pool = Vec::new();
        for i in 0..workers.max(1) {
            let (rx, core) = (rx.clone(), core.clone());
            pool.push(std::thread::Builder::new().name(format!("candid-local-{i}")).spawn(move || loop {
                let next = rx.lock().map(|r| r.recv());
                match next {
                    Ok(Ok(stream)) => serve_connection(&core, stream),
                    _ => break,
                }
            })?);
        }
        let stop_flag = stop.clone();
        // Waits in poll(2) with a timeout rather than a blocking accept: a stop must not depend on reaching the socket
        // file, which may already be gone (a deleted run directory) when the App goes away.
        let fd = listener.as_raw_fd();
        let accept = std::thread::Builder::new().name("candid-local-accept".into()).spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                // SAFETY: one valid pollfd for the listener, which this thread owns.
                let ready = unsafe { libc::poll(&mut pfd, 1, 500) };
                if ready <= 0 || stop_flag.load(Ordering::SeqCst) {
                    continue;
                }
                if let Ok((s, _)) = listener.accept() {
                    if tx.send(s).is_err() {
                        break;
                    }
                }
            }
        })?;
        Ok(LocalServer { path: path.to_path_buf(), stop, accept: Some(accept), workers: pool, inode })
    }

    /// Stops accepting, finishes running requests and removes the socket file if it is still ours.
    pub fn stop(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = UnixStream::connect(&self.path); // wakes the accept loop at once when the file is still there
        if let Some(a) = self.accept.take() {
            let _ = a.join();
        }
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
        if std::fs::metadata(&self.path).map(|m| m.ino()).ok() == Some(self.inode) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A minimal client for the local channel (tests and scripts; the App has its own in Swift).
pub fn local_request(socket: &Path, method: &str, path: &str, body: &[u8]) -> std::io::Result<(u16, Vec<u8>)> {
    let mut s = UnixStream::connect(socket)?;
    s.set_read_timeout(Some(Duration::from_secs(120)))?;
    let head = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    s.write_all(head.as_bytes())?;
    s.write_all(body)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| std::io::Error::other("bad response"))?;
    let status = String::from_utf8_lossy(&raw[..split]).split(' ').nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    Ok((status, raw[split + 4..].to_vec()))
}
