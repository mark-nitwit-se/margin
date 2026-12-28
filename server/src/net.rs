//! Requests to other sites, for pages and feeds that users save.
//!
//! The addresses come from users, so the server must not become a way into its own network: the router, a database, or
//! the metadata service of a cloud provider. `Fetcher` refuses every address that is not on the public internet. The
//! check is on the address that the connection goes to, not only on the name: a public name can point to a private
//! address. It covers each redirect too.

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::{Host, Url};

/// The reason why an address was refused. It is somewhere in the chain of the error.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refused {
    PrivateAddress,
    Scheme,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::PrivateAddress => "Margin cannot save pages from a private network address.",
            Refused::Scheme => "Margin can only read addresses that start with http:// or https://.",
        })
    }
}

impl std::error::Error for Refused {}

/// Finds out if an error comes from an address that was refused.
pub fn refused(e: &anyhow::Error) -> Option<Refused> {
    e.chain().find_map(|c| c.downcast_ref::<Refused>()).copied()
}

/// The HTTP client for addresses from users. There is no way to its inner client that goes around the check.
#[derive(Clone)]
pub struct Fetcher {
    client: reqwest::Client,
    /// The same, but it follows no redirect.
    one_step: reqwest::Client,
    allow_private: bool,
}

/// After this many redirects a request gives up.
const MOST_REDIRECTS: usize = 10;

impl Fetcher {
    /// `allow_private` turns the check of the address off, for development and tests.
    pub fn new(allow_private: bool) -> reqwest::Result<Fetcher> {
        Fetcher::with_resolver(allow_private, PublicOnly)
    }

    fn with_resolver(allow_private: bool, resolver: impl Resolve + 'static) -> reqwest::Result<Fetcher> {
        let resolver = Arc::new(resolver);
        let client = |redirects: redirect::Policy| {
            let mut builder = reqwest::Client::builder()
                .user_agent(concat!("Mozilla/5.0 (compatible; Margin/", env!("CARGO_PKG_VERSION"), "; self-hosted read-later app)"))
                .timeout(Duration::from_secs(30))
                .redirect(redirects);
            if !allow_private {
                // A proxy would make the connection itself, to an address that is not checked here.
                builder = builder.dns_resolver(resolver.clone()).no_proxy();
            }
            builder.build()
        };
        let checked = redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > MOST_REDIRECTS {
                return attempt.error("too many redirects");
            }
            match check(attempt.url(), allow_private) {
                Ok(()) => attempt.follow(),
                Err(e) => attempt.error(e),
            }
        });
        Ok(Fetcher { client: client(checked)?, one_step: client(redirect::Policy::none())?, allow_private })
    }

    /// Starts a GET request.
    pub fn get(&self, url: &str) -> anyhow::Result<reqwest::RequestBuilder> {
        let url = Url::parse(url)?;
        check(&url, self.allow_private)?;
        Ok(self.client.get(url))
    }

    /// Sends a GET request that never leaves the site of `page`: the address and each redirect must be of it (`same_site`), or nothing
    /// is sent there, not even a question for its name. `prepare` adds the headers for each address. `timeout` is for all of it, with
    /// the body.
    pub async fn get_on_site(
        &self,
        page: &str,
        address: &str,
        timeout: Duration,
        prepare: impl Fn(reqwest::RequestBuilder, &Url) -> reqwest::RequestBuilder,
    ) -> anyhow::Result<reqwest::Response> {
        let end = Instant::now() + timeout;
        let mut url = Url::parse(address)?;
        for _ in 0..=MOST_REDIRECTS {
            check(&url, self.allow_private)?;
            anyhow::ensure!(same_site(page, url.as_str()), "this is on another site than the page");
            let req = self.one_step.get(url.clone()).timeout(end.saturating_duration_since(Instant::now()));
            let res = prepare(req, &url).send().await?;
            let to = res.headers().get(reqwest::header::LOCATION).filter(|_| matches!(res.status().as_u16(), 301 | 302 | 303 | 307 | 308));
            let Some(to) = to else { return Ok(res) };
            url = url.join(std::str::from_utf8(to.as_bytes())?)?;
        }
        anyhow::bail!("too many redirects")
    }
}

