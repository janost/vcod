//! Plain `http://` GET for the www download redirect
//! (docs/research/cod15-protocol-diff.md, "HTTP downloads"). Retail fetches
//! through libwww, whose protocol modules are HTTP, FTP, Gopher, News and
//! File; there is no TLS, so `https://` is refused like any other scheme.

use anyhow::{Context, bail};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A read that waits longer than this fails the transfer.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Location hops followed before giving up.
const MAX_REDIRECTS: usize = 5;
/// The most a response's status line and headers may take, and how long.
const MAX_HEAD: u64 = 64 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);

/// A socket whose reads fail once `cancel` is set or, while reading the
/// head, once `deadline` passes: a host dripping bytes no longer holds the
/// thread past the read timeout's reach.
pub struct Guarded<'a> {
    pub sock: TcpStream,
    pub deadline: Option<Instant>,
    pub cancel: &'a AtomicBool,
}

impl Read for Guarded<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled"));
        }
        if self.deadline.is_some_and(|d| Instant::now() > d) {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.sock.read(buf)
    }
}

impl<'a> Guarded<'a> {
    /// `sock` with the head's deadline from now.
    pub fn head(sock: TcpStream, cancel: &'a AtomicBool) -> Self {
        Guarded {
            sock,
            deadline: Some(Instant::now() + HEAD_TIMEOUT),
            cancel,
        }
    }
}

/// The status line and the header lines up to the blank one, line ends
/// trimmed; at most [`MAX_HEAD`] bytes of them.
pub fn read_head(r: &mut impl BufRead) -> anyhow::Result<Vec<String>> {
    let mut left = MAX_HEAD;
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let n = Read::take(&mut *r, left).read_line(&mut line)?;
        left -= n as u64;
        if !line.ends_with('\n') {
            if left == 0 {
                bail!("HTTP head over {MAX_HEAD} bytes");
            }
            bail!("connection closed inside the HTTP head");
        }
        let l = line.trim_end();
        if l.is_empty() && !lines.is_empty() {
            return Ok(lines);
        }
        lines.push(l.to_string());
    }
}

/// Whitespace and control characters, which would split the request line.
fn refuse_unsafe(url: &str) -> anyhow::Result<()> {
    if url.bytes().any(|b| b <= b' ' || b == 0x7f) {
        bail!("bad URL {url:?}");
    }
    Ok(())
}

/// `http://host[:port]/path` split into its parts.
#[derive(Debug, PartialEq, Eq)]
pub struct Url {
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Parse an absolute `http://` URL. Whitespace and control characters are
/// refused: the path goes into a request line verbatim.
pub fn parse_url(url: &str) -> anyhow::Result<Url> {
    refuse_unsafe(url)?;
    let Some(rest) = url
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("http://"))
        .map(|_| &url[7..])
    else {
        bail!("{url} is not an http:// URL");
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>()
                .with_context(|| format!("bad port in {url}"))?,
        ),
        None => (authority, 80),
    };
    if host.is_empty() {
        bail!("no host in {url}");
    }
    Ok(Url {
        host: host.to_string(),
        port,
        path: path.to_string(),
    })
}

/// Whether `ip` is this machine's or a private network's, or nobody's:
/// where a server on the internet has no web server for its players.
/// 100.64/10 is a provider's inner network or a VPN's.
fn is_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let [b0, b1, ..] = a.octets();
            b0 == 0
                || (b0 == 100 && b1 & 0xc0 == 64)
                || a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || a.is_broadcast()
                || a.is_multicast()
        }
        IpAddr::V6(a) => {
            a.is_loopback()
                || a.is_unspecified()
                || a.is_unique_local()
                || a.is_unicast_link_local()
                || a.is_multicast()
        }
    }
}

/// The address of `url`'s host to fetch from. The server chose the URL, so
/// one on the player's own network ([`is_local`]) is refused, unless the
/// game server `from` sits on such a network itself. Retail asks any.
fn address(url: &Url, from: Option<IpAddr>) -> anyhow::Result<SocketAddr> {
    let mut found = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .with_context(|| format!("cannot resolve {}", url.host))?
        .peekable();
    if found.peek().is_none() {
        bail!("no address for {}", url.host);
    }
    let lan = from.is_some_and(is_local);
    found.find(|a| lan || !is_local(a.ip())).with_context(|| {
        format!(
            "the server sends its files from {}, an address on your own network",
            url.host
        )
    })
}

