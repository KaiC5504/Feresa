//! What is asked of the server and what its answers mean.

use std::io;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tauri::Url;
use ureq::http::header::{
    CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, COOKIE, DATE, ETAG, HeaderMap,
    HeaderName, HeaderValue, IF_RANGE, LAST_MODIFIED, LOCATION, RANGE, REFERER, RETRY_AFTER,
    USER_AGENT,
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

const JUST_NOW: Duration = Duration::from_secs(2);

/// Longer than this no server means; some send a number that no clock can hold.
const LONGEST_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// What the server says about the version of the file it has.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Check {
    etag: Option<String>,
    modified: Option<String>,
    /// It was changed only just before it was sent, and can change again within the same second.
    just_modified: bool,
}

impl Check {
    /// `None` when nothing would tell another version from this one.
    fn of(headers: &HeaderMap) -> Option<Check> {
        let own = |name| text(headers, name).map(str::to_string);
        let check = Check {
            etag: own(ETAG),
            modified: own(LAST_MODIFIED),
            just_modified: just_modified(headers),
        };
        (check.etag.is_some() || check.modified.is_some()).then_some(check)
    }

    fn strong_etag(&self) -> Option<&str> {
        self.etag.as_deref().filter(|etag| etag.starts_with('"'))
    }

    /// What `If-Range` may carry: only this proves that not a byte is different.
    fn strong(&self) -> Option<&str> {
        let modified = self.modified.as_deref().filter(|_| !self.just_modified);
        self.strong_etag().or(modified)
    }

    /// Whether bytes received before a pause may be used with what the server has now.
    pub fn lasts(&self) -> bool {
        self.strong().is_some()
    }

    /// Whether both can be the same version. Asked of every answer: some servers send the part
    /// whatever `If-Range` says, and a weak check never goes into it.
    pub fn agrees(&self, now: &Check) -> bool {
        let same = |seen: &Option<String>, now: &Option<String>| seen.is_none() || seen == now;
        // With a strong `ETag` the time can still differ between two servers with the same file.
        same(&self.etag, &now.etag)
            && (self.strong_etag().is_some() || same(&self.modified, &now.modified))
    }
}

/// Clocks and the time a file takes to be written make up for a second or two.
fn just_modified(headers: &HeaderMap) -> bool {
    let (Some(modified), Some(sent)) = (text(headers, LAST_MODIFIED), text(headers, DATE)) else {
        return false;
    };
    match (http_date(modified), http_date(sent)) {
        (Some(modified), Some(sent)) => modified + JUST_NOW >= sent,
        _ => modified == sent,
    }
}

pub struct Found {
    pub size: u64,
    pub check: Check,
    pub kind: Option<String>,
}

/// The whole file on its way in one answer.
pub struct Whole {
    /// The address that sends it.
    pub source: Url,
    pub size: u64,
    pub check: Check,
    pub kind: Option<String>,
    pub agent: Agent,
    pub body: Response<Body>,
}

/// Why there is no answer to go on with.
#[derive(Debug, PartialEq)]
pub enum Trouble {
    /// The server turned the connection down.
    Refused,
    /// No answer, or none that can be followed.
    Lost,
    /// Another version of the file, or no parts of it.
    Changed,
    /// This version, but the whole file in place of the part.
    NoPart,
    /// Too many connections or requests, and how long to stay away.
    Busy(Option<Duration>),
    /// Nobody could say which cookies to send, and without them another answer can come.
    NoCookies,
    /// Any other status than the file.
    Answered(u16),
    /// Not one that sends this file in parts and says which version it is.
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
        Some("bytes=0-0"),
        None,
        &direct,
    )?;
    if let Some(trouble) = turned_away(&first) {
        return Err(trouble);
    }
    if first.status() == StatusCode::OK {
        return Err(Trouble::Changed);
    }
    let size = match part(&first) {
        Some((0, 0, size)) => size,
        _ => return Err(Trouble::Unusable),
    };
    let check = Check::of(first.headers()).ok_or(Trouble::Unusable)?;
    // A body read to its end leaves the connection for the next request.
    let _ = first.into_body().read_to_vec();
    if check.just_modified && check.strong_etag().is_none() {
        // Some servers give the present time for every answer; after a second that shows.
        thread::sleep(Duration::from_millis(1100));
    }
    let last = size - 1;
    let range = format!("bytes={last}-");
    let (_, second) = follow(
        &agent,
        request,
        cookies,
        &url,
        Some(&range),
        check.strong(),
        &direct,
    )?;
    judge(&second, last, size, &check)?;
    let check = Check::of(second.headers()).unwrap_or(check);
    let kind = kind(second.headers());
    Ok(Found { size, check, kind })
}