/// True if both are web addresses of one site: the same domain that somebody can register, by the public suffix list. So
/// `img.example.com` is the site of `www.example.com`, but `a.github.io` is not that of `b.github.io`. The scheme and the
/// port do not count there. A host without such a domain (a number, `localhost`) is the same site only with the same port, because
/// another port can be the server of somebody else.
pub fn same_site(a: &str, b: &str) -> bool {
    let site = |address: &str| {
        let url = Url::parse(address).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
        let host = url.host()?.to_string();
        let host = host.strip_suffix('.').unwrap_or(&host);
        let domain = if matches!(url.host()?, Host::Domain(_)) { psl::domain_str(host) } else { None };
        Some(match domain {
            Some(domain) => (domain.to_string(), None),
            None => (host.to_string(), url.port_or_known_default()),
        })
    };
    site(a).is_some_and(|a| site(b) == Some(a))
}

/// Checks the scheme, and the address if the URL has a number instead of a name. Such a URL does not go through the
/// resolver. `Url` has already turned forms such as `http://0x7f.1` and `http://2130706433` into an ordinary address.
fn check(url: &Url, allow_private: bool) -> Result<(), Refused> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Refused::Scheme);
    }
    let ip = match url.host() {
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip),
        _ => return Ok(()),
    };
    if allow_private || is_public(ip) { Ok(()) } else { Err(Refused::PrivateAddress) }
}