/// One GET running on its own thread, writing the body into a file.
/// Dropping it stops the thread at its next read.
pub struct Fetch {
    received: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Fetch {
    /// Start fetching `url` into `out` for the game server at `from`
    /// ([`address`]; `None` counts as one on the internet). A body longer
    /// than `limit` bytes, or shorter than its `Content-Length`, fails the
    /// transfer.
    pub fn spawn(url: &str, out: File, limit: u64, from: Option<IpAddr>) -> anyhow::Result<Fetch> {
        Self::spawn_timed(url, out, limit, from, CONNECT_TIMEOUT)
    }

    /// [`Self::spawn`] with `connect` for the connect timeout (CoD4's
    /// libwww waits 30 s, cod4-handshake.md 11).
    pub fn spawn_timed(
        url: &str,
        out: File,
        limit: u64,
        from: Option<IpAddr>,
        connect: Duration,
    ) -> anyhow::Result<Fetch> {
        let first = parse_url(url)?;
        let received = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (counter, stop) = (received.clone(), cancel.clone());
        let url = url.to_string();
        let handle = std::thread::Builder::new()
            .name("www-download".into())
            .spawn(move || {
                let find = |u: &Url| address(u, from);
                get(&url, first, out, &counter, &stop, limit, connect, find)
            })
            .context("cannot start the download thread")?;
        Ok(Fetch {
            received,
            cancel,
            handle: Some(handle),
        })
    }

    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    /// `Some` once the transfer ended, with its outcome; `None` while it runs.
    pub fn poll(&mut self) -> Option<anyhow::Result<()>> {
        if !self.handle.as_ref()?.is_finished() {
            return None;
        }
        let h = self.handle.take()?;
        Some(
            h.join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("download thread panicked"))),
        )
    }
}