/// Asks for the file without naming a part: one answer is one version, whatever other answers say.
pub fn whole(request: &Request, cookies: &dyn Cookies, pace: &Pace) -> Result<Whole, Trouble> {
    let agent = agent(pace);
    let direct = |url: &Url| !proxy::applies(url);
    let (source, body) = follow(&agent, request, cookies, &request.url, None, None, &direct)?;
    if let Some(trouble) = turned_away(&body) {
        return Err(trouble);
    }
    let headers = body.headers();
    let size = text(headers, CONTENT_LENGTH).and_then(|length| length.parse().ok());
    // The file had a version until now; a page about it mostly has none.
    let (Some(size), Some(check)) = (size, Check::of(headers)) else {
        return Err(Trouble::Unusable);
    };
    if body.status() != StatusCode::OK || !plain(headers) || size == 0 {
        return Err(Trouble::Unusable);
    }
    let kind = kind(headers);
    Ok(Whole {
        source,
        size,
        check,
        kind,
        agent,
        body,
    })
}

/// Asks for everything from `place` on. Also says which address answered.
pub fn from(
    agent: &Agent,
    request: &Request,
    cookies: &dyn Cookies,
    url: &Url,
    place: u64,
    check: &Check,
) -> Result<(Url, Response<Body>), Trouble> {
    let range = format!("bytes={place}-");
    follow(
        agent,
        request,
        cookies,
        url,
        Some(&range),
        check.strong(),
        &|_| true,
    )
}