/// Gives the client only the public addresses of a name. The client connects to nothing else, so a name that changes
/// its address between a check and the connection gains nothing.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let all: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            let found = !all.is_empty();
            let public: Vec<SocketAddr> = all.into_iter().filter(|a| is_public(a.ip())).collect();
            if public.is_empty() && found {
                return Err(Refused::PrivateAddress.into());
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

/// True for an address on the public internet.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0 // "this network", and the unspecified address
        || a == 10
        || a == 127
        || (a == 100 && (64..128).contains(&b)) // shared by the customers of a provider (CGNAT)
        || (a == 169 && b == 254) // link-local, and the metadata service of cloud providers
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && (c == 0 || c == 2)) // protocol assignments, documentation
        || (a == 192 && b == 88 && c == 99) // old 6to4 relays
        || (a == 198 && (b == 18 || b == 19)) // benchmarks
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224) // multicast, reserved and broadcast
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let v4 = |hi: u16, lo: u16| is_public_v4(Ipv4Addr::from(((hi as u32) << 16) | lo as u32));
    match s {
        // An IPv4 address in the form of an IPv6 address (::ffff:0:0/96), and behind a NAT64 gateway (64:ff9b::/96).
        [0, 0, 0, 0, 0, 0xffff, hi, lo] | [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => v4(hi, lo),
        // 6to4 has the IPv4 address in it.
        [0x2002, hi, lo, ..] => v4(hi, lo),
        // Teredo and other special uses (2001::/23), and documentation (2001:db8::/32, 3fff::/20).
        [0x2001, b, ..] if b < 0x200 || b == 0xdb8 => false,
        [0x3fff, b, ..] if b < 0x1000 => false,
        // The rest of the public internet is in 2000::/3. Loopback, unique-local, link-local and multicast are not.
        _ => s[0] & 0xe000 == 0x2000,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::fetch;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn only_public_addresses_pass() {
        for ip in [
            "0.0.0.0", "0.1.2.3", "10.1.2.3", "100.64.0.1", "100.127.255.255", "127.0.0.1", "127.9.9.9", "169.254.169.254", "172.16.0.1",
            "172.31.255.255", "192.168.1.1", "192.0.0.1", "192.0.2.1", "198.18.0.1", "198.19.255.1", "198.51.100.7", "203.0.113.7", "224.0.0.1", "239.1.1.1",
            "240.0.0.1", "255.255.255.255", "::", "::1", "::7f00:1", "::ffff:127.0.0.1", "::ffff:10.0.0.1", "::ffff:169.254.169.254",
            "64:ff9b::7f00:1", "64:ff9b::a00:1", "64:ff9b:1::1", "fc00::1", "fd12:3456::1", "fd00:ec2::254", "fe80::1", "fec0::1", "ff02::1",
            "100::1", "2001:db8::1", "2001::1", "2002:7f00:1::", "2002:a00:1::1", "3fff::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1", "9.255.255.255", "11.0.0.1", "93.184.216.34", "100.63.255.255", "100.128.0.1", "172.15.0.1", "172.32.0.1", "169.253.1.1",
            "192.167.1.1", "192.0.1.1", "198.17.0.1", "223.255.255.255", "2606:4700:4700::1111", "2a00:1450:4001::1", "2001:4860:4860::8888",
            "::ffff:1.1.1.1", "64:ff9b::101:101", "2002:101:101::1",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    /// A web server for a test. `answer` gets the path and gives the whole answer.
    pub async fn site(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> u16 {
        raw_site(move |head| answer(head.split_whitespace().nth(1).unwrap_or("/")).into_bytes()).await
    }

    /// The same with the whole head of the request, and an answer that does not have to be text.
    pub async fn raw_site(answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0; 8192];
                    let n = conn.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let _ = conn.write_all(&answer(&head)).await;
                    let _ = conn.shutdown().await;
                });
            }
        });
        port
    }

    /// A web server whose answers do not end by themselves: the start, and then the same piece again and again with this pause, until
    /// the client goes away. Without a piece the start is the whole answer.
    pub async fn slow_site(answer: impl Fn(&str) -> (Vec<u8>, Vec<u8>, Duration) + Send + Sync + 'static) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0; 8192];
                    let n = conn.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let (start, piece, pause) = answer(head.split_whitespace().nth(1).unwrap_or("/"));
                    let mut sent = conn.write_all(&start).await;
                    while sent.is_ok() && !piece.is_empty() {
                        tokio::time::sleep(pause).await;
                        sent = conn.write_all(&piece).await;
                    }
                    let _ = conn.shutdown().await;
                });
            }
        });
        port
    }

    pub fn page(kind: &str, body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn redirect_to(to: &str) -> String {
        format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    /// The page at an address, as text.
    async fn read(http: &Fetcher, url: &str) -> anyhow::Result<String> {
        match fetch::fetch(http, url).await?.body {
            fetch::Body::Html(html) => Ok(html),
            fetch::Body::Pdf(_) => anyhow::bail!("a PDF"),
        }
    }

    async fn reason(http: &Fetcher, url: &str) -> Option<Refused> {
        refused(&read(http, url).await.expect_err(url))
    }

    #[tokio::test]
    async fn private_addresses_are_refused() {
        // A real page, so that the only thing that can stop the request is the check.
        let port = site(|_| page("text/html", "secret")).await;
        let open = Fetcher::new(true).unwrap();
        assert_eq!(read(&open, &format!("http://localhost:{port}/")).await.unwrap(), "secret");
        let http = Fetcher::new(false).unwrap();
        for url in [
            format!("http://127.0.0.1:{port}/"),
            format!("http://2130706433:{port}/"),
            format!("http://0x7f.1:{port}/"),
            format!("http://0177.0.0.1:{port}/"),
            format!("http://[::ffff:127.0.0.1]:{port}/"),
            format!("http://[::1]:{port}/"),
            format!("http://0.0.0.0:{port}/"),
            "http://169.254.169.254/latest/meta-data/".into(),
            // A name that points to a private address.
            format!("http://localhost:{port}/"),
            format!("http://localhost.:{port}/"),
            format!("http://user:pw@localhost:{port}/"),
        ] {
            assert_eq!(reason(&http, &url).await, Some(Refused::PrivateAddress), "{url}");
        }
        for url in ["file:///etc/passwd", "ftp://example.com/", "gopher://example.com/"] {
            assert_eq!(reason(&http, url).await, Some(Refused::Scheme), "{url}");
        }
    }

    #[test]
    fn which_addresses_are_of_one_site() {
        for (a, b, same) in [
            ("https://www.a.com/x", "https://img.a.com/1.png", true),
            ("https://a.com/", "https://cdn.a.com/", true),
            ("https://a.com/", "https://a.com/", true),
            ("https://x.y.a.co.uk/", "https://a.co.uk/", true),
            ("https://a.co.uk/", "https://b.co.uk/", false),
            ("https://x.github.io/", "https://y.github.io/", false),
            ("https://x.github.io/", "https://x.github.io/", true),
            ("https://x.github.io/", "https://img.x.github.io/", true),
            ("https://github.io/", "https://x.github.io/", false),
            ("https://a.com/", "https://a.com.evil.net/", false),
            ("https://evil.net/", "https://a.com/", false),
            ("https://a.com/", "https://nota.com/", false),
            ("https://a.com/", "https://a.net/", false),
            // Where the name of the page is in another part of the address.
            ("https://a.com/", "https://a.com@evil.net/", false),
            ("https://a.com/", "https://evil.net/a.com", false),
            ("https://a.com/", "https://evil.net#a.com", false),
            ("https://a.com/", "https://evil.net\\@a.com/", false),
            // The port and the scheme of a domain, capitals and the dot at the end do not count.
            ("http://a.com:81/", "https://img.a.com/", true),
            ("https://A.com/", "https://img.a.COM./", true),
            // A suffix that is not in the list, and one with other letters.
            ("https://a.test/", "https://img.a.test/", true),
            ("https://a.test/", "https://b.test/", false),
            ("https://a.公司.cn/", "https://b.公司.cn/", false),
            ("https://a.公司.cn/", "https://img.a.xn--55qx5d.cn/", true),
            // Numbers, and names that nobody can register: the port counts, and the scheme gives the one that is not written.
            ("http://93.184.216.34/a", "http://93.184.216.34/b", true),
            ("http://93.184.216.34/", "http://93.184.216.34:80/", true),
            ("http://93.184.216.34:443/", "https://93.184.216.34/", true),
            ("http://93.184.216.34/", "http://93.184.216.34:81/", false),
            ("http://93.184.216.34/", "https://93.184.216.34/", false),
            ("http://93.184.216.34/", "http://1.1.216.34/", false),
            ("http://93.184.216.34/", "http://216.34/", false),
            ("http://[2606:4700::1111]:81/", "http://[2606:4700::1111]:81/", true),
            ("http://[2606:4700::1111]/", "http://[2606:4700::1111]:81/", false),
            ("http://[2606:4700::1111]/", "http://[2606:4700::1112]/", false),
            ("http://localhost:1/", "http://localhost.:1/", true),
            ("http://localhost:1/", "http://localhost:2/", false),
            ("https://github.io/", "https://github.io:81/", false),
            ("http://localhost/", "http://a.localhost/", false),
            // No web address.
            ("not an address", "not an address", false),
            ("https://a.com/", "/1.png", false),
            ("https://a.com/", "//a.com/1.png", false),
            ("https://a.com/", "data:image/png;base64,AAAA", false),
            ("ftp://a.com/", "ftp://a.com/", false),
            ("", "", false),
        ] {
            assert_eq!((same_site(a, b), same_site(b, a)), (same, same), "{a} {b}");
        }
    }

    /// Lets the client reach the test server under this public name, and leaves everything else as it is.
    pub fn with_public_name(public: &'static str, port: u16) -> Fetcher {
        with_public_names(vec![(public, port)])
    }

    /// The same with several names, each with the port of its server, for addresses that have no port of their own.
    pub fn with_public_names(names: Vec<(&'static str, u16)>) -> Fetcher {
        struct Names(Vec<(&'static str, u16)>);
        impl Resolve for Names {
            fn resolve(&self, name: Name) -> Resolving {
                let port = self.0.iter().find(|(public, _)| *public == name.as_str()).map(|(_, port)| *port);
                Box::pin(async move {
                    match port {
                        Some(port) => Ok(Box::new(std::iter::once(SocketAddr::from(([127, 0, 0, 1], port)))) as Addrs),
                        None => PublicOnly.resolve(name).await,
                    }
                })
            }
        }
        Fetcher::with_resolver(false, Names(names)).unwrap()
    }

    /// The rule of `get_on_site`, for each step.
    #[tokio::test]
    async fn a_request_that_stays_on_its_site() {
        let asked = Arc::new(std::sync::Mutex::new(vec![]));
        let log = asked.clone();
        let other = site(move |path| {
            log.lock().unwrap().push(path.to_string());
            page("text/html", "other")
        })
        .await;
        let port = site(move |path| match path {
            "/near" => redirect_to("deep/../near2"),
            "/near2" => redirect_to("//img.public.test/end"),
            "/end" => page("text/html", "the end"),
            "/far" => redirect_to("http://other.test/"),
            "/far2" => redirect_to("/far"),
            "/private" => redirect_to("http://127.0.0.1/"),
            "/file" => redirect_to("file:///etc/passwd"),
            "/round" => redirect_to("/round"),
            // Not a redirect, whatever its header says.
            _ => "HTTP/1.1 200 OK\r\nLocation: http://other.test/\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into(),
        })
        .await;
        let http = with_public_names(vec![("public.test", port), ("img.public.test", port), ("other.test", other)]);
        let get = async |address: &str| {
            let steps = std::sync::Mutex::new(vec![]);
            let res = http
                .get_on_site("http://www.public.test/page", address, Duration::from_secs(5), |req, url| {
                    steps.lock().unwrap().push(url.to_string());
                    req
                })
                .await;
            let text = match res {
                Ok(res) => Ok(res.text().await.unwrap()),
                Err(e) => Err(e),
            };
            (text, steps.into_inner().unwrap())
        };
        let (text, steps) = get("http://public.test/near").await;
        assert_eq!(text.unwrap(), "the end");
        assert_eq!(steps, ["http://public.test/near", "http://public.test/near2", "http://img.public.test/end"]);
        assert_eq!(get("http://public.test/200").await.0.unwrap(), "ok");
        for (path, sent) in [("far", 1), ("far2", 2), ("round", MOST_REDIRECTS + 1)] {
            let (text, steps) = get(&format!("http://public.test/{path}")).await;
            assert!(text.is_err() && steps.len() == sent, "{path} {steps:?}");
        }
        assert!(get("http://other.test/").await.1.is_empty());
        assert_eq!(refused(&get("http://public.test/private").await.0.unwrap_err()), Some(Refused::PrivateAddress));
        assert_eq!(refused(&get("http://public.test/file").await.0.unwrap_err()), Some(Refused::Scheme));
        assert!(asked.lock().unwrap().is_empty(), "nothing was sent to the other site");
        // A name of the site that points to a private address.
        let private = with_public_names(vec![("localhost", port)]);
        assert_eq!(read(&private, "http://localhost/200").await.unwrap(), "ok", "the server is there");
        let e = Fetcher::new(false).unwrap().get_on_site(&format!("http://localhost:{port}/"), &format!("http://localhost:{port}/200"), Duration::from_secs(5), |req, _| req).await;
        assert_eq!(refused(&e.unwrap_err()), Some(Refused::PrivateAddress));
    }

    #[tokio::test]
    async fn redirects_to_private_addresses_are_refused() {
        let secret = site(|_| page("text/html", "secret")).await;
        let port = site(move |path| match path {
            "/number" => redirect_to(&format!("http://127.0.0.1:{secret}/")),
            "/name" => redirect_to(&format!("http://localhost:{secret}/")),
            "/metadata" => redirect_to("http://169.254.169.254/latest/meta-data/"),
            "/file" => redirect_to("file:///etc/passwd"),
            "/twice" => redirect_to("/number"),
            "/refresh" => page("text/html", &format!(r#"<meta http-equiv="refresh" content="0; url=http://127.0.0.1:{secret}/">"#)),
            "/refresh-name" => page("text/html", &format!(r#"<meta http-equiv="refresh" content="0; url=http://localhost:{secret}/">"#)),
            "/refresh-file" => page("text/html", r#"<meta http-equiv="refresh" content="0; url=file:///etc/passwd">"#),
            "/feed" => page("text/html", &format!(r#"<link rel="alternate" type="application/rss+xml" href="http://127.0.0.1:{secret}/rss">"#)),
            _ => page("text/html", "public"),
        })
        .await;
        let http = with_public_name("public.test", port);
        // The public pages of the same server can be read.
        assert_eq!(read(&http, &format!("http://public.test:{port}/")).await.unwrap(), "public");
        for path in ["number", "name", "metadata", "twice", "refresh", "refresh-name"] {
            assert_eq!(reason(&http, &format!("http://public.test:{port}/{path}")).await, Some(Refused::PrivateAddress), "{path}");
        }
        assert_eq!(reason(&http, &format!("http://public.test:{port}/refresh-file")).await, Some(Refused::Scheme));
        // The client itself does not follow a redirect to anything but http and https. The answer is an empty page.
        assert_eq!(read(&http, &format!("http://public.test:{port}/file")).await.unwrap(), "");
        // The feed that a page declares.
        let e = crate::feeds::fetch_feed(&http, &format!("http://public.test:{port}/feed")).await.expect_err("feed");
        assert_eq!(refused(&e), Some(Refused::PrivateAddress));
    }
}
