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

#[cfg(test)]
mod tests {
    use super::LocalRequest;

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
}