impl Drop for Fetch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn get(
    original: &str,
    mut url: Url,
    mut out: File,
    received: &AtomicU64,
    cancel: &AtomicBool,
    limit: u64,
    connect: Duration,
    find: impl Fn(&Url) -> anyhow::Result<SocketAddr>,
) -> anyhow::Result<()> {
    for _ in 0..=MAX_REDIRECTS {
        let addr = find(&url)?;
        let mut sock = TcpStream::connect_timeout(&addr, connect)
            .with_context(|| format!("cannot connect to {addr}"))?;
        sock.set_read_timeout(Some(READ_TIMEOUT))?;
        sock.set_write_timeout(Some(READ_TIMEOUT))?;
        let host = if url.port == 80 {
            url.host.clone()
        } else {
            format!("{}:{}", url.host, url.port)
        };
        // HTTP/1.0 so the body is never chunked and ends at the close. One
        // write: a server may answer and close before a second.
        let req = format!(
            "GET {} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: vcod\r\nAccept: */*\r\n\
             Connection: close\r\n\r\n",
            url.path
        );
        sock.write_all(req.as_bytes())?;
        let mut r = BufReader::new(Guarded::head(sock, cancel));
        let head = read_head(&mut r)?;
        r.get_mut().deadline = None;
        let status: u16 = head[0]
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .with_context(|| format!("bad HTTP status line {:?}", head[0]))?;
        let mut length = None;
        let mut location = None;
        for h in &head[1..] {
            if let Some((k, v)) = h.split_once(':') {
                let v = v.trim();
                if k.eq_ignore_ascii_case("content-length") {
                    length = v.parse::<u64>().ok();
                } else if k.eq_ignore_ascii_case("location") {
                    location = Some(v.to_string());
                }
            }
        }
        match status {
            200 => {}
            301 | 302 | 303 | 307 | 308 => {
                let to = location.context("redirect without a Location")?;
                url = if to.starts_with('/') {
                    refuse_unsafe(&to)?;
                    Url { path: to, ..url }
                } else {
                    parse_url(&to)?
                };
                continue;
            }
            _ => bail!("{original}: HTTP {status}"),
        }
        if length.is_some_and(|n| n > limit) {
            bail!("{original} is {} bytes, over {limit}", length.unwrap());
        }
        let mut buf = [0u8; 16384];
        let mut got = 0u64;
        loop {
            let n = r.read(&mut buf)?;
            if cancel.load(Ordering::Relaxed) {
                bail!("{original}: cancelled");
            }
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > limit {
                bail!("{original} sent more than {limit} bytes");
            }
            out.write_all(&buf[..n])?;
            received.store(got, Ordering::Relaxed);
        }
        if let Some(n) = length
            && got != n
        {
            bail!("{original}: {got} of {n} bytes before the connection closed");
        }
        out.flush()?;
        return Ok(());
    }
    bail!("{original}: more than {MAX_REDIRECTS} redirects")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    #[test]
    fn urls_split_into_host_port_and_path() {
        assert_eq!(
            parse_url("http://203.0.113.5:23140/main/foo.pk3").unwrap(),
            Url {
                host: "203.0.113.5".into(),
                port: 23140,
                path: "/main/foo.pk3".into()
            }
        );
        assert_eq!(parse_url("HTTP://example.org").unwrap().path, "/");
        assert_eq!(parse_url("http://example.org/a").unwrap().port, 80);
        assert!(parse_url("https://example.org/a").is_err());
        assert!(parse_url("ftp://example.org/a").is_err());
        assert!(parse_url("http://example.org/a b").is_err());
        assert!(parse_url("http://example.org/a\r\nX: y").is_err());
        assert!(parse_url("http:///a").is_err());
    }

    /// Serve each canned response to one connection, in order, returning
    /// the requests seen.
    fn serve(responses: Vec<Vec<u8>>) -> (u16, JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for resp in responses {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut req = String::new();
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    req.push_str(&line);
                    if line.trim_end().is_empty() {
                        break;
                    }
                }
                seen.push(req);
                let mut s = s;
                let _ = s.write_all(&resp);
            }
            seen
        });
        (port, h)
    }

    const LAN: Option<IpAddr> = Some(IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 1, 20)));
    const PUBLIC: Option<IpAddr> = Some(IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 5)));

    fn run(url: &str, limit: u64) -> (anyhow::Result<()>, Vec<u8>) {
        run_from(url, limit, LAN)
    }

    fn run_from(url: &str, limit: u64, from: Option<IpAddr>) -> (anyhow::Result<()>, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        let mut f = Fetch::spawn(url, File::create(&path).unwrap(), limit, from).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let res = loop {
            if let Some(r) = f.poll() {
                break r;
            }
            assert!(Instant::now() < deadline, "fetch hung");
            std::thread::sleep(Duration::from_millis(5));
        };
        (res, std::fs::read(&path).unwrap())
    }

    #[test]
    fn a_200_body_lands_in_the_file_after_a_redirect() {
        let (port, h) = serve(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /real/foo.pk3\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
        ]);
        let (res, body) = run(&format!("http://127.0.0.1:{port}/main/foo.pk3"), 100);
        res.unwrap();
        assert_eq!(body, b"hello");
        let seen = h.join().unwrap();
        assert!(seen[0].starts_with("GET /main/foo.pk3 HTTP/1.0\r\n"));
        assert!(seen[0].contains(&format!("Host: 127.0.0.1:{port}\r\n")));
        assert!(seen[1].starts_with("GET /real/foo.pk3 "));
    }

    #[test]
    fn local_addresses_are_told_from_public_ones() {
        for local in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.0.1",
            "169.254.169.254",
            "100.100.1.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "::ffff:192.168.0.1",
        ] {
            assert!(is_local(local.parse().unwrap()), "{local}");
        }
        for public in ["203.0.113.5", "172.32.0.1", "100.128.0.1", "2001:db8::1"] {
            assert!(!is_local(public.parse().unwrap()), "{public}");
        }
    }

    /// A server on the internet sends nobody to an address on the player's
    /// own network: no connection reaches the listener there.
    #[test]
    fn a_public_server_cannot_point_at_the_players_network() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let port = l.local_addr().unwrap().port();
        for (host, from) in [
            ("127.0.0.1", PUBLIC),
            ("localhost", PUBLIC),
            ("127.0.0.1", None),
        ] {
            let (res, body) = run_from(&format!("http://{host}:{port}/x"), 100, from);
            let e = res.unwrap_err().to_string();
            assert!(e.contains(host) && e.contains("your own network"), "{e}");
            assert!(body.is_empty());
        }
        assert!(l.accept().is_err(), "a connection reached the listener");
    }

    /// Each Location's address is judged like the first URL's: a local
    /// server's players follow it anywhere, others only to public ones.
    #[test]
    fn a_locations_address_is_checked_like_the_first() {
        let url = |host: &str| parse_url(&format!("http://{host}/x")).unwrap();
        assert!(address(&url("10.0.0.5"), PUBLIC).is_err());
        assert!(address(&url("10.0.0.5"), LAN).is_ok());
        assert!(address(&url("203.0.113.9"), PUBLIC).is_ok());
        let inner = TcpListener::bind("127.0.0.1:0").unwrap();
        inner.set_nonblocking(true).unwrap();
        let at = inner.local_addr().unwrap();
        let (port, h) = serve(vec![
            format!("HTTP/1.1 302 Found\r\nLocation: http://{at}/x\r\n\r\n").into_bytes(),
        ]);
        // `web.example` stands in for a public web server.
        let find = |u: &Url| match u.host == "web.example" {
            true => Ok(SocketAddr::from(([127, 0, 0, 1], port))),
            false => address(u, PUBLIC),
        };
        let done = get(
            "http://web.example/x",
            url("web.example"),
            tempfile::tempfile().unwrap(),
            &AtomicU64::new(0),
            &AtomicBool::new(false),
            100,
            CONNECT_TIMEOUT,
            find,
        );
        h.join().unwrap();
        let e = done.unwrap_err().to_string();
        assert!(
            e.contains("127.0.0.1") && e.contains("your own network"),
            "{e}"
        );
        assert!(inner.accept().is_err(), "a connection reached the listener");
    }

    #[test]
    fn a_404_a_short_body_and_an_oversize_body_fail() {
        let (port, _h) = serve(vec![b"HTTP/1.0 404 Not Found\r\n\r\n".to_vec()]);
        let (res, _) = run(&format!("http://127.0.0.1:{port}/x"), 100);
        assert!(res.unwrap_err().to_string().contains("404"));

        let (port, _h) = serve(vec![
            b"HTTP/1.0 200 OK\r\nContent-Length: 9\r\n\r\nabc".to_vec(),
        ]);
        let (res, _) = run(&format!("http://127.0.0.1:{port}/x"), 100);
        assert!(res.unwrap_err().to_string().contains("3 of 9"));

        let (port, _h) = serve(vec![b"HTTP/1.0 200 OK\r\n\r\nabcdef".to_vec()]);
        let (res, _) = run(&format!("http://127.0.0.1:{port}/x"), 4);
        assert!(res.is_err());
    }

    /// A relative Location holding a bare CR or a space is refused, not
    /// spliced into the next request line.
    #[test]
    fn a_relative_location_with_control_bytes_is_refused() {
        for loc in ["/a\rX-Injected: 1", "/a b"] {
            let (port, _h) = serve(vec![
                format!("HTTP/1.0 302 Found\r\nLocation: {loc}\r\n\r\n").into_bytes(),
                b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nhi".to_vec(),
            ]);
            let (res, body) = run(&format!("http://127.0.0.1:{port}/x"), 100);
            assert!(res.unwrap_err().to_string().contains("bad URL"));
            assert!(body.is_empty());
        }
    }

    /// A head that never ends its line, or never ends at all, fails once it
    /// passes 64 KiB instead of growing with what the host sends.
    #[test]
    fn an_endless_head_fails_bounded() {
        let endless_line = [b"HTTP/1.0 200 OK\r\nX: ".as_slice(), &[b'a'; 1 << 20]].concat();
        let endless_head = [
            b"HTTP/1.0 200 OK\r\n".as_slice(),
            &b"X: a\r\n".repeat(1 << 17),
        ]
        .concat();
        for resp in [vec![b'a'; 1 << 20], endless_line, endless_head] {
            let (port, _h) = serve(vec![resp]);
            let (res, body) = run(&format!("http://127.0.0.1:{port}/x"), 100);
            let e = res.unwrap_err().to_string();
            assert!(e.contains("over 65536"), "{e}");
            assert!(body.is_empty());
        }
    }
}