fn follow(
    agent: &Agent,
    request: &Request,
    cookies: &dyn Cookies,
    url: &Url,
    range: Option<&str>,
    if_range: Option<&str>,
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
            .header(USER_AGENT, &request.user_agent);
        if let Some(range) = range {
            asked = asked.header(RANGE, range);
        }
        if let Some(version) = if_range {
            asked = asked.header(IF_RANGE, version);
        }
        if let Some(referer) = request
            .referer
            .as_deref()
            .and_then(|from| referer(from, &url))
        {
            asked = asked.header(REFERER, referer);
        }
        if let Some(cookie) = cookies.header(&url).map_err(|_| Trouble::NoCookies)? {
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

/// Whether the answer has the bytes from `place` on, of the version of the file this download is of.
pub fn judge<B>(
    response: &Response<B>,
    place: u64,
    size: u64,
    check: &Check,
) -> Result<(), Trouble> {
    if let Some(trouble) = turned_away(response) {
        return Err(trouble);
    }
    let headers = response.headers();
    let same = Check::of(headers).is_some_and(|now| check.agrees(&now));
    let whole = response.status() == StatusCode::OK
        && text(headers, CONTENT_LENGTH).map(str::parse) == Some(Ok(size))
        && plain(headers);
    let right = part(response).is_some_and(|(from, _, total)| from == place && total == size);
    match (same, whole) {
        // Some servers answer a request for everything like this, though they do send parts.
        (true, true) if place == 0 => Ok(()),
        (true, true) => Err(Trouble::NoPart),
        (true, false) if right => Ok(()),
        _ => Err(Trouble::Changed),
    }
}

/// Any answer that says nothing about the file.
fn turned_away<B>(response: &Response<B>) -> Option<Trouble> {
    match response.status() {
        StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE => None,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
            let wait = text(response.headers(), RETRY_AFTER);
            Some(Trouble::Busy(
                wait.and_then(|wait| retry_after(wait, SystemTime::now())),
            ))
        }
        other => Some(Trouble::Answered(other.as_u16())),
    }
}

fn kind(headers: &HeaderMap) -> Option<String> {
    let kind = text(headers, CONTENT_TYPE)?.split(';').next()?;
    Some(kind.trim().to_ascii_lowercase())
}

fn plain(headers: &HeaderMap) -> bool {
    text(headers, CONTENT_ENCODING).is_none_or(|coding| coding.eq_ignore_ascii_case("identity"))
}

/// The range a 206 says it has, first byte, last byte and the file's size, if the answer fits it.
fn part<B>(response: &Response<B>) -> Option<(u64, u64, u64)> {
    let headers = response.headers();
    if response.status() != StatusCode::PARTIAL_CONTENT || !plain(headers) {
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
    let wait = wait.trim();
    if !wait.is_empty() && wait.bytes().all(|byte| byte.is_ascii_digit()) {
        let seconds = wait.parse().unwrap_or(u64::MAX);
        return Some(Duration::from_secs(seconds).min(LONGEST_WAIT));
    }
    let at = http_date(wait)?;
    Some(at.duration_since(now).unwrap_or_default().min(LONGEST_WAIT))
}

fn http_date(date: &str) -> Option<SystemTime> {
    let mut parsed = SYSTEMTIME::default();
    let mut ticks = FILETIME::default();
    // SAFETY: the text ends with a zero, and both answers have valid places.
    let known = unsafe {
        WinHttpTimeToSystemTime(wide(date).as_ptr(), &mut parsed) != 0
            && SystemTimeToFileTime(&parsed, &mut ticks) != 0
    };
    if !known {
        return None;
    }
    // Windows counts hundreds of nanoseconds from 1601.
    const UNIX_EPOCH_SECONDS: u64 = 11_644_473_600;
    let ticks = u64::from(ticks.dwHighDateTime) << 32 | u64::from(ticks.dwLowDateTime);
    let since_epoch = (ticks / 10_000_000).checked_sub(UNIX_EPOCH_SECONDS)?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(since_epoch))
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
        let headers =
            |lines: &[(HeaderName, &str)]| Check::of(answer(206, lines).headers()).unwrap();
        let etag = headers(&[(ETAG, "\"a\"")]);
        let range = |range| [(CONTENT_RANGE, range), (ETAG, "\"a\"")];
        let judged = |response: Response<()>| judge(&response, 5, 10, &etag);
        assert_eq!(judged(answer(206, &range("bytes 5-9/10"))), Ok(()));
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
                Err(Trouble::Changed),
                "{wrong}"
            );
        }
        for extra in [
            (ETAG, "\"b\""),
            (CONTENT_ENCODING, "gzip"),
            (CONTENT_LENGTH, "4"),
        ] {
            let mut lines = vec![(CONTENT_RANGE, "bytes 5-9/10"), extra];
            if lines[1].0 != ETAG {
                lines.push((ETAG, "\"a\""));
            }
            assert_eq!(judged(answer(206, &lines)), Err(Trouble::Changed));
        }
        let unnamed = [(CONTENT_RANGE, "bytes 5-9/10")];
        assert_eq!(judged(answer(206, &unnamed)), Err(Trouble::Changed));
        assert_eq!(judged(answer(200, &[])), Err(Trouble::Changed));
        assert_eq!(judged(answer(403, &[])), Err(Trouble::Answered(403)));
        assert_eq!(judged(answer(503, &[])), Err(Trouble::Busy(None)));
        let wait = Err(Trouble::Busy(Some(Duration::from_secs(7))));
        assert_eq!(judged(answer(429, &[(RETRY_AFTER, "7")])), wait);
    }

    #[test]
    fn the_whole_file_is_the_part_from_its_start() {
        let etag = Check::of(answer(200, &[(ETAG, "\"a\"")]).headers()).unwrap();
        let whole =
            |extra: &[(HeaderName, &str)], place| judge(&answer(200, extra), place, 10, &etag);
        let right = [(CONTENT_LENGTH, "10"), (ETAG, "\"a\"")];
        assert_eq!(whole(&right, 0), Ok(()));
        assert_eq!(whole(&right, 5), Err(Trouble::NoPart));
        for wrong in [
            vec![(ETAG, "\"a\"")],
            vec![(CONTENT_LENGTH, "11"), (ETAG, "\"a\"")],
            vec![(CONTENT_LENGTH, "10"), (ETAG, "\"b\"")],
            vec![(CONTENT_LENGTH, "10")],
            [&right[..], &[(CONTENT_ENCODING, "gzip")]].concat(),
        ] {
            assert_eq!(whole(&wrong, 0), Err(Trouble::Changed), "{wrong:?}");
        }
    }

    #[test]
    fn every_header_that_names_the_version_is_compared() {
        let headers = |lines: &[(HeaderName, &str)]| answer(206, lines).into_parts().0.headers;
        let check = |lines: &[(HeaderName, &str)]| Check::of(&headers(lines));
        let date = "Tue, 01 Dec 2026 10:00:00 GMT";
        let later = "Wed, 02 Dec 2026 10:00:00 GMT";
        let strong =
            |lines: &[(HeaderName, &str)]| check(lines).unwrap().strong().map(str::to_string);
        let etag = || (ETAG, "\"a\"");
        let weak = || (ETAG, "W/\"a\"");
        let modified = || (LAST_MODIFIED, date);
        assert_eq!(strong(&[etag(), modified()]).as_deref(), Some("\"a\""));
        assert_eq!(strong(&[weak(), modified()]).as_deref(), Some(date));
        assert_eq!(strong(&[weak()]), None);
        assert_eq!(strong(&[modified(), (DATE, date)]), None);
        assert!(check(&[(DATE, date)]).is_none());
        for (sent, just) in [("09:59:00", true), ("10:00:02", true), ("10:00:03", false)] {
            let sent = format!("Tue, 01 Dec 2026 {sent} GMT");
            let strong = strong(&[modified(), (DATE, &sent)]);
            assert_eq!(strong.is_none(), just, "{sent}");
        }

        for (seen, now, same) in [
            (vec![weak()], vec![weak()], true),
            (vec![weak()], vec![(ETAG, "W/\"b\"")], false),
            (vec![weak()], vec![], false),
            (vec![etag()], vec![], false),
            (
                vec![etag(), modified()],
                vec![etag(), (LAST_MODIFIED, later)],
                true,
            ),
            (
                vec![weak(), modified()],
                vec![weak(), (LAST_MODIFIED, later)],
                false,
            ),
            (
                vec![modified(), (DATE, date)],
                vec![(LAST_MODIFIED, later)],
                false,
            ),
            (vec![modified(), (DATE, date)], vec![modified()], true),
        ] {
            let now_seen = check(&now);
            let agrees = now_seen.is_some_and(|now| check(&seen).unwrap().agrees(&now));
            assert_eq!(agrees, same, "{seen:?} {now:?}");
        }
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
        let day = Some(LONGEST_WAIT.as_secs());
        assert_eq!(seconds("18446744073709551615"), day);
        assert_eq!(seconds("99999999999999999999999"), day);
        assert_eq!(seconds("Fri, 31 Dec 9999 23:59:59 GMT"), day);
    }
}
