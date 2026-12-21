//! HTTP/1.1 over cupsd's domain socket: one request per connection, the body framed by
//! Content-Length (what cupsd sends) or chunked.

use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// A request's bytes: the head, then the body.
pub(crate) fn encode(method: &str, path: &str, content_type: &str, auth: Option<&str>, body: &[u8]) -> Vec<u8> {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if !body.is_empty() || method == "POST" {
        head.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n", body.len()));
    }
    if let Some(auth) = auth {
        head.push_str(&format!("Authorization: {auth}\r\n"));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

/// The status, the headers, and the head's length.
type Head = (u16, Vec<(String, String)>, usize);

/// The status line and headers, when the whole head is in `buf`: (status, headers, the head's length).
fn head(buf: &[u8]) -> Option<Result<Head, Error>> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let text = String::from_utf8_lossy(&buf[..end - 4]);
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.strip_prefix("HTTP/1."))
        .and_then(|l| l.get(2..5))
        .and_then(|s| s.parse::<u16>().ok());
    let Some(status) = status else {
        return Some(Err(Error::Parse("not an HTTP response".into())));
    };
    let headers =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    Some(Ok((status, headers, end)))
}

/// The largest chunk read: cupsd's answers (lists, PPDs) are far smaller.
const MAX_CHUNK: usize = 64 << 20;
/// The most that's read of one response before it's given up.
const MAX_RESPONSE: usize = 2 * MAX_CHUNK;

/// A chunked body, when it's complete in `buf`.
fn dechunk(buf: &[u8]) -> Option<Result<Vec<u8>, Error>> {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let line_end = buf[at..].windows(2).position(|w| w == b"\r\n")? + at;
        let size = String::from_utf8_lossy(&buf[at..line_end]);
        let size = size.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size, 16) else {
            return Some(Err(Error::Parse(format!("bad chunk size {size:?}"))));
        };
        let start = line_end + 2;
        if size == 0 {
            return Some(Ok(out));
        }
        // A size that overflows, or more than any answer of cupsd's, is refused rather than
        // waited for (or panicking on the sum; the Fable review's C2-7).
        let Some(end) = start.checked_add(size).filter(|_| size <= MAX_CHUNK) else {
            return Some(Err(Error::Parse(format!("chunk too large ({size} bytes)"))));
        };
        if buf.len() < end + 2 {
            return None;
        }
        out.extend_from_slice(&buf[start..end]);
        at = end + 2;
    }
}

/// Reads a whole response from what arrives in `buf` as it grows; `eof` when the peer closed.
pub(crate) fn parse(mut buf: &[u8], eof: bool) -> Option<Result<Response, Error>> {
    let (status, headers, len) = loop {
        let (status, headers, len) = match head(buf) {
            None if eof => return Some(Err(Error::Parse("the connection closed before a response".into()))),
            None => return None,
            Some(Err(e)) => return Some(Err(e)),
            Some(Ok(h)) => h,
        };
        // An interim 100 Continue: the real response follows. (A loop, not a call of itself: a
        // peer that sends nothing but interim responses would otherwise use up the stack.)
        if !(100..200).contains(&status) {
            break (status, headers, len);
        }
        buf = &buf[len..];
    };
    let get = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let rest = &buf[len..];
    let body = if get("Transfer-Encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        match dechunk(rest) {
            None if eof => return Some(Err(Error::Parse("a chunked body was cut short".into()))),
            None => return None,
            Some(b) => b,
        }
    } else if let Some(n) = get("Content-Length").and_then(|v| v.parse::<usize>().ok()) {
        if rest.len() < n {
            if eof {
                return Some(Err(Error::Parse("the body was cut short".into())));
            }
            return None;
        }
        Ok(rest[..n].to_vec())
    } else if eof {
        Ok(rest.to_vec())
    } else {
        return None;
    };
    Some(body.map(|body| Response { status, headers, body }))
}

fn not_running(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
}

