use super::{LocalRequest, LocalResponse};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_RESPONSE: u64 = 16 * 1024 * 1024;

#[derive(Default, Clone)]
pub(super) struct CoreProcess {
    running: Arc<Mutex<Option<RunningCore>>>,
}

impl CoreProcess {
    pub(super) fn request(&self, request: LocalRequest) -> io::Result<LocalResponse> {
        let socket = {
            let mut running = self
                .running
                .lock()
                .map_err(|_| io::Error::other("核心进程状态不可用。"))?;
            if let Some(process) = running.as_mut() {
                if process.child.try_wait()?.is_some() {
                    *running = None;
                }
            }
            if running.is_none() {
                *running = Some(RunningCore::start()?);
            }
            running
                .as_ref()
                .expect("running core was just started")
                .socket
                .clone()
        };
        let mut stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(6)))?;
        stream.set_write_timeout(Some(Duration::from_secs(6)))?;
        let body = request
            .body
            .as_ref()
            .map(serde_json::to_vec)
            .transpose()?
            .unwrap_or_default();
        write!(
            stream,
            "{} {} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            request.method,
            request.path,
            body.len()
        )?;
        stream.write_all(&body)?;
        read_response(&mut stream)
    }

    pub(super) fn stop(&self) {
        let old = self
            .running
            .lock()
            .ok()
            .and_then(|mut running| running.take());
        drop(old);
    }
}

struct RunningCore {
    child: Child,
    socket: PathBuf,
    _directory: tempfile::TempDir,
}

impl RunningCore {
    fn start() -> io::Result<Self> {
        let executable = std::env::var_os("CANDID_WINDOWS_CORE_BIN")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "原型没有配置核心路径。可打开合成示例。",
                )
            })?;
        let directory = tempfile::Builder::new().prefix("cw-").tempdir()?;
        let socket = directory.path().join("c.sock");
        let child = Command::new(executable)
            .arg("serve")
            .arg("--root")
            .arg(directory.path().join("library"))
            .arg("--run-dir")
            .arg(directory.path().join("run"))
            .arg("--socket")
            .arg(&socket)
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut core = Self {
            child,
            socket,
            _directory: directory,
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = core.child.try_wait()? {
                return Err(io::Error::other(format!("隔离核心已退出（{status}）。")));
            }
            if UnixStream::connect(&core.socket).is_ok() {
                return Ok(core);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "等待隔离核心连接超时。",
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for RunningCore {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_response(stream: impl Read) -> io::Result<LocalResponse> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "无效的核心回复。");
    let mut raw = Vec::new();
    stream.take(MAX_RESPONSE + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_RESPONSE {
        return Err(invalid());
    }
    let split = raw
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .ok_or_else(invalid)?;
    let headers = std::str::from_utf8(&raw[..split]).map_err(|_| invalid())?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|value| (100..600).contains(value))
        .ok_or_else(invalid)?;
    let body = serde_json::from_slice(&raw[split + 4..]).map_err(|_| invalid())?;
    Ok(LocalResponse { status, body })
}

#[cfg(test)]
mod tests {
    use super::read_response;
    use serde_json::json;

    #[test]
    fn preserves_status_and_json_error_body() {
        let input: &[u8] = b"HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\n\r\n{\"error\":{\"code\":\"denied\"}}";
        let response = read_response(input).unwrap();
        assert_eq!(response.status, 403);
        assert_eq!(response.body, json!({"error": {"code": "denied"}}));
        assert!(read_response(&b"Not an HTTP response"[..]).is_err());
    }
}
