//! "Bypass DPI", done inside the program (no driver, no helper tool):
//!
//! * **Names are looked up over HTTPS** (DNS-over-HTTPS to Cloudflare 1.1.1.1,
//!   then Google 8.8.8.8, both reached by IP), so a poisoned or filtered DNS
//!   answer can't block a site. Falls back to the system lookup.
//! * **The TLS hello is split**: the first TLS record (the ClientHello, which
//!   carries the site name in clear) is cut in two records in the middle of the
//!   site name, each sent as its own TCP packet. Filters that look for the name
//!   in one packet/record don't see it; servers put the records back together
//!   as TLS allows.
//!
//! Plain `http://` requests get their first packet split after one byte.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout, ShutdownHandle, Transport,
};
use ureq::Error;

// ------------------------------------------------------------------ TCP with a split hello

/// Opens TCP connections whose first write is split (see the module notes).
#[derive(Debug, Default)]
pub struct SplitTcpConnector;

impl<In: Transport> Connector<In> for SplitTcpConnector {
    type Out = Either<In, SplitTransport>;

    fn connect(&self, details: &ConnectionDetails, chained: Option<In>) -> Result<Option<Self::Out>, Error> {
        if chained.is_some() {
            return Ok(chained.map(Either::A));
        }
        let per_addr = details.timeout.not_zero().map(|d| *d);
        let mut last: Option<io::Error> = None;
        for addr in details.addrs.iter() {
            let res = match per_addr {
                Some(t) => TcpStream::connect_timeout(addr, t),
                None => TcpStream::connect(addr),
            };
            match res {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    let buffers = LazyBuffers::new(details.config.input_buffer_size(), details.config.output_buffer_size());
                    let host = details.uri.host().unwrap_or("").to_string();
                    let t = SplitTransport { stream: Arc::new(stream), buffers, first: true, host };
                    (details.register_shutdown)(Arc::downgrade(&t.stream) as Weak<dyn ShutdownHandle>)?;
                    return Ok(Some(Either::B(t)));
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut => last = Some(e),
                Err(e) => last = Some(e),
            }
        }
        match last {
            Some(e) if e.kind() == io::ErrorKind::TimedOut => Err(Error::Timeout(details.timeout.reason)),
            Some(e) => Err(Error::Io(e)),
            None => Err(Error::HostNotFound),
        }
    }
}

pub struct SplitTransport {
    stream: Arc<TcpStream>,
    buffers: LazyBuffers,
    first: bool,
    host: String,
}

impl std::fmt::Debug for SplitTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SplitTransport").field("addr", &self.stream.peer_addr().ok()).finish()
    }
}

fn io_err(e: io::Error, timeout: NextTimeout) -> Error {
    if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
        Error::Timeout(timeout.reason)
    } else {
        Error::Io(e)
    }
}

impl Transport for SplitTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        let t = timeout.for_write();
        if t.after.is_zero() {
            return Err(Error::Timeout(t.reason));
        }
        self.stream.set_write_timeout(t.not_zero().map(|d| *d)).map_err(Error::Io)?;
        let first = std::mem::take(&mut self.first);
        let out = &self.buffers.output()[..amount];
        let mut s = &*self.stream;
        if first {
            for piece in split_first_write(out, &self.host) {
                s.write_all(&piece).map_err(|e| io_err(e, t))?;
                s.flush().map_err(|e| io_err(e, t))?;
            }
            Ok(())
        } else {
            s.write_all(out).map_err(|e| io_err(e, t))
        }
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        let t = timeout.for_read();
        if t.after.is_zero() {
            return Err(Error::Timeout(t.reason));
        }
        self.stream.set_read_timeout(t.not_zero().map(|d| *d)).map_err(Error::Io)?;
        let buf = self.buffers.input_append_buf();
        let mut s = &*self.stream;
        let n = loop {
            match s.read(buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_err(e, t)),
            }
        };
        self.buffers.input_appended(n);
        Ok(n > 0)
    }

    fn is_open(&mut self) -> bool {
        let mut s = &*self.stream;
        if s.set_nonblocking(true).is_err() {
            return false;
        }
        let mut b = [0u8; 1];
        let open = matches!(s.read(&mut b), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        open && s.set_nonblocking(false).is_ok()
    }
}