/// Sends one request and reads its response, within `limit`.
pub(crate) async fn send(socket: &Path, request: &[u8], limit: Duration) -> Result<Response, Error> {
    let go = async {
        let mut stream = UnixStream::connect(socket)
            .await
            .map_err(|e| if not_running(&e) { Error::NotRunning } else { Error::Io(e) })?;
        // cupsd may answer (401) before it has read a long body and close: its answer still counts.
        let wrote = stream.write_all(request).await;
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 16384];
        loop {
            let n = match stream.read(&mut chunk).await {
                Ok(n) => n,
                // A reset after a whole answer (cupsd closing on an unread body): read what came.
                Err(_) if !buf.is_empty() => 0,
                Err(e) => return Err(Error::Io(e)),
            };
            buf.extend_from_slice(&chunk[..n]);
            // At the end of the stream there's always an answer.
            if let Some(done) = parse(&buf, n == 0) {
                // Closed with no response after a write that failed: the write's error says why.
                return match wrote {
                    Err(e) if n == 0 && done.is_err() => Err(Error::Io(e)),
                    _ => done,
                };
            }
            // Never more than any answer of cupsd's, whatever the peer goes on sending.
            if buf.len() > MAX_RESPONSE {
                return Err(Error::Parse("the response is too large".into()));
            }
        }
    };
    tokio::time::timeout(limit, go).await.map_err(|_| Error::Timeout)?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chunk size that would overflow, or one far larger than any answer, is an error, not a
    /// panic or a wait for ever (the Fable review's C2-7).
    #[test]
    fn a_huge_chunk_size_is_refused() {
        for size in ["ffffffffffffffff", "10000001"] {
            let buf = format!("{size}\r\nabc\r\n0\r\n\r\n");
            assert!(matches!(dechunk(buf.as_bytes()), Some(Err(_))), "{size}");
        }
        assert_eq!(dechunk(b"3\r\nabc\r\n0\r\n\r\n").unwrap().unwrap(), b"abc");
    }

    #[test]
    fn a_request_has_its_length_and_the_authorization_when_given() {
        let r = String::from_utf8(encode("POST", "/admin/", "application/ipp", Some("PeerCred anna"), b"abc")).unwrap();
        assert!(r.starts_with("POST /admin/ HTTP/1.1\r\nHost: localhost\r\n"), "{r}");
        assert!(r.contains("Content-Length: 3\r\n"), "{r}");
        assert!(r.contains("Authorization: PeerCred anna\r\n"), "{r}");
        assert!(r.ends_with("\r\n\r\nabc"), "{r}");
        let g = String::from_utf8(encode("GET", "/printers/x.ppd", "", None, b"")).unwrap();
        assert!(!g.contains("Content-Length") && !g.contains("Authorization"), "{g}");
    }

    #[test]
    fn a_response_is_whole_only_when_its_body_is() {
        let full = b"HTTP/1.1 200 OK\r\nServer: CUPS/2.4 IPP/2.1\r\nContent-Length: 5\r\n\r\nhello";
        assert!(parse(&full[..30], false).is_none());
        assert!(parse(&full[..full.len() - 1], false).is_none());
        let r = parse(full, false).unwrap().unwrap();
        assert_eq!((r.status, r.body.as_slice(), r.header("server")), (200, &b"hello"[..], Some("CUPS/2.4 IPP/2.1")));
        assert!(matches!(parse(&full[..full.len() - 1], true), Some(Err(Error::Parse(_)))));
    }

    #[test]
    fn chunked_bodies_and_interim_responses_are_read() {
        let r = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=y\r\nde\r\n0\r\n\r\n";
        let got = parse(r, false).unwrap().unwrap();
        assert_eq!((got.status, got.body), (200, b"abcde".to_vec()));
        assert!(parse(&r[..r.len() - 8], false).is_none());
    }

    /// A peer that closes without reading the request or answering: the failed write is what's
    /// said, not that no response came (old R1-13: that branch couldn't be reached).
    #[tokio::test]
    async fn a_write_that_fails_says_why() {
        let dir = std::env::temp_dir().join(format!("lituus-http-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("closes.sock");
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            drop(s);
        });
        let got = send(&path, &vec![b'x'; 8 << 20], Duration::from_secs(5)).await;
        assert!(matches!(got, Err(Error::Io(_))), "{got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Interim responses without end are read through, not nested call by call: 200,000 of them
    /// overflowed the stack.
    #[test]
    fn many_interim_responses_dont_use_up_the_stack() {
        let mut r = b"HTTP/1.1 100 Continue\r\n\r\n".repeat(200_000);
        assert!(parse(&r, false).is_none());
        r.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        assert_eq!(parse(&r, false).unwrap().unwrap().body, b"ok");
    }

    #[test]
    fn a_refusal_keeps_its_challenge() {
        let r = b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"CUPS\", PeerCred, Local trc=\"y\"\r\nContent-Length: 0\r\n\r\n";
        let got = parse(r, false).unwrap().unwrap();
        assert_eq!(got.status, 401);
        assert!(got.header("www-authenticate").unwrap().contains("PeerCred"));
    }

    #[tokio::test]
    async fn no_socket_is_not_running() {
        let dir = std::env::temp_dir().join(format!("lituus-print-none-{}", std::process::id()));
        let got = send(&dir.join("cups.sock"), b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(1)).await;
        assert!(matches!(got, Err(Error::NotRunning)), "{got:?}");
    }
}
