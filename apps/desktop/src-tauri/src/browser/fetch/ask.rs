//! What is asked of the server and what its answers mean.

use std::io;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tauri::Url;
use ureq::http::header::{
    CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, COOKIE, DATE, ETAG, HeaderMap, HeaderName,
    HeaderValue, IF_RANGE, LAST_MODIFIED, LOCATION, RANGE, REFERER, RETRY_AFTER, USER_AGENT,
};
use ureq::http::{Response, StatusCode};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Networking::WinHttp::WinHttpTimeToSystemTime;
use windows_sys::Win32::System::Time::SystemTimeToFileTime;

use super::files::wide;
use super::{Cookies, Pace, Request, proxy};

const MAX_REDIRECTS: usize = 10;

/// Tells one version of the file from another; what `If-Range` carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Check {
    Etag(String),
    Modified(String),
}

impl Check {
    fn of(headers: &HeaderMap) -> Option<Check> {
        if let Some(etag) = text(headers, ETAG)
            && etag.starts_with('"')
        {
            return Some(Check::Etag(etag.to_string()));
        }
        // A file changed in the very second it was sent can change again within it.
        text(headers, LAST_MODIFIED)
            .filter(|&modified| text(headers, DATE) != Some(modified))
            .map(|modified| Check::Modified(modified.to_string()))
    }

    fn value(&self) -> &str {
        match self {
            Check::Etag(value) | Check::Modified(value) => value,
        }
    }

    /// Some servers send the part whatever `If-Range` says.
    fn agrees(&self, headers: &HeaderMap) -> bool {
        let header = match self {
            Check::Etag(_) => ETAG,
            Check::Modified(_) => LAST_MODIFIED,
        };
        text(headers, header).is_none_or(|value| value == self.value())
    }
}

pub struct Found {
    pub size: u64,
    pub check: Option<Check>,
}

/// Why there is no answer to go on with.
#[derive(Debug, PartialEq)]
pub enum Trouble {
    /// The server turned the connection down.
    Refused,
    /// No answer, or none that can be followed.
    Lost,
    /// Not one that sends this file in parts.
    Unusable,
}

/// Asks for the first byte and then for the last, which proves the size and that parts are sent.
pub fn look(request: &Request, cookies: &dyn Cookies, pace: &Pace) -> Result<Found, Trouble> {
    let agent = agent(pace);
    let direct = |url: &Url| !proxy::applies(url);
    let (url, first) = follow(
        &agent,
        request,
        cookies,
        &request.url,
        "bytes=0-0",
        None,
        &direct,
    )?;
    let size = match part(&first) {
        Some((0, 0, size)) => size,
        _ => return Err(Trouble::Unusable),
    };
    let check = Check::of(first.headers());
    // A body read to its end leaves the connection for the next request.
    let _ = first.into_body().read_to_vec();
    let last = size - 1;
    let range = format!("bytes={last}-");
    let (_, second) = follow(
        &agent,
        request,
        cookies,
        &url,
        &range,
        check.as_ref(),
        &direct,
    )?;
    match judge(&second, last, size, check.as_ref()) {
        Answer::Part => Ok(Found { size, check }),
        _ => Err(Trouble::Unusable),
    }
}

/// Asks for everything from `place` on. Also says which address answered.
pub fn from(
    agent: &Agent,
    request: &Request,
    cookies: &dyn Cookies,
    url: &Url,
    place: u64,
    check: Option<&Check>,
) -> Result<(Url, Response<Body>), Trouble> {
    let range = format!("bytes={place}-");
    follow(agent, request, cookies, url, &range, check, &|_| true)
}

fn follow(
    agent: &Agent,
    request: &Request,
    cookies: &dyn Cookies,
    url: &Url,
    range: &str,
    check: Option<&Check>,
    allowed: &dyn Fn(&Url) -> bool,
) -> Result<(Url, Response<Body>), Trouble> {
    let mut url = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        // A password in the address would end up in the side file.
        let named = !url.username().is_empty() || url.password().is_some();
        if !matches!(url.scheme(), "http" | "https") || named || !allowed(&url) {
            return Err(Trouble::Unusable);
        }
        let mut asked = agent
            .get(url.as_str())
            .header(USER_AGENT, &request.user_agent)
            .header(RANGE, range);
        if let Some(check) = check {
            asked = asked.header(IF_RANGE, check.value());
        }
        if let Some(referer) = request
            .referer
            .as_deref()
            .and_then(|from| referer(from, &url))
        {
            asked = asked.header(REFERER, referer);
        }
        if let Some(cookie) = cookies.header(&url) {
            let mut cookie = HeaderValue::from_str(&cookie).map_err(|_| Trouble::Unusable)?;
            cookie.set_sensitive(true);
            asked = asked.header(COOKIE, cookie);
        }
        let response = asked.call().map_err(|err| match err {
            ureq::Error::Io(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                Trouble::Refused
            }
            _ => Trouble::Lost,
        })?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok((url, response));
        }
        let to = text(response.headers(), LOCATION).ok_or(Trouble::Unusable)?;
        url = next_address(&url, to).ok_or(Trouble::Unusable)?;
    }
    Err(Trouble::Unusable)
}

