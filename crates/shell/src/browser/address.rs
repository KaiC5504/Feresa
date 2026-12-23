use std::ffi::{OsStr, OsString};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf, Prefix};

use url::{Host, Url};

use crate::picker::without_error_boxes;

/// The parser takes the name `localhost` out of a `file:` address, and the server with it.
const LOCALHOST: &str = "127.0.0.1";

pub const BLANK: &str = "about:blank";

/// The interface gets both with every state, and a page makes them as long as it likes.
const MAX_ADDRESS: usize = 64 * 1024;

const SEARCH: &str = "https://www.google.com/search";

/// Enough for any real folder; a loop of links ends here.
const MAX_LINKS: u32 = 32;

/// The address for what was typed in the address box: a file, a site, or a search for the words.
pub fn read(typed: &str) -> Url {
    let typed = typed.trim();
    let bare = typed.trim_matches('"').trim();
    file(Path::new(bare))
        .or_else(|| on_a_server(bare))
        .or_else(|| whole_address(bare))
        .or_else(|| site(bare))
        .unwrap_or_else(|| search(typed))
}

/// The address Claude means, never a search, and of files only what `local_page` lets open.
pub fn written(workdir: &Path, address: &str) -> Option<Url> {
    let address = address.trim();
    let Some(url) = whole_address(address) else {
        return local_page(workdir, address)
            .or_else(|| site(address).filter(|_| !is_page_file(address)));
    };
    if url.scheme() != "file" {
        return Some(url);
    }
    if url.host_str().is_some() || has_encoded_slash(&url) {
        return None;
    }
    let mut real = page(workdir, url.to_file_path().ok()?.to_str()?)?;
    real.set_query(url.query());
    real.set_fragment(url.fragment());
    Some(real)
}

/// Whether Claude may see what is at `url`. Its page tools ask nothing, so any other file is left to
/// the tools of its own, which do.
pub fn is_for_claude(url: &str) -> bool {
    Url::parse(url).map_or(true, |url| {
        url.scheme() != "file" || url.to_file_path().is_ok_and(|path| is_html(&path))
    })
}

fn is_page_file(name: &str) -> bool {
    let end = Path::new(name).extension();
    end.is_some_and(|end| end.eq_ignore_ascii_case("html") || end.eq_ignore_ascii_case("htm"))
        && !name.contains('/')
}

/// Whether a full path is of a file on a drive of this computer, looked at like `local_page`.
pub fn is_file_here(path: &Path) -> bool {
    path.is_absolute() && file(path).is_some_and(|url| stays_on_this_pc(&url)) && path.is_file()
}

fn file(path: &Path) -> Option<Url> {
    Url::from_file_path(on_a_drive(path)?).ok()
}

