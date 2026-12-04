use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;

#[cfg(unix)]
mod unix;

#[derive(Deserialize)]
pub(crate) struct LocalRequest {
    pub path: String,
    pub method: String,
    pub body: Option<Value>,
}

#[derive(Serialize)]
pub(crate) struct LocalResponse {
    pub status: u16,
    pub body: Value,
}

impl LocalRequest {
    fn validate(&self) -> io::Result<()> {
        let path = self.path.split('?').next().unwrap_or_default();
        let local = path.starts_with("/local/") || path.starts_with("/v1/") || path == "/health";
        if !matches!(self.method.as_str(), "GET" | "POST")
            || !local
            || self.path.len() > 2048
            || self
                .path
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
            || path.contains(['%', '\\'])
            || path.contains("//")
            || path.split('/').any(|part| part == "." || part == "..")
            || path == "/local/events"
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "无效的本地请求。",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(crate) struct Core {
    #[cfg(unix)]
    inner: unix::CoreProcess,
}

impl Core {
    pub fn request(&self, request: LocalRequest) -> io::Result<LocalResponse> {
        request.validate()?;
        #[cfg(unix)]
        return self.inner.request(request);
        #[cfg(not(unix))]
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "当前原型尚未接通 Windows 核心。可打开合成示例。",
        ))
    }

    pub fn stop(&self) {
        #[cfg(unix)]
        self.inner.stop();
    }
}

#[cfg(any(unix, test))]
fn read_response(stream: impl io::Read) -> io::Result<LocalResponse> {
    use std::io::Read;
    const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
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
    use super::{read_response, LocalRequest};
    use serde_json::{json, Value};

    #[test]
    fn accepts_only_single_local_requests() {
        let mut request = LocalRequest {
            path: "/local/context".into(),
            method: "POST".into(),
            body: None,
        };
        assert!(request.validate().is_ok());
        for path in [
            "http://127.0.0.1/health",
            "/local/../health",
            "/local/%2e%2e",
            "/local/events?scope=all",
            "/local/context\r\nHost: elsewhere",
        ] {
            request.path = path.into();
            assert!(request.validate().is_err(), "{path:?}");
        }
    }

    #[test]
    fn preserves_core_reply_status_and_json_body() {
        for fixture in [
            include_str!("../../../../core/fixtures/contract/local-capture-and-access.json"),
            include_str!("../../../../core/fixtures/contract/local-project-permission.json"),
        ] {
            let examples: Vec<Value> = serde_json::from_str(fixture).unwrap();
            for example in examples {
                let name = &example["case"];
                let request: LocalRequest = serde_json::from_value(json!({
                    "path": example["path"], "method": example["method"], "body": example["request"],
                }))
                .unwrap();
                assert!(request.validate().is_ok(), "{name}");
                let body = &example["response"];
                let status = example["status"].as_u64().unwrap();
                let http =
                    format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\r\n{body}");
                let response = read_response(http.as_bytes()).unwrap();
                assert_eq!(
                    serde_json::to_value(response).unwrap(),
                    json!({
                        "status": status, "body": body
                    }),
                    "{name}"
                );
            }
        }
        assert!(read_response(&b"Not an HTTP response"[..]).is_err());
    }

    #[cfg(not(unix))]
    #[test]
    fn reports_the_missing_native_channel() {
        let request = LocalRequest {
            path: "/health".into(),
            method: "GET".into(),
            body: None,
        };
        let failure = super::Core::default().request(request).err().unwrap();
        assert_eq!(failure.kind(), std::io::ErrorKind::Unsupported);
    }
}