fn next_address(from: &Url, to: &str) -> Option<Url> {
    let to = from.join(to).ok()?;
    (from.scheme() == "http" || to.scheme() == "https").then_some(to)
}

/// As browsers do without a policy from the page: the whole address within its own site, only the
/// site to another, nothing from https to http.
fn referer(from: &str, to: &Url) -> Option<String> {
    let mut from = Url::parse(from).ok()?;
    if !matches!(from.scheme(), "http" | "https")
        || (from.scheme() == "https" && to.scheme() == "http")
    {
        return None;
    }
    if from.origin() != to.origin() {
        return Some(format!("{}/", from.origin().ascii_serialization()));
    }
    from.set_fragment(None);
    let _ = from.set_username("");
    let _ = from.set_password(None);
    Some(from.into())
}

/// A connection of its own: agents share none.
pub fn agent(pace: &Pace) -> Agent {
    Agent::config_builder()
        .tls_config(tls())
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        // Parts of a packed answer would be parts of another file.
        .accept_encoding("identity")
        .timeout_resolve(Some(pace.connect))
        .timeout_connect(Some(pace.connect))
        .timeout_send_request(Some(pace.stall))
        .timeout_recv_response(Some(pace.stall))
        .timeout_per_read(Some(pace.stall))
        .build()
        .new_agent()
}

// ring is deprecated only for lacking post-quantum key exchange; the other provider needs build
// tools the project does not ask for.
#[allow(deprecated)]
fn tls() -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build()
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    /// The bytes asked for, of the file this download is of.
    Part,
    /// Another version of the file, or no parts of it.
    Changed,
    /// Too many connections or requests, and how long to stay away.
    Busy(Option<Duration>),
    Other(u16),
}

pub fn judge<B>(response: &Response<B>, place: u64, size: u64, check: Option<&Check>) -> Answer {
    let headers = response.headers();
    match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            let right =
                part(response).is_some_and(|(from, _, total)| from == place && total == size);
            if right && check.is_none_or(|check| check.agrees(headers)) {
                Answer::Part
            } else {
                Answer::Changed
            }
        }
        StatusCode::OK | StatusCode::RANGE_NOT_SATISFIABLE => Answer::Changed,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => Answer::Busy(
            text(headers, RETRY_AFTER).and_then(|wait| retry_after(wait, SystemTime::now())),
        ),
        other => Answer::Other(other.as_u16()),
    }
}

/// The range a 206 says it has, first byte, last byte and the file's size, if the answer fits it.
fn part<B>(response: &Response<B>) -> Option<(u64, u64, u64)> {
    let headers = response.headers();
    let plain = text(headers, CONTENT_ENCODING)
        .is_none_or(|coding| coding.eq_ignore_ascii_case("identity"));
    if response.status() != StatusCode::PARTIAL_CONTENT || !plain {
        return None;
    }
    let (range, size) = text(headers, CONTENT_RANGE)?
        .strip_prefix("bytes ")?
        .split_once('/')?;
    let (from, to) = range.split_once('-')?;
    let (from, to, size): (u64, u64, u64) =
        (from.parse().ok()?, to.parse().ok()?, size.parse().ok()?);
    let declared = text(headers, CONTENT_LENGTH).map(str::parse);
    let fits = from <= to && to < size && declared.is_none_or(|length| length == Ok(to - from + 1));
    fits.then_some((from, to, size))
}

/// Seconds, or the date to come back at.
fn retry_after(wait: &str, now: SystemTime) -> Option<Duration> {
    if let Ok(seconds) = wait.trim().parse() {
        return Some(Duration::from_secs(seconds));
    }
    let mut parsed = SYSTEMTIME::default();
    let mut ticks = FILETIME::default();
    // SAFETY: the text ends with a zero, and both answers have valid places.
    let known = unsafe {
        WinHttpTimeToSystemTime(wide(wait).as_ptr(), &mut parsed) != 0
            && SystemTimeToFileTime(&parsed, &mut ticks) != 0
    };
    // Windows counts hundreds of nanoseconds from 1601.
    const UNIX_EPOCH_SECONDS: u64 = 11_644_473_600;
    let ticks = u64::from(ticks.dwHighDateTime) << 32 | u64::from(ticks.dwLowDateTime);
    let since_epoch = (ticks / 10_000_000).checked_sub(UNIX_EPOCH_SECONDS)?;
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(since_epoch);
    known.then(|| at.duration_since(now).unwrap_or_default())
}

