use std::ffi::OsString;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf, Prefix};

use tauri::Url;

use crate::picker::without_error_boxes;

const SEARCH: &str = "https://www.google.com/search";

/// Enough for any real folder; a loop of links ends here.
const MAX_LINKS: u32 = 32;

/// The address for what was typed in the address box: a file, a site, or a search for the words.
pub fn read(typed: &str) -> Url {
    let typed = typed.trim();
    let bare = typed.trim_matches('"').trim();
    file(Path::new(bare))
        .or_else(|| whole_address(bare))
        .or_else(|| site(bare))
        .unwrap_or_else(|| search(typed))
}

fn file(path: &Path) -> Option<Url> {
    Url::from_file_path(on_a_drive(path)?).ok()
}

fn whole_address(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    let kept = match url.scheme() {
        "http" | "https" => true,
        "about" => url.path() == "blank",
        "file" => on_a_drive(&url.to_file_path().ok()?).is_some(),
        _ => false,
    };
    kept.then_some(url)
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

fn page(workdir: &Path, path: &str) -> Option<Url> {
    let path = on_a_drive(&workdir.join(path))?;
    let kind = path.extension()?;
    if !kind.eq_ignore_ascii_case("html") && !kind.eq_ignore_ascii_case("htm") {
        return None;
    }
    let mut links_left = MAX_LINKS;
    let real = without_error_boxes(|| follow_links(&path, &mut links_left).filter(|p| p.is_file()));
    real.and_then(|_| Url::from_file_path(path).ok())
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
    // A colon further on names a stream hidden in a file, `a.txt:b.html`.
    if !path.is_absolute() || rest.to_string_lossy().contains(':') {
        return None;
    }
    let mut whole = OsString::from(format!("{}:", char::from(letter)));
    whole.push(rest);
    let whole = std::path::absolute(whole).ok()?;
    // Windows can turn a name such as `nul` into a device.
    match whole.components().next()? {
        Component::Prefix(prefix) if matches!(prefix.kind(), Prefix::Disk(_)) => Some(whole),
        _ => None,
    }
}

/// `path` with its links resolved one by one, or `None` when one leads off the drives. A cloned
/// repository can hold a link to a server, and Windows would follow it by itself.
fn follow_links(path: &Path, links_left: &mut u32) -> Option<PathBuf> {
    let mut real = PathBuf::new();
    for part in path.components() {
        real.push(part);
        if !matches!(part, Component::Normal(_)) || !real.is_symlink() {
            continue;
        }
        *links_left = links_left.checked_sub(1)?;
        let target = real.parent()?.join(fs::read_link(&real).ok()?);
        real = follow_links(&on_a_drive(&target)?, links_left)?;
    }
    Some(real)
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::{symlink_dir, symlink_file};

    use tempfile::TempDir;

    use super::*;

    fn reads(rows: &[(&str, &str)]) {
        for (typed, address) in rows {
            assert_eq!(read(typed).as_str(), *address, "{typed}");
        }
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
            r"\\server\a.html",
            r"\\server.example\share\a.html",
            "//server.example/a.html",
            r"\\?\UNC\server\share\a.html",
            "file://server/a.html",
            "file:////server/share/a.html",
        ] {
            let url = read(text);
            assert_eq!(url.host_str(), Some("www.google.com"), "{text}");
            assert_eq!(url.path(), "/search", "{text}");
            let asked: Vec<_> = url.query_pairs().collect();
            assert_eq!(asked, [("q".into(), text.into())], "{text}");
        }
        reads(&[(
            "what is c++?",
            "https://www.google.com/search?q=what+is+c%2B%2B%3F",
        )]);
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

    const NETWORK: [&str; 13] = [
        r"\\server\a.html",
        r"\\server\share\a.html",
        "//server/a.html",
        "//server/share/a.html",
        r"\/server\share/a.html",
        r"/\server\share\a.html",
        r"\\?\UNC\server\a.html",
        "//?/UNC/server/share/a.html",
        r"\\.\UNC\server\share\a.html",
        r"\\?\GLOBALROOT\Device\Mup\server\share\a.html",
        r"\\server@SSL\DavWWWRoot\a.html",
        "file://server/a.html",
        "file:////server/share/a.html",
    ];

    #[test]
    fn a_network_path_is_refused() {
        let (_dir, repo) = repo();
        for path in NETWORK {
            assert_eq!(on_a_drive(&repo.join(path)), None, "{path}");
            assert_eq!(local_page(&repo, path), None, "{path}");
        }
        for workdir in [r"\\server\share", r"\\?\UNC\server\share"] {
            assert_eq!(local_page(Path::new(workdir), "a.html"), None);
        }
    }

    #[test]
    fn a_link_is_followed_only_while_it_stays_on_the_drives() {
        let (_dir, repo) = repo();
        let elsewhere = repo.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        // Making a link takes a right a PC may not give.
        if let Err(err) = symlink_dir(repo.join("docs"), repo.join("linked")) {
            assert!(std::env::var_os("CI").is_none(), "{err}");
            eprintln!("skipped: {err}");
            return;
        }
        symlink_file(r"..\docs\a.html", elsewhere.join("up.html")).unwrap();
        symlink_dir(&elsewhere, repo.join("docs").join("over")).unwrap();
        opens(&repo, "linked/a.html", "/linked/a.html");
        opens(&repo, "docs/over/up.html", "/docs/over/up.html");

        symlink_file(r"\\localhost\none\a.html", repo.join("off.html")).unwrap();
        symlink_dir(r"\\localhost\none", repo.join("off")).unwrap();
        symlink_file(r"..\off\a.html", elsewhere.join("off.html")).unwrap();
        symlink_file("round.html", repo.join("round.html")).unwrap();
        for path in ["off.html", "off/a.html", "docs/over/off.html", "round.html"] {
            let whole = on_a_drive(&repo.join(path)).unwrap();
            let mut links_left = MAX_LINKS;
            assert_eq!(follow_links(&whole, &mut links_left), None, "{path}");
            assert_eq!(local_page(&repo, path), None, "{path}");
        }
    }
}
