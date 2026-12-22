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
        .or_else(|| on_a_server(bare))
        .or_else(|| whole_address(bare))
        .or_else(|| site(bare))
        .unwrap_or_else(|| search(typed))
}

fn file(path: &Path) -> Option<Url> {
    Url::from_file_path(on_a_drive(path)?).ok()
}

/// `\\server\share\a.html` in any spelling Windows takes. Only the owner's own typing may open one.
fn on_a_server(text: &str) -> Option<Url> {
    let text = text.replace('/', r"\");
    let path = text.strip_prefix(r"\\")?;
    let long = path.starts_with(['?', '.'])
        && path
            .get(1..6)
            .is_some_and(|unc| unc.eq_ignore_ascii_case(r"\UNC\"));
    let path = if long { &path[6..] } else { path };
    let mut names = path.split('\\').filter(|name| !name.is_empty());
    let server = names.next().filter(|server| *server != ".")?;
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
        "file" => {
            // The parser drops the extra slashes of `file:////server/share`, and takes the server
            // for a folder.
            let rest = text.get("file:".len()..)?;
            let url = if rest.replace('\\', "/").starts_with("////") {
                Url::parse(&format!("file://{}", rest.trim_start_matches(['/', '\\']))).ok()?
            } else {
                url
            };
            let opens = url.host_str().is_some() || on_a_drive(&url.to_file_path().ok()?).is_some();
            opens.then_some(url)
        }
        _ => None,
    }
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
    // An encoded slash is part of a name to some readers and splits the path for others.
    let encoded_slash = |path: &str| path.contains("%2f") || path.contains("%5c");
    if url.scheme() != "file" || encoded_slash(&url.path().to_ascii_lowercase()) {
        return false;
    }
    let Some(path) = url.to_file_path().ok().and_then(|path| on_a_drive(&path)) else {
        return false;
    };
    let mut links = Links::default();
    without_error_boxes(|| links.follow(&path)).is_some() && !links.ambiguous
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
    // Windows drops a space or dot at the end of a path but keeps it inside one and in a link's
    // target, so `off ` can be two different folders. A colon names a stream hidden in a file,
    // `a.txt:b.html`.
    let unclear = |part| match part {
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            name.ends_with([' ', '.']) || name.contains(':')
        }
        _ => false,
    };
    if !path.is_absolute() || rest.components().any(unclear) {
        return None;
    }
    let mut whole = OsString::from(format!("{}:", char::from(letter)));
    whole.push(rest);
    let whole = std::path::absolute(whole).ok()?;
    // A folder can be called `nul`, but asking about it by itself asks about the device.
    let is_itself = |path: &Path| std::path::absolute(path).is_ok_and(|own| own == path);
    whole.ancestors().all(is_itself).then_some(whole)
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
            let climbs = |part| matches!(part, Component::ParentDir | Component::RootDir);
            if self.left < MAX_LINKS && !target.is_absolute() && target.components().any(climbs) {
                self.ambiguous = true;
            }
            self.left = self.left.checked_sub(1)?;
            real = self.follow(&on_a_drive(&real.parent()?.join(target))?)?;
        }
        Some(real)
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    use std::process::Command;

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
            r"\\",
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
}