/// The pieces the first write goes out in. A TLS handshake record is
/// re-framed as two records cut in the middle of `host` (or in half), each
/// sent separately; anything else is split after its first byte.
pub fn split_first_write(out: &[u8], host: &str) -> Vec<Vec<u8>> {
    if out.len() > 5 && out[0] == 0x16 && out[1] == 0x03 {
        let len = u16::from_be_bytes([out[3], out[4]]) as usize;
        if len > 8 && 5 + len <= out.len() {
            let payload = &out[5..5 + len];
            let cut = find(payload, host.as_bytes()).map(|i| i + host.len() / 2).unwrap_or(len / 2).clamp(1, len - 1);
            let record = |part: &[u8]| {
                let mut r = vec![0x16, out[1], out[2]];
                r.extend_from_slice(&(part.len() as u16).to_be_bytes());
                r.extend_from_slice(part);
                r
            };
            let mut pieces = vec![record(&payload[..cut]), record(&payload[cut..])];
            if out.len() > 5 + len {
                pieces.push(out[5 + len..].to_vec());
            }
            return pieces;
        }
    }
    if out.len() > 1 {
        vec![out[..1].to_vec(), out[1..].to_vec()]
    } else {
        vec![out.to_vec()]
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

// ------------------------------------------------------------------ DNS over HTTPS

/// Looks names up over HTTPS, with a 10-minute cache.
pub struct DohResolver {
    agent: ureq::Agent,
    cache: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
}

impl std::fmt::Debug for DohResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DohResolver").finish()
    }
}

impl Default for DohResolver {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(6)))
            .http_status_as_error(false)
            .build();
        DohResolver { agent: config.into(), cache: Mutex::new(HashMap::new()) }
    }
}

/// DNS-over-HTTPS JSON endpoints, reached by IP so they need no lookup themselves.
const DOH: [&str; 2] = ["https://1.1.1.1/dns-query", "https://8.8.8.8/resolve"];

impl DohResolver {
    /// IPv4 addresses for `host`, or empty when no DoH server answered.
    pub fn lookup(&self, host: &str) -> Vec<IpAddr> {
        if let Some((ips, at)) = self.cache.lock().unwrap().get(host) {
            if at.elapsed() < Duration::from_secs(600) {
                return ips.clone();
            }
        }
        for base in DOH {
            let Ok(mut resp) = self.agent.get(base).query("name", host).query("type", "A").header("Accept", "application/dns-json").call() else {
                continue;
            };
            if resp.status().as_u16() != 200 {
                continue;
            }
            let Ok(text) = resp.body_mut().read_to_string() else { continue };
            let ips = parse_doh_json(&text);
            if !ips.is_empty() {
                self.cache.lock().unwrap().insert(host.to_string(), (ips.clone(), Instant::now()));
                return ips;
            }
        }
        Vec::new()
    }
}

/// The A records in a DNS-JSON answer (`{"Answer":[{"type":1,"data":"1.2.3.4"}]}`).
pub fn parse_doh_json(text: &str) -> Vec<IpAddr> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Vec::new() };
    v["Answer"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|r| r["type"].as_u64() == Some(1))
                .filter_map(|r| r["data"].as_str()?.parse::<IpAddr>().ok())
                .collect()
        })
        .unwrap_or_default()
}

impl Resolver for DohResolver {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, Error> {
        let host = uri.host().unwrap_or("").trim_start_matches('[').trim_end_matches(']');
        let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("http") { 80 } else { 443 });
        let ips: Vec<IpAddr> = match host.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => self.lookup(host),
        };
        if ips.is_empty() {
            return DefaultResolver::default().resolve(uri, config, timeout);
        }
        let mut out = self.empty();
        for ip in ips.into_iter().take(16) {
            out.push(SocketAddr::new(ip, port));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_hello_is_reframed_in_two_records() {
        // A fake handshake record carrying the host name.
        let host = "e-hentai.org";
        let mut payload = vec![1u8, 0, 0, 40];
        payload.extend_from_slice(b"....");
        payload.extend_from_slice(host.as_bytes());
        payload.extend_from_slice(b"..........");
        let mut out = vec![0x16, 0x03, 0x01];
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        out.extend_from_slice(&payload);
        let pieces = split_first_write(&out, host);
        assert_eq!(pieces.len(), 2);
        // Each piece is a valid record; joined payloads give the original back.
        let mut joined = Vec::new();
        for p in &pieces {
            assert_eq!(&p[..3], &[0x16, 0x03, 0x01]);
            let n = u16::from_be_bytes([p[3], p[4]]) as usize;
            assert_eq!(n, p.len() - 5);
            joined.extend_from_slice(&p[5..]);
        }
        assert_eq!(joined, payload);
        // The host name is cut: neither piece contains it whole.
        assert!(pieces.iter().all(|p| find(p, host.as_bytes()).is_none()));
    }

    #[test]
    fn plain_requests_split_after_one_byte() {
        let pieces = split_first_write(b"GET / HTTP/1.1\r\n", "x");
        assert_eq!(pieces, vec![b"G".to_vec(), b"ET / HTTP/1.1\r\n".to_vec()]);
    }

    #[test]
    fn doh_answers() {
        let t = r#"{"Status":0,"Answer":[{"name":"x.","type":5,"data":"y."},{"name":"y.","type":1,"TTL":60,"data":"104.20.1.2"}]}"#;
        assert_eq!(parse_doh_json(t), vec!["104.20.1.2".parse::<IpAddr>().unwrap()]);
        assert!(parse_doh_json("nope").is_empty());
    }
}