fn text(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, lines: &[(HeaderName, &str)]) -> Response<()> {
        let mut response = Response::builder().status(status);
        for (name, value) in lines {
            response = response.header(name, *value);
        }
        response.body(()).unwrap()
    }

    #[test]
    fn every_part_has_to_be_the_one_asked_for() {
        let etag = Check::Etag("\"a\"".to_string());
        let range = |range| [(CONTENT_RANGE, range), (ETAG, "\"a\"")];
        let judged = |response: Response<()>| judge(&response, 5, 10, Some(&etag));
        assert_eq!(judged(answer(206, &range("bytes 5-9/10"))), Answer::Part);
        for wrong in [
            "bytes 0-9/10",
            "bytes 5-9/11",
            "bytes 5-9/*",
            "bytes 5-10/10",
            "bytes 7-6/10",
            "5-9/10",
        ] {
            assert_eq!(
                judged(answer(206, &range(wrong))),
                Answer::Changed,
                "{wrong}"
            );
        }
        for extra in [
            (ETAG, "\"b\""),
            (CONTENT_ENCODING, "gzip"),
            (CONTENT_LENGTH, "4"),
        ] {
            let lines = [(CONTENT_RANGE, "bytes 5-9/10"), extra];
            assert_eq!(judged(answer(206, &lines)), Answer::Changed);
        }
        assert_eq!(judged(answer(206, &[])), Answer::Changed);
        assert_eq!(judged(answer(200, &[])), Answer::Changed);
        assert_eq!(judged(answer(403, &[])), Answer::Other(403));
        assert_eq!(judged(answer(503, &[])), Answer::Busy(None));
        let wait = Answer::Busy(Some(Duration::from_secs(7)));
        assert_eq!(judged(answer(429, &[(RETRY_AFTER, "7")])), wait);
    }

    #[test]
    fn only_a_header_that_tells_versions_apart_is_used() {
        let check = |lines: &[(HeaderName, &str)]| Check::of(answer(206, lines).headers());
        let date = "Tue, 01 Dec 2026 10:00:00 GMT";
        let modified = Some(Check::Modified(date.to_string()));
        assert_eq!(
            check(&[(ETAG, "\"a\""), (LAST_MODIFIED, date)]),
            Some(Check::Etag("\"a\"".to_string()))
        );
        assert_eq!(check(&[(ETAG, "W/\"a\""), (LAST_MODIFIED, date)]), modified);
        assert_eq!(check(&[(ETAG, "W/\"a\"")]), None);
        assert_eq!(check(&[(LAST_MODIFIED, date), (DATE, date)]), None);
        assert_eq!(check(&[]), None);
    }

    #[test]
    fn a_redirect_never_leaves_https() {
        let next = |from: &str, to: &str| {
            next_address(&Url::parse(from).unwrap(), to).map(|url| url.to_string())
        };
        let to = |url: &str| Some(url.to_string());
        assert_eq!(
            next("https://a.example/x/y", "../z"),
            to("https://a.example/z")
        );
        assert_eq!(
            next("https://a.example/", "//b.example/z"),
            to("https://b.example/z")
        );
        assert_eq!(
            next("http://a.example/", "http://b.example/"),
            to("http://b.example/")
        );
        assert_eq!(
            next("http://a.example/", "https://b.example/"),
            to("https://b.example/")
        );
        assert_eq!(next("https://a.example/", "http://a.example/"), None);
    }

    #[test]
    fn another_site_learns_only_where_the_page_is() {
        let page = "https://user:word@a.example/shop?basket=1#top";
        let to = |to: &str| referer(page, &Url::parse(to).unwrap());
        assert_eq!(
            to("https://a.example/file").as_deref(),
            Some("https://a.example/shop?basket=1")
        );
        assert_eq!(
            to("https://b.example/file").as_deref(),
            Some("https://a.example/")
        );
        assert_eq!(to("http://a.example/file"), None);
        let local = referer(
            "file:///C:/page.html",
            &Url::parse("https://a.example/").unwrap(),
        );
        assert_eq!(local, None);
    }

    #[test]
    fn coming_back_later_is_read_as_seconds_or_as_a_date() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_119_200);
        let seconds = |wait| retry_after(wait, now).map(|wait| wait.as_secs());
        assert_eq!(seconds("120"), Some(120));
        assert_eq!(seconds("Tue, 01 Dec 2026 10:00:30 GMT"), Some(30));
        assert_eq!(seconds("Tue, 01 Dec 2026 09:00:00 GMT"), Some(0));
        assert_eq!(seconds("soon"), None);
    }
}