/// `\\server\share\a.html` in any spelling Windows takes. Only the owner's own typing may open one.
fn on_a_server(text: &str) -> Option<Url> {
    let turned = text.replace('/', r"\");
    let path = turned.strip_prefix(r"\\")?;
    let long = path.starts_with(['?', '.'])
        && path
            .get(1..6)
            .is_some_and(|unc| unc.eq_ignore_ascii_case(r"\UNC\"));
    let path = if long { &path[6..] } else { path };
    let names: Vec<_> = path.split('\\').filter(|name| !name.is_empty()).collect();
    let (server, names) = names.split_first()?;
    // `//todo` is more likely a note than a server.
    if *server == "." || (text.starts_with("//") && names.len() < 2) {
        return None;
    }
    let server = if server.eq_ignore_ascii_case("localhost") {
        LOCALHOST
    } else {
        server
    };
    let mut url = Url::parse("file:///").ok()?;
    url.set_host(Some(server)).ok()?;
    url.path_segments_mut().ok()?.extend(names);
    Some(url)
}

fn whole_address(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    match url.scheme() {
        "http" | "https" => Some(url),
        "about" if url.path().eq_ignore_ascii_case("blank") => Url::parse("about:blank").ok(),
        "file" => file_address(text),
        _ => None,
    }
}

fn file_address(text: &str) -> Option<Url> {
    let after_scheme = text.get("file:".len()..)?;
    let rest = after_scheme.trim_start_matches(['/', '\\']);
    let mut spellings = vec![text.to_string()];
    // The parser drops the extra slashes of `file:////server/share`, and takes the server for a
    // folder.
    if matches!(after_scheme.len() - rest.len(), 2 | 4..) {
        spellings.push(format!("file://{rest}"));
        let (server, path) = rest.split_at(rest.find(['/', '\\']).unwrap_or(rest.len()));
        if server.eq_ignore_ascii_case("localhost") {
            spellings.push(format!("file://{LOCALHOST}{path}"));
        }
    }
    let opens = |url: &Url| {
        let on_a_drive = |path: PathBuf| on_a_drive(&path).is_some();
        url.host_str().is_some() || url.to_file_path().is_ok_and(on_a_drive)
    };
    spellings
        .iter()
        .filter_map(|spelling| Url::parse(spelling).ok())
        .find(opens)
}

fn site(text: &str) -> Option<Url> {
    let typed_host = text.split(['/', '\\', '?', '#']).next()?;
    if typed_host.is_empty() || typed_host.contains(char::is_whitespace) {
        return None;
    }
    let url = Url::parse(&format!("https://{text}")).ok()?;
    // An email address parses as a name to sign in with.
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?;
    if matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return Url::parse(&format!("http://{text}")).ok();
    }
    let is_site = if host.parse::<Ipv4Addr>().is_ok() {
        // The parser reads any number as an address: 3.14 comes out as 3.0.0.14.
        typed_host.starts_with(host)
    } else {
        host.starts_with('[')
            || (host.contains('.') && host.split('.').all(|part| !part.is_empty()))
    };
    is_site.then_some(url)
}

fn search(words: &str) -> Url {
    Url::parse_with_params(SEARCH, [("q", words)]).expect("the search address is valid")
}

/// The address of an HTML file named in a chat, if it may open. The path is model output, and
/// Windows sends the owner's sign-in to any server it looks for a file on, so a path that leads
/// off this computer's drives must be refused before anything looks it up.
pub fn local_page(workdir: &Path, path: &str) -> Option<Url> {
    // A `#` can also be part of the file's name.
    page(workdir, path).or_else(|| {
        let (path, place) = path.rsplit_once('#')?;
        let mut url = page(workdir, path)?;
        url.set_fragment(Some(place));
        Some(url)
    })
}

/// Whether a page may load `url`: a file this computer's drives hold, whatever its kind. Asking
/// for one on a server would send the owner's sign-in there, as in `local_page`.
pub fn stays_on_this_pc(url: &Url) -> bool {
    if url.scheme() != "file" || has_encoded_slash(url) {
        return false;
    }
    let Some(path) = url.to_file_path().ok().and_then(|path| on_a_drive(&path)) else {
        return false;
    };
    if path.file_name().is_some_and(is_shortcut) {
        return false;
    }
    let mut links = Links::default();
    without_error_boxes(|| links.follow(&path)).is_some() && !links.ambiguous
}

/// Whether `url` is a file of `server` itself: a shortcut there can lead to any other server.
/// Works on the text alone.
pub fn is_on(server: &str, url: &Url) -> bool {
    let spelled_out = |path: PathBuf| {
        !path.file_name().is_some_and(is_shortcut) && !path.components().any(|part| unclear(&part))
    };
    url.scheme() == "file"
        && url.host_str() == Some(server)
        && !has_encoded_slash(url)
        && url.to_file_path().is_ok_and(spelled_out)
}

/// An encoded slash is part of a name to some readers and splits the path for others.
fn has_encoded_slash(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    path.contains("%2f") || path.contains("%5c")
}

/// The browser engine loads what a shortcut points to, which can be on a server.
fn is_shortcut(name: &OsStr) -> bool {
    name.to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".lnk")
}

fn page(workdir: &Path, path: &str) -> Option<Url> {
    let path = on_a_drive(&workdir.join(path)).filter(|path| is_html(path))?;
    let real = without_error_boxes(|| {
        let real = Links::default().follow(&path)?;
        real.is_file().then_some(real)
    })?;
    // The file that was checked, not the link to it, which Windows may resolve another way.
    is_html(&real).then(|| Url::from_file_path(real).ok())?
}

fn is_html(path: &Path) -> bool {
    path.extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("html") || kind.eq_ignore_ascii_case("htm"))
}

/// `path` made whole, if it is a full path on a drive letter. Works on the text alone.
fn on_a_drive(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    let rest = parts.as_path();
    if !path.is_absolute() || rest.components().any(|part| unclear(&part)) {
        return None;
    }
    let mut whole = OsString::from(format!("{}:", char::from(letter)));
    whole.push(rest);
    let whole = std::path::absolute(whole).ok()?;
    // A folder can be called `nul`, but asking about it by itself asks about the device.
    let is_itself = |path: &Path| std::path::absolute(path).is_ok_and(|own| own == path);
    whole.ancestors().all(is_itself).then_some(whole)
}

/// Windows drops a space or dot at the end of a path but keeps it inside one and in a link's target,
/// so `off ` can be two different folders. A colon names a stream hidden in a file, `a.txt:b.html`.
fn unclear(part: &Component) -> bool {
    match part {
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            name.ends_with([' ', '.']) || name.contains(':')
        }
        _ => false,
    }
}

