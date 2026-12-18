//! HTTP: one shared blocking client (ureq + rustls, no OpenSSL), with retries.

use crate::config::Settings;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug)]
pub enum NetError {
    /// The server answered with this status (404, 403 …).
    Status(u16),
    /// Connection, TLS, timeout or file error.
    Other(String),
    /// The user stopped the task.
    Cancelled,
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Status(s) => write!(f, "HTTP {s}"),
            NetError::Other(m) => write!(f, "{m}"),
            NetError::Cancelled => write!(f, "cancelled"),
        }
    }
}

pub type NetResult<T> = Result<T, NetError>;

/// Install the `ring` TLS backend once per process (ureq is built without a
/// default provider so it does not pull in aws-lc).
#[allow(deprecated)] // ring has no post-quantum key exchange; classic TLS 1.2/1.3 is fine here
pub fn init_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[derive(Clone)]
pub struct Net {
    agent: ureq::Agent,
    retries: u32,
    eh_cookies: Arc<String>,
}

impl Net {
    pub fn new(s: &Settings) -> Net {
        init_tls();
        let t = Duration::from_secs(s.timeout_secs as u64);
        let proxy = if s.proxy.trim().is_empty() {
            None
        } else {
            ureq::Proxy::new(s.proxy.trim()).ok()
        };
        let bypass = s.bypass_dpi && proxy.is_none();
        let config = ureq::Agent::config_builder()
            .user_agent(s.user_agent.clone())
            .timeout_connect(Some(t))
            .timeout_recv_response(Some(t))
            .http_status_as_error(false)
            .proxy(proxy)
            .build();
        let agent = if bypass {
            // "Bypass DPI": DNS over HTTPS + split TLS hello (see dpi.rs).
            use ureq::unversioned::transport::{Connector, RustlsConnector};
            let connector = ().chain(crate::dpi::SplitTcpConnector).chain(RustlsConnector::default());
            ureq::Agent::with_parts(config, connector, crate::dpi::DohResolver::default())
        } else {
            config.into()
        };
        Net { agent, retries: s.retries, eh_cookies: Arc::new(s.eh_cookies.clone()) }
    }

    fn request(&self, url: &str, referer: Option<&str>) -> NetResult<ureq::http::Response<ureq::Body>> {
        let mut req = self.agent.get(url);
        if let Some(r) = referer {
            req = req.header("Referer", r);
        }
        if url.contains("e-hentai.org") || url.contains("exhentai.org") {
            let mut cookie = String::from("nw=1");
            if !self.eh_cookies.trim().is_empty() {
                cookie.push_str("; ");
                cookie.push_str(self.eh_cookies.trim());
            }
            req = req.header("Cookie", &cookie);
        }
        let resp = req.call().map_err(|e| NetError::Other(e.to_string()))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(NetError::Status(status));
        }
        Ok(resp)
    }

    /// Run `f` up to `retries + 1` times; 4xx answers are final.
    fn with_retries<T>(&self, cancel: &dyn Fn() -> bool, mut f: impl FnMut() -> NetResult<T>) -> NetResult<T> {
        let mut attempt = 0;
        loop {
            if cancel() {
                return Err(NetError::Cancelled);
            }
            match f() {
                Ok(v) => return Ok(v),
                Err(NetError::Status(s)) if (400..500).contains(&s) && s != 429 => return Err(NetError::Status(s)),
                Err(NetError::Cancelled) => return Err(NetError::Cancelled),
                Err(e) => {
                    if attempt >= self.retries {
                        return Err(e);
                    }
                    attempt += 1;
                    // 1 s, 2 s, 4 s … capped at 8 s, checking for cancel meanwhile.
                    let wait = Duration::from_millis(1000u64 << (attempt - 1).min(3));
                    let step = Duration::from_millis(100);
                    let mut waited = Duration::ZERO;
                    while waited < wait {
                        if cancel() {
                            return Err(NetError::Cancelled);
                        }
                        std::thread::sleep(step);
                        waited += step;
                    }
                }
            }
        }
    }

    pub fn get_text(&self, url: &str, referer: Option<&str>) -> NetResult<String> {
        self.with_retries(&|| false, || {
            let mut resp = self.request(url, referer)?;
            resp.body_mut()
                .with_config()
                .limit(32 * 1024 * 1024)
                .read_to_string()
                .map_err(|e| NetError::Other(e.to_string()))
        })
    }

    pub fn get_bytes(&self, url: &str, referer: Option<&str>, limit: u64) -> NetResult<Vec<u8>> {
        self.with_retries(&|| false, || {
            let mut resp = self.request(url, referer)?;
            resp.body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .map_err(|e| NetError::Other(e.to_string()))
        })
    }

    /// Stream `url` into `dest` (through a `.part` file). Returns the byte count.
    pub fn download_to(
        &self,
        url: &str,
        referer: Option<&str>,
        dest: &Path,
        cancel: &dyn Fn() -> bool,
        progress: &dyn Fn(u64),
    ) -> NetResult<u64> {
        let part = dest.with_extension(format!(
            "{}.part",
            dest.extension().and_then(|e| e.to_str()).unwrap_or("bin")
        ));
        let result = self.with_retries(cancel, || {
            let resp = self.request(url, referer)?;
            let mut reader = resp.into_body().into_reader();
            let mut file = std::fs::File::create(&part).map_err(|e| NetError::Other(format!("{}: {e}", part.display())))?;
            let mut buf = vec![0u8; 64 * 1024];
            let mut total = 0u64;
            loop {
                if cancel() {
                    return Err(NetError::Cancelled);
                }
                let n = reader.read(&mut buf).map_err(|e| NetError::Other(e.to_string()))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n]).map_err(|e| NetError::Other(e.to_string()))?;
                total += n as u64;
                progress(n as u64);
            }
            file.flush().map_err(|e| NetError::Other(e.to_string()))?;
            if total == 0 {
                return Err(NetError::Other("empty response".into()));
            }
            Ok(total)
        });
        match result {
            Ok(n) => {
                std::fs::rename(&part, dest).map_err(|e| NetError::Other(e.to_string()))?;
                Ok(n)
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                Err(e)
            }
        }
    }
}