/// Resolves the links in a path one by one, never passing through one that leads off the drives.
/// A cloned repository can hold a link to a server, and Windows would follow it by itself.
struct Links {
    left: u32,
    /// Windows resolves `..` in a link from where the path was opened, which past a junction is
    /// not where the link is, so it may reach another file than the one found here.
    ambiguous: bool,
}

impl Default for Links {
    fn default() -> Self {
        Self {
            left: MAX_LINKS,
            ambiguous: false,
        }
    }
}

impl Links {
    fn follow(&mut self, path: &Path) -> Option<PathBuf> {
        let mut real = PathBuf::new();
        for part in path.components() {
            real.push(part);
            if !matches!(part, Component::Normal(_)) {
                continue;
            }
            if !real.symlink_metadata().ok()?.is_symlink() {
                continue;
            }
            let target = fs::read_link(&real).ok()?;
            // `\folder` on this drive and `\Device\Mup\server`, which is a server, look the same.
            if target.has_root() && !target.is_absolute() {
                return None;
            }
            let climbs = target
                .components()
                .filter(|part| *part == Component::ParentDir);
            let climbs = climbs.count();
            let folders_above = real.parent()?.ancestors().count() - 1;
            // The letter of a drive made with `subst` stands for a folder, and `..` past the top
            // of that drive climbs out of it.
            if climbs > folders_above {
                return None;
            }
            if self.left < MAX_LINKS && climbs > 0 {
                self.ambiguous = true;
            }
            self.left = self.left.checked_sub(1)?;
            real = self.follow(&on_a_drive(&real.parent()?.join(target))?)?;
        }
        Some(real)
    }
}

/// Without a name and password, which can pass for the site itself in front of it. One that is too
/// long has no address: a part of it would open something else. Nor has one that the parser refuses,
/// as the engine opens some of those and a name could stand in it unseen.
pub fn told(address: String) -> String {
    if address.is_empty() {
        return address;
    }
    let Ok(mut url) = Url::parse(&address) else {
        return BLANK.into();
    };
    let address = if url.username().is_empty() && url.password().is_none() {
        address
    } else if url.set_username("").is_ok() && url.set_password(None).is_ok() {
        url.into()
    } else {
        BLANK.into()
    };
    if address.len() > MAX_ADDRESS {
        return BLANK.into();
    }
    address
}

/// An address that may open as a page. It can come from a chat, where one of another kind would run
/// as a script or start a program.
pub fn of_page(written: &str) -> Option<Url> {
    let url = Url::parse(written).ok()?;
    let is_page = matches!(url.scheme(), "http" | "https" | "file") || url.as_str() == BLANK;
    is_page.then_some(url)
}

/// Another program's address in a new window would leave an empty page behind.
pub fn shows_in_a_window(url: &str) -> bool {
    match Url::parse(url) {
        Ok(url) => matches!(
            url.scheme(),
            "http" | "https" | "file" | "about" | "blob" | "data"
        ),
        Err(_) => url.is_empty(),
    }
}

/// What the owner is told a page is called.
pub fn site_name(url: &str) -> String {
    let url = Url::parse(url).ok();
    let name = url.as_ref().and_then(|url| match url.scheme() {
        "http" | "https" => url.host_str(),
        "file" => Some("A local page"),
        _ => None,
    });
    name.unwrap_or("A page").into()
}

/// Whether something of a page can be saved: the browser itself would fetch the files of a local
/// one, also those of a server. `concerned`: the frame, link and picture, "" for none. A page
/// without an address of its own can be a local one's, and an address that the parser refuses can
/// be a file to the engine.
pub fn may_save(page: &str, concerned: &[String]) -> bool {
    let scheme = |address: &str| Url::parse(address).ok().map(|url| url.scheme().to_string());
    matches!(scheme(page).as_deref(), Some("http" | "https"))
        && concerned.iter().all(|address| {
            address.is_empty() || scheme(address).is_some_and(|scheme| scheme != "file")
        })
}

/// Whether Chromium takes both for one site, by the name that was registered: `mail.a.com` and
/// `a.com` are, `one.github.io` and `two.github.io` are not.
pub fn are_one_site(one: &str, other: &str) -> bool {
    let site = |address: &str| {
        let url = Url::parse(address)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))?;
        let host = url.host_str()?;
        let name = match url.host()? {
            Host::Domain(name) => psl::domain_str(name).unwrap_or(name),
            _ => host,
        };
        Some((url.scheme().to_string(), name.to_string()))
    };
    site(one).is_some_and(|one| site(other) == Some(one))
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    use std::process::Command;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn the_interface_gets_an_address_without_a_name_and_whole_or_not_at_all() {
        let long = |length: usize| "a".repeat(length);
        for (address, seen) in [
            (
                "http://a.example:pw@b.example:81/c?d#e",
                "http://b.example:81/c?d#e",
            ),
            ("http://a.example@b.example/", "http://b.example/"),
            ("http://:pw@b.example/", "http://b.example/"),
            ("https://b.example/@c:d", "https://b.example/@c:d"),
            ("file:///D:/a%20b.html", "file:///D:/a%20b.html"),
            // The engine opens hosts that the parser refuses.
            ("http://bank.example:pw@xn--a.example/", BLANK),
            ("http://xn--a.example/", BLANK),
            (BLANK, BLANK),
            ("", ""),
        ] {
            assert_eq!(told(address.into()), seen);
        }
        let most = format!("https://b.example/{}", long(MAX_ADDRESS - 18));
        assert_eq!(told(most.clone()), most);
        assert_eq!(told(most.clone() + "a"), BLANK);
        assert_eq!(
            told(format!("http://xn--a.example/{}", long(MAX_ADDRESS))),
            BLANK
        );
        let diagram = format!("https://b.example/#{}", long(60_000));
        assert_eq!(told(diagram.clone()), diagram);
        let name = format!("https://{}@b.example/", long(MAX_ADDRESS));
        assert_eq!(told(name), "https://b.example/");
    }

    fn reads(rows: &[(&str, &str)]) {
        for (typed, address) in rows {
            assert_eq!(read(typed).as_str(), *address, "{typed}");
            assert_eq!(read(address).as_str(), *address, "{typed}, read again");
        }
    }

    #[test]
    fn claude_opens_sites_and_html_files_and_no_other_file() {
        let folder = TempDir::new().unwrap();
        let repo = fs::canonicalize(folder.path()).unwrap();
        let repo = on_a_drive(&repo).unwrap();
        for name in ["a.html", "key.txt"] {
            std::fs::write(repo.join(name), "").unwrap();
        }
        let here = Url::from_file_path(&repo).unwrap();
        let opens = |address: &str| written(&repo, address).map(String::from);
        for (address, url) in [
            ("localhost:5173", "http://localhost:5173/".into()),
            ("example.com/a", "https://example.com/a".into()),
            ("a.html", format!("{here}/a.html")),
            (
                &format!("{here}/a.html?x=1#top"),
                format!("{here}/a.html?x=1#top"),
            ),
        ] {
            assert_eq!(opens(address), Some(url), "{address}");
        }
        let whole = repo.join("key.txt").display().to_string();
        for address in [
            &whole,
            &format!("{here}/key.txt"),
            here.as_str(),
            "file:///C:/",
            "file://server/share/a.html",
            "javascript:alert(1)",
            "two words",
        ] {
            assert_eq!(opens(address), None, "{address}");
        }
        assert!(is_for_claude("https://a.com/key.txt") && is_for_claude("file:///C:/a.html"));
        assert!(!is_for_claude("file:///C:/key.txt") && !is_for_claude("file:///C:/"));
    }

    #[test]
    fn this_computer_is_reached_over_http() {
        reads(&[
            ("localhost", "http://localhost/"),
            ("localhost:5173/a", "http://localhost:5173/a"),
            ("LOCALHOST:5173", "http://localhost:5173/"),
            ("127.0.0.1:80", "http://127.0.0.1/"),
            ("[::1]:3000", "http://[::1]:3000/"),
        ]);
    }

    #[test]
    fn a_site_is_reached_over_https() {
        reads(&[
            ("github.com", "https://github.com/"),
            (" github.com ", "https://github.com/"),
            ("example.co.uk/x?y=1", "https://example.co.uk/x?y=1"),
            ("example.com:8443/a b", "https://example.com:8443/a%20b"),
            ("192.168.1.5:8080", "https://192.168.1.5:8080/"),
        ]);
    }

    #[test]
    fn a_whole_address_is_kept() {
        for address in [
            "https://a.b/",
            "http://a.b/x?y=1#z",
            "about:blank",
            "file:///D:/a%20b/r%20%231.html#top",
        ] {
            assert_eq!(read(address).as_str(), address);
        }
        reads(&[("ABOUT:BLANK", "about:blank")]);
    }

    #[test]
    fn a_windows_path_is_a_file() {
        reads(&[
            (r"D:\a b\r #1.html", "file:///D:/a%20b/r%20%231.html"),
            (r#""D:\a.html""#, "file:///D:/a.html"),
            ("D:/a/../100%.html", "file:///D:/100%25.html"),
            (r"\\?\D:\a.html", "file:///D:/a.html"),
            (r"D:\", "file:///D:/"),
        ]);
    }

    #[test]
    fn anything_else_is_searched_for() {
        for text in [
            "how to fly a kite",
            "kite",
            "what is c++?",
            "\"an exact phrase\"",
            "is github.com down?",
            "someone@example.com",
            "3.14",
            "wait...",
            ".net",
            "a & b = 100%",
            "javascript:alert(1)",
            "data:text/html,x",
            "vscode:x",
            "about:settings",
            "https://",
            "D:a.html",
            r"\\?\GLOBALROOT\Device\Mup\server\a.html",
            r"\\.\pipe\a",
            "//todo",
            "//todo/later",
            "//server/share/",
            "// a comment/with/slashes",
            r"\\",
        ] {
            let url = read(text);
            assert_eq!(url.host_str(), Some("www.google.com"), "{text}");
            assert_eq!(url.path(), "/search", "{text}");
            assert_eq!(read(url.as_str()), url, "{text}, read again");
            let asked: Vec<_> = url.query_pairs().collect();
            assert_eq!(asked, [("q".into(), text.into())], "{text}");
        }
        reads(&[(
            "what is c++?",
            "https://www.google.com/search?q=what+is+c%2B%2B%3F",
        )]);
    }

    /// Each is the same page on a server.
    const ON_A_SERVER: [&str; 8] = [
        r"\\server\share\a.html",
        "//server/share/a.html",
        r"\\?\UNC\server\share\a.html",
        "//?/UNC/server/share/a.html",
        r"\\.\UNC\server\share\a.html",
        "file://server/share/a.html",
        "file:////server/share/a.html",
        r"file:\\server\share\a.html",
    ];

    #[test]
    fn a_network_path_the_owner_types_opens() {
        for typed in ON_A_SERVER {
            reads(&[(typed, "file://server/share/a.html")]);
        }
        reads(&[
            (r"\\server\a.html", "file://server/a.html"),
            (r"\\server", "file://server/"),
            ("file:////D:/a.html", "file:///D:/a.html"),
            ("file://localhost/D:/a.html", "file:///D:/a.html"),
            (r"\\localhost\share\a.html", "file://127.0.0.1/share/a.html"),
            ("//LOCALHOST/share/a.html", "file://127.0.0.1/share/a.html"),
            (
                "file://localhost/share/a.html",
                "file://127.0.0.1/share/a.html",
            ),
            (
                "file:////localhost/share/a.html",
                "file://127.0.0.1/share/a.html",
            ),
            (
                r#""\\nas.home\a b\r #1.html""#,
                "file://nas.home/a%20b/r%20%231.html",
            ),
            (
                "file://server/a%20b.html#top",
                "file://server/a%20b.html#top",
            ),
            (
                "file:////server/a%20b.html#top",
                "file://server/a%20b.html#top",
            ),
        ]);
    }

    fn repo() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        fs::create_dir_all(docs.join("folder.html")).unwrap();
        for name in ["a.html", "b.HTM", "c #1.html", "a.txt", "a.html.exe"] {
            fs::write(docs.join(name), "").unwrap();
        }
        let path = dir.path().to_path_buf();
        (dir, path)
    }

    #[track_caller]
    fn opens(workdir: &Path, path: &str, end: &str) {
        let url = local_page(workdir, path).unwrap_or_else(|| panic!("{path} was refused"));
        assert_eq!(url.scheme(), "file");
        assert_eq!(url.host_str(), None);
        assert!(url.as_str().ends_with(end), "{url}");
    }

    #[test]
    fn a_page_that_exists_opens() {
        let (_dir, repo) = repo();
        let whole = |name: &str| repo.join("docs").join(name).display().to_string();
        opens(&repo, "docs/a.html", "/docs/a.html");
        opens(&repo, r".\docs\..\docs\a.html", "/docs/a.html");
        opens(&repo, &whole("b.HTM"), "/docs/b.HTM");
        opens(&repo, &format!(r"\\?\{}", whole("a.html")), "/docs/a.html");
        opens(&repo, "docs/c #1.html", "/docs/c%20%231.html");
        opens(&repo, "docs/a.html#top", "/docs/a.html#top");
        opens(&repo, "docs/c #1.html#top", "/docs/c%20%231.html#top");
        opens(&repo, "docs/a.html#v1.html", "/docs/a.html#v1.html");
    }

    #[test]
    fn a_folder_with_a_long_path_prefix_is_still_local() {
        let (_dir, repo) = repo();
        let verbatim = PathBuf::from(format!(r"\\?\{}", repo.display()));
        opens(&verbatim, "docs/a.html", "/docs/a.html");
    }

    #[test]
    fn anything_but_a_page_that_exists_is_refused() {
        let (_dir, repo) = repo();
        fs::write(repo.join("docs").join("a.txt:hidden.html"), "").unwrap();
        for path in [
            "",
            "docs",
            "docs/missing.html",
            "docs/missing.html#top",
            "docs/folder.html",
            "docs/a.txt",
            "docs/a.txt#a.html",
            "docs/a.txt:hidden.html",
            "docs/a.html.exe",
            "docs/a.html:12",
            "docs/a.html\0",
        ] {
            assert_eq!(local_page(&repo, path), None, "{path}");
        }
    }

    #[test]
    fn a_network_path_in_a_chat_is_refused() {
        let (_dir, repo) = repo();
        let more = [
            r"\\server\a.html",
            "//server/a.html",
            r"\/server\share/a.html",
            r"/\server\share\a.html",
            r"\\?\UNC\server\a.html",
            r"\\?\GLOBALROOT\Device\Mup\server\share\a.html",
            r"\\server@SSL\DavWWWRoot\a.html",
            "file://server/a.html",
        ];
        for path in ON_A_SERVER.iter().chain(&more) {
            assert_eq!(on_a_drive(&repo.join(path)), None, "{path}");
            assert_eq!(local_page(&repo, path), None, "{path}");
        }
        for workdir in [r"\\server\share", r"\\?\UNC\server\share"] {
            assert_eq!(local_page(Path::new(workdir), "a.html"), None);
        }
    }

    fn junction(link: &Path, target: &Path) {
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, target])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    fn link_file(target: impl AsRef<Path>, link: PathBuf) {
        symlink_file(target, link).expect("symbolic links need Developer Mode or an administrator");
    }

    fn stays(path: &Path) -> bool {
        stays_on_this_pc(&Url::from_file_path(path).unwrap())
    }

    #[test]
    fn a_page_behind_a_junction_opens_at_its_own_address() {
        let (_dir, repo) = repo();
        junction(&repo.join("j"), &repo.join("docs"));
        junction(&repo.join("jj"), &repo.join("j"));
        for path in ["j/a.html", "jj/a.html"] {
            opens(&repo, path, "/docs/a.html");
            assert!(stays(&repo.join(path)), "{path}");
        }
        opens(&repo, "j/a.html#top", "/docs/a.html#top");
    }

    #[test]
    fn a_junction_off_the_drive_letters_is_refused() {
        let (_dir, repo) = repo();
        let mut parts = repo.components();
        let drive = format!(r"{}\", parts.next().unwrap().as_os_str().display());
        let volume = Command::new("mountvol")
            .args([&drive, "/L"])
            .output()
            .unwrap();
        let volume = PathBuf::from(String::from_utf8(volume.stdout).unwrap().trim());
        parts.next();
        junction(
            &repo.join("off"),
            &volume.join(parts.as_path()).join("docs"),
        );
        assert!(repo.join("off").join("a.html").is_file());
        assert_eq!(local_page(&repo, "off/a.html"), None);
        assert!(!stays(&repo.join("off").join("a.html")));
    }

    #[test]
    fn junctions_that_go_round_are_refused() {
        let (_dir, repo) = repo();
        junction(&repo.join("one"), &repo.join("two"));
        junction(&repo.join("two"), &repo.join("one"));
        assert_eq!(local_page(&repo, "one/a.html"), None);
        assert!(!stays(&repo.join("one").join("a.html")));
    }

    /// Asked about by itself, each of these is another file to Windows than it is inside a path,
    /// so a link of that name would go unseen.
    #[test]
    fn a_folder_windows_reads_as_another_name_is_refused() {
        let (_dir, repo) = repo();
        for name in ["off ", "off..", "nul"] {
            let made = repo.join("made");
            junction(&made, &repo.join("docs"));
            let odd = format!(r"\\?\{}\{name}", repo.display());
            fs::rename(&made, odd).unwrap();
            let path = format!("{name}/a.html");
            assert!(repo.join(&path).is_file(), "{path}");
            assert_eq!(on_a_drive(&repo.join(&path)), None, "{path}");
            assert_eq!(local_page(&repo, &path), None, "{path}");
            assert!(!stays(&repo.join(&path)), "{path}");
        }
    }

    #[test]
    fn a_symbolic_link_is_followed_only_while_it_stays_on_the_drives() {
        let (_dir, repo) = repo();
        let docs = repo.join("docs");
        link_file(r"docs\a.html", repo.join("up.html"));
        symlink_dir(&docs, repo.join("linked")).unwrap();
        for path in ["up.html", "linked/a.html"] {
            opens(&repo, path, "/docs/a.html");
            assert!(stays(&repo.join(path)), "{path}");
        }

        link_file(r"\\localhost\none\a.html", repo.join("off.html"));
        symlink_dir(r"\\localhost\none", repo.join("off")).unwrap();
        link_file(r"..\off\a.html", docs.join("off.html"));
        for path in ["off.html", "off/a.html", "docs/off.html"] {
            let whole = on_a_drive(&repo.join(path)).unwrap();
            assert_eq!(Links::default().follow(&whole), None, "{path}");
            assert_eq!(local_page(&repo, path), None, "{path}");
            assert!(!stays(&whole), "{path}");
        }
    }

    /// Windows keeps the space at the end of a link's target, though it drops one from a path.
    #[test]
    fn a_link_to_a_name_that_ends_in_a_space_is_refused() {
        let (_dir, repo) = repo();
        fs::create_dir(repo.join("off")).unwrap();
        fs::write(repo.join("off").join("a.html"), "harmless").unwrap();
        let spaced = PathBuf::from(format!(r"\\?\{}\off ", repo.display()));
        fs::create_dir(&spaced).unwrap();
        fs::write(spaced.join("a.html"), "other").unwrap();
        for (link, target) in [("whole", spaced.as_path()), ("near", Path::new("off "))] {
            symlink_dir(target, repo.join(link)).unwrap();
            let page = repo.join(link).join("a.html");
            assert_eq!(fs::read(&page).unwrap(), b"other", "{link}");
            assert_eq!(local_page(&repo, &format!("{link}/a.html")), None, "{link}");
            assert!(!stays(&page), "{link}");
        }
    }

    #[test]
    fn a_link_with_a_root_but_no_drive_is_refused() {
        let (_dir, repo) = repo();
        let docs = repo.join("docs");
        let rooted =
            PathBuf::from(r"\").join(docs.strip_prefix(docs.ancestors().last().unwrap()).unwrap());
        symlink_dir(&rooted, repo.join("rooted")).unwrap();
        assert!(!fs::read_link(repo.join("rooted")).unwrap().is_absolute());
        assert_eq!(local_page(&repo, "rooted/a.html"), None);
        assert!(!stays(&repo.join("rooted").join("a.html")));
    }

    /// The letter of a drive made with `subst` stands for a folder, which `..` can climb out of.
    #[test]
    fn a_link_that_climbs_past_the_top_of_its_drive_is_refused() {
        let (_dir, repo) = repo();
        let names = repo.strip_prefix(repo.ancestors().last().unwrap()).unwrap();
        let above = names.components().count();
        for (link, climbs) in [("top.html", above), ("past.html", above + 1)] {
            let target = PathBuf::from(r"..\".repeat(climbs))
                .join(names)
                .join(r"docs\a.html");
            link_file(target, repo.join(link));
        }
        opens(&repo, "top.html", "/docs/a.html");
        assert_eq!(local_page(&repo, "past.html"), None);
        assert!(!stays(&repo.join("past.html")));
    }

    /// A page that loads a shortcut gets what it points to, on a server too.
    #[test]
    fn a_page_may_not_load_a_windows_shortcut() {
        let (_dir, repo) = repo();
        let here = Url::from_file_path(&repo).unwrap();
        for name in ["s.lnk", "S2.LNK", ".lnk", "hidden.lnk.js", "lnk"] {
            fs::write(repo.join(name), "").unwrap();
        }
        let may_load =
            |name: &str| stays_on_this_pc(&Url::parse(&format!("{here}/{name}")).unwrap());
        for name in [
            "s.lnk",
            "S.LNK",
            "s2.lnk",
            "s%2elnk",
            "s.ln%6B",
            "s.lnk?v=1#x",
            ".lnk",
        ] {
            assert!(!may_load(name), "{name}");
        }
        for name in ["hidden.lnk.js", "lnk"] {
            assert!(may_load(name), "{name}");
        }
    }

    #[test]
    fn a_page_is_judged_by_the_file_its_link_leads_to() {
        let (_dir, repo) = repo();
        fs::write(repo.join(".env"), "").unwrap();
        link_file(".env", repo.join("env.html"));
        link_file(r"docs\a.html", repo.join("page.txt"));
        assert_eq!(local_page(&repo, "env.html"), None);
        assert_eq!(local_page(&repo, "page.txt"), None);
    }

    /// Windows resolves the link from the junction's place, not from where the junction leads.
    #[test]
    fn a_link_that_climbs_out_of_a_junction_never_opens_the_other_file() {
        let (_dir, repo) = repo();
        let one = repo.join("deep").join("one");
        fs::create_dir_all(&one).unwrap();
        fs::write(repo.join("deep").join("t.html"), "harmless").unwrap();
        fs::write(repo.join("t.html"), "other").unwrap();
        junction(&repo.join("j"), &one);
        link_file(r"..\t.html", one.join("rel.html"));
        assert_eq!(fs::read(repo.join("j").join("rel.html")).unwrap(), b"other");

        opens(&repo, "j/rel.html", "/deep/t.html");
        assert!(stays(&one.join("rel.html")));
        assert!(!stays(&repo.join("j").join("rel.html")));
    }

    #[test]
    fn a_page_may_load_any_file_on_this_pc_and_nothing_else() {
        let (_dir, repo) = repo();
        let docs = repo.join("docs");
        for name in ["a.txt", "a.html.exe", "c #1.html", "folder.html"] {
            assert!(stays(&docs.join(name)), "{name}");
        }
        assert!(!stays(&docs.join("missing.css")));
        let here = Url::from_file_path(&docs).unwrap();
        assert!(stays_on_this_pc(
            &Url::parse(&format!("{here}/a.txt?v=1#x")).unwrap()
        ));
        for address in [
            "https://example.com/a.css",
            "about:blank",
            "data:text/css,x",
            "file:///",
            "file:///a.css",
            "file://server/share/a.css",
            "file:////server/share/a.css",
            "file:///%5C%5Cserver/share/a.css",
            &format!("{here}%2Fa.txt"),
            &format!("{here}%5ca.txt"),
        ] {
            let url = Url::parse(address).unwrap();
            assert!(!stays_on_this_pc(&url), "{address}");
        }
    }

    #[test]
    fn a_typed_server_gives_its_own_files_and_no_shortcut() {
        let is_on = |url: &str| is_on("server", &Url::parse(url).unwrap());
        for url in [
            "file://server/share/a.html",
            "file://SERVER/share/a%20b/c.js?v=1#x",
            "file://server/share/a.lnk/c.js",
        ] {
            assert!(is_on(url), "{url}");
        }
        for url in [
            "file://other/share/a.html",
            "file://server.other/share/a.html",
            "file:///D:/a.html",
            "http://server/share/a.html",
            "file://server/share/a.LNK",
            "file://server/share/a%2elnk",
            "file://server/share/a.lnk%20",
            "file://server/share/a.lnk.",
            "file://server/share/a%2Fb.lnk",
            "file://server/share/a.txt:b.html",
        ] {
            assert!(!is_on(url), "{url}");
        }
    }

    #[test]
    fn an_address_opens_as_it_was_written_in_a_chat() {
        for written in ["https:ex.com", r"https:\\ex.com", "HtTpS://ex.com"] {
            let url = of_page(written).unwrap();
            assert_eq!(url.as_str(), "https://ex.com/", "{written}");
        }
        for other in [
            "javascript:alert(1)",
            "vscode:x",
            "data:text/html,x",
            "ex.com",
        ] {
            assert_eq!(of_page(other), None, "{other}");
        }
    }

    #[test]
    fn a_local_page_opens_by_the_address_it_was_given() {
        let folder = tempfile::tempdir().unwrap();
        let name = "a b #1 100% é.html";
        std::fs::write(folder.path().join(name), "x").unwrap();
        let given = String::from(local_page(folder.path(), name).unwrap());
        assert_eq!(of_page(&given).unwrap().as_str(), given);
    }

    #[test]
    fn a_notice_calls_only_a_file_a_local_page() {
        for (url, name) in [
            ("https://a.example:81/b", "a.example"),
            ("http://bank.example:pw@a.example/", "a.example"),
            ("file:///D:/a.html", "A local page"),
            ("http://bank.example:pw@xn--a.example/", "A page"),
            ("about:blank", "A page"),
            ("blob:https://a.example/1", "A page"),
            ("", "A page"),
        ] {
            assert_eq!(site_name(url), name, "{url}");
        }
    }

    #[test]
    fn only_a_web_page_can_be_saved_and_nothing_from_a_file_in_it() {
        let web = "https://a.example/";
        let file = "file:///D:/a.html";
        assert!(may_save(web, &["".into(), web.into(), "blob:x".into()]));
        assert!(!may_save(web, &["".into(), "FILE://server/a.png".into()]));
        assert!(!may_save(web, &["".into(), "file://xn--a/a.png".into()]));
        for page in [file, "about:blank", "", "blob:file:///x"] {
            assert!(!may_save(page, &[]), "{page}");
        }
    }

    #[test]
    fn one_site_goes_by_the_name_that_was_registered() {
        for (one, other) in [
            ("https://mail.example.com/a", "https://docs.example.com/"),
            ("https://example.co.uk", "https://a.b.example.co.uk:8443"),
            ("http://a.site.localhost:1", "http://b.site.localhost:2"),
            ("http://localhost:1", "http://localhost:2"),
            ("http://127.0.0.1:1", "http://127.0.0.1:2"),
        ] {
            assert!(are_one_site(one, other), "{one} {other}");
        }
        for (one, other) in [
            ("https://one.github.io", "https://two.github.io"),
            ("https://one.co.uk", "https://two.co.uk"),
            ("https://github.io", "https://one.github.io"),
            ("http://a.example.com", "https://a.example.com"),
            ("http://10.0.0.1", "http://11.0.0.1"),
            ("http://127.0.0.1", "http://localhost"),
            ("https://example.com", "https://example.com.evil.net"),
            ("file:///C:/a.html", "file:///C:/a.html"),
            ("", ""),
        ] {
            assert!(!are_one_site(one, other), "{one} {other}");
        }
    }
}
