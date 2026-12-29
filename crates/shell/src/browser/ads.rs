//! Ads in web pages: what a page may not load, what is hidden in it, and the lists that say so.

use std::collections::{BTreeSet, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, SystemTime};
use std::{fmt::Write, fs};

use adblock::Engine;
use adblock::cosmetic_filter_cache::{ProceduralOrActionFilter, UrlSpecificResources};
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::Resource;
use flate2::read::GzDecoder;
use url::{Host, Url};

use super::zoom::write;

const FRESH_FOR: Duration = Duration::from_secs(24 * 60 * 60);

pub struct List {
    pub name: &'static str,
    pub url: &'static str,
    title: &'static str,
    shipped: &'static [u8],
}

/// `tools/ad-lists.mjs` fetches the shipped ones.
const LISTS: [List; 4] = [
    List {
        name: "easylist",
        url: "https://easylist.to/easylist/easylist.txt",
        title: "! Title: EasyList",
        shipped: include_bytes!("ads/easylist.txt.gz"),
    },
    List {
        name: "ublock",
        url: "https://ublockorigin.github.io/uAssets/filters/filters.min.txt",
        title: "! Title: uBlock filters",
        shipped: include_bytes!("ads/ublock.txt.gz"),
    },
    List {
        name: "unbreak",
        url: "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt",
        title: "! Title: uBlock filters – Unbreak",
        shipped: include_bytes!("ads/unbreak.txt.gz"),
    },
    List {
        name: "quick-fixes",
        url: "https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt",
        title: "! Title: uBlock filters – Quick fixes",
        shipped: include_bytes!("ads/quick-fixes.txt.gz"),
    },
];

/// uBlock's own scripts, which the lists only name. `tools/ad-scripts.mjs` packs them.
const SCRIPTS: &[u8] = include_bytes!("ads/scripts.json.gz");

fn unpacked(shipped: &[u8]) -> String {
    let mut text = String::new();
    let read = GzDecoder::new(shipped).read_to_string(&mut text);
    read.expect("what is shipped is whole");
    text
}

impl List {
    fn shipped(&self) -> String {
        unpacked(self.shipped)
    }

    /// A network that wants a sign-in first answers with a page of its own, and a line that breaks
    /// off with half a list.
    fn is(&self, text: &str) -> bool {
        text.lines().take(20).any(|line| line.trim() == self.title)
            && text.len() > self.shipped().len() / 2
    }
}

struct Rules {
    engine: Engine,
    /// What is hidden on every site that has no exception for it.
    everywhere: Vec<String>,
    /// What the lists say is hidden nowhere after all, which the engine does not take.
    nowhere: HashSet<String>,
}

impl Rules {
    fn read(texts: impl IntoIterator<Item = String>) -> Self {
        let mut set = FilterSet::new(false);
        // The engine gives these only for the names that a page has, which it would have to be asked
        // for again with every change of the page.
        let mut names = HashSet::new();
        let mut nowhere = HashSet::new();
        for text in texts {
            let text = for_feresa(&text);
            for line in text.lines() {
                if let Some(selector) = line.strip_prefix("##") {
                    names.extend(names_in(selector).map(String::from));
                } else if let Some(selector) = line.strip_prefix("#@#") {
                    nowhere.insert(selector.to_string());
                }
            }
            set.add_filter_list(text, ParseOptions::default());
        }
        let mut engine = Engine::new_with_filter_set(set);
        let scripts: Vec<Resource> =
            serde_json::from_str(&unpacked(SCRIPTS)).expect("the shipped scripts are whole");
        engine.use_resources(scripts);
        let mut everywhere = engine.hidden_class_id_selectors(&names, &names, &nowhere);
        everywhere.sort_unstable();
        everywhere.dedup();
        Self {
            engine,
            everywhere,
            nowhere,
        }
    }

    fn block(&self, address: &str, from: &str, kind: &str) -> bool {
        Request::new(address, from, kind, "get").is_ok_and(|request| {
            let found = self.engine.check_network_request(&request);
            found.important || (found.filter.is_some() && found.exception.is_none())
        })
    }

    fn style(&self, address: &str, is_frame: bool) -> String {
        let own = self.engine.url_cosmetic_resources(address);
        let mut style = String::new();
        // One rule each: a selector that Chromium does not know takes its whole rule along.
        let mut hide = |selector: &String| {
            if !selector.contains(['{', '}']) {
                let _ = writeln!(style, "{selector}{{display:none!important}}");
            }
        };
        let its = own.hide_selectors.iter();
        its.filter(|selector| !self.nowhere.contains(*selector))
            .for_each(&mut hide);
        if !is_frame && !own.generichide {
            let all = self.everywhere.iter();
            all.filter(|selector| !own.exceptions.contains(*selector))
                .for_each(hide);
        }
        for (selector, look) in special(&own).iter().filter_map(|one| one.as_css()) {
            if !selector.contains(['{', '}']) && !look.contains(['{', '}']) {
                let _ = writeln!(style, "{selector}{{{look}}}");
            }
        }
        style
    }
}

/// What is hidden by more than a selector of CSS.
fn special(own: &UrlSpecificResources) -> Vec<ProceduralOrActionFilter> {
    let all = own.procedural_actions.iter();
    all.filter_map(|one| serde_json::from_str(one).ok())
        .collect()
}

/// The classes and ids in a selector.
fn names_in(selector: &str) -> impl Iterator<Item = &str> {
    let parts = selector.split(['.', '#']).skip(1);
    parts.filter_map(|part| {
        let end = part.find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '\\')));
        let name = &part[..end.unwrap_or(part.len())];
        (!name.is_empty()).then_some(name)
    })
}

/// The lines of a list that are meant for a browser like this one. Those that count on a harmless copy
/// in place of what they block and overrule every exception for it are left out: without the copy they
/// break video players.
fn for_feresa(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut within = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(condition) = line.strip_prefix("!#if ") {
            within.push(holds(condition));
        } else if line.starts_with("!#else") {
            if let Some(last) = within.last_mut() {
                *last = !*last;
            }
        } else if line.starts_with("!#endif") {
            within.pop();
        } else if within.iter().all(|holds| *holds)
            && !line.contains("redirect-rule=")
            && !(line.contains("redirect=") && line.contains("important"))
        {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

fn holds(condition: &str) -> bool {
    let one = |name: &str| match name.trim().strip_prefix('!') {
        Some(name) => !is_so(name),
        None => is_so(name.trim()),
    };
    condition.split("||").any(|all| all.split("&&").all(one))
}

fn is_so(name: &str) -> bool {
    matches!(name.trim(), "ext_ublock" | "env_chromium")
}

/// Which name an answer of the owner's holds for, `a.com` for `www.a.com` too. None for a page of
/// the owner's own: a file, or a server on this PC or in the home network.
fn site(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    match url.host()? {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            let last = name.rsplit_once('.')?.1;
            let is_own = matches!(
                last,
                "localhost" | "test" | "local" | "lan" | "internal" | "arpa"
            );
            (!is_own).then(|| psl::domain_str(name).unwrap_or(name).into())
        }
        Host::Ipv4(ip) => {
            let is_own = ip.is_loopback() || ip.is_private() || ip.is_link_local();
            (!is_own && !ip.is_unspecified()).then(|| ip.to_string())
        }
        Host::Ipv6(ip) => {
            let is_own = ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local();
            (!is_own && !ip.is_unspecified()).then(|| ip.to_string())
        }
    }
}

/// Its scripts would work on the player for ads that a paid account does not have.
fn is_youtube(address: &str) -> bool {
    let site = site(address);
    site.is_some_and(|site| matches!(&*site, "youtube.com" | "youtube-nocookie.com"))
}

pub struct Ads {
    folder: PathBuf,
    rules: RwLock<Option<Arc<Rules>>>,
    /// The sites the owner lets show theirs.
    off: RwLock<BTreeSet<String>>,
}

impl Ads {
    /// `folder` holds the browser's data. Nothing is blocked before `load`.
    pub fn new(folder: &Path) -> Self {
        let off = fs::read(folder.join("ads-shown.json")).ok();
        let off = off.and_then(|text| serde_json::from_slice(&text).ok());
        Self {
            folder: folder.into(),
            rules: RwLock::default(),
            off: RwLock::new(off.unwrap_or_default()),
        }
    }

    fn file(&self, list: &List) -> PathBuf {
        self.folder.join("ads").join(format!("{}.txt", list.name))
    }

    /// Takes a good part of a second.
    pub fn load(&self) {
        let texts = LISTS.iter().map(|list| {
            let kept = fs::read_to_string(self.file(list)).ok();
            kept.filter(|text| list.is(text))
                .unwrap_or_else(|| list.shipped())
        });
        let rules = Arc::new(Rules::read(texts));
        *self.rules.write().unwrap_or_else(PoisonError::into_inner) = Some(rules);
    }

    fn rules(&self) -> Option<Arc<Rules>> {
        let rules = self.rules.read();
        rules.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn rules_on(&self, page: &str) -> Option<Arc<Rules>> {
        let is_on = self.is_on(page) == Some(true);
        is_on.then(|| self.rules())?
    }

    /// The lists to fetch again.
    pub fn due(&self) -> Vec<&'static List> {
        let is_fresh = |list: &&List| {
            let written = fs::metadata(self.file(list)).and_then(|file| file.modified());
            written.is_ok_and(|at| {
                let age = SystemTime::now().duration_since(at);
                age.is_ok_and(|age| age < FRESH_FOR)
            })
        };
        LISTS.iter().filter(|list| !is_fresh(list)).collect()
    }

    /// Whether `text` is that list, which `load` then reads.
    pub fn keep(&self, name: &str, text: &str) -> io::Result<bool> {
        let list = LISTS.iter().find(|list| list.name == name);
        let Some(list) = list.filter(|list| list.is(text)) else {
            return Ok(false);
        };
        fs::create_dir_all(self.folder.join("ads"))?;
        write(&self.file(list), text.as_bytes())?;
        Ok(true)
    }

    /// None where Feresa never blocks any.
    pub fn is_on(&self, page: &str) -> Option<bool> {
        let off = self.off.read().unwrap_or_else(PoisonError::into_inner);
        site(page).map(|site| !off.contains(&site))
    }

    /// It holds also when it could not be written.
    pub fn set(&self, page: &str, on: bool) -> io::Result<()> {
        let Some(site) = site(page) else {
            return Ok(());
        };
        let mut off = self.off.write().unwrap_or_else(PoisonError::into_inner);
        if on {
            off.remove(&site);
        } else {
            off.insert(site);
        }
        write(
            &self.folder.join("ads-shown.json"),
            &serde_json::to_vec(&*off)?,
        )
    }

    /// `page` is what the tab shows, `from` the document in it that asks, `kind` as the lists call it.
    pub fn blocks(&self, address: &str, page: &str, from: &str, kind: &str) -> bool {
        self.rules_on(page)
            .is_some_and(|rules| rules.block(address, from, kind))
    }

    /// The CSS that hides ads in a document. A frame does without the long list of
    /// class names and ids.
    pub fn style(&self, address: &str, page: &str) -> Option<String> {
        Some(self.rules_on(page)?.style(address, address != page))
    }

    /// What it takes to hide more than CSS does.
    fn beyond_css(&self, address: &str, page: &str) -> Option<UrlSpecificResources> {
        let rules = self.rules_on(page)?;
        let is_youtube = is_youtube(address) || is_youtube(page);
        (!is_youtube).then(|| rules.engine.url_cosmetic_resources(address))
    }

    /// Runs in the document before its own scripts, to keep it from finding out that ads are blocked.
    pub fn script(&self, address: &str, page: &str) -> Option<String> {
        let own = self.beyond_css(address, page)?;
        // The scripts look for settings under this name.
        (!own.injected_script.is_empty()).then(|| {
            let script = own.injected_script;
            format!("(() => {{\nconst scriptletGlobals = {{}};\n{script}\n}})()")
        })
    }

    /// What the page's own side hides, as it takes more than CSS.
    pub fn special(&self, address: &str, page: &str) -> Vec<ProceduralOrActionFilter> {
        let own = self.beyond_css(address, page);
        let mut special = own.as_ref().map(special).unwrap_or_default();
        special.retain(|one| one.as_css().is_none());
        special
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEWS: &str = "https://www.news.example.com/today";

    fn ads(text: &str) -> (tempfile::TempDir, Ads) {
        let folder = tempfile::tempdir().unwrap();
        let ads = Ads::new(folder.path());
        *ads.rules.write().unwrap() = Some(Arc::new(Rules::read([text.to_string()])));
        (folder, ads)
    }

    #[test]
    fn the_shipped_lists_block_ads_and_leave_sites_alone() {
        let folder = tempfile::tempdir().unwrap();
        let ads = Ads::new(folder.path());
        let ad = "https://securepubads.g.doubleclick.net/tag/js/gpt.js";
        assert!(!ads.blocks(ad, NEWS, NEWS, "script"));
        ads.load();
        assert!(ads.blocks(ad, NEWS, NEWS, "script"));
        for (address, kind) in [
            ("https://www.news.example.com/app.js", "script"),
            ("https://cdn.jsdelivr.net/npm/vue@3/dist/vue.js", "script"),
            ("https://accounts.google.com/gsi/client", "script"),
            (
                "https://challenges.cloudflare.com/turnstile/v0/api.js",
                "script",
            ),
            ("https://js.stripe.com/v3/", "script"),
        ] {
            assert!(!ads.blocks(address, NEWS, NEWS, kind), "{address}");
        }
        let style = ads.style(NEWS, NEWS).unwrap();
        assert!(style.contains("\n.adsbygoogle-wrapper{display:none!important}"));
        assert!(ads.rules().unwrap().everywhere.len() > 5_000);
    }

    #[test]
    fn the_owners_own_pages_are_left_alone() {
        let (_folder, ads) = ads("||ads.example^\n##.ad");
        let ad = "https://ads.example/a.js";
        assert!(ads.blocks(ad, NEWS, NEWS, "script"));
        for page in [
            "file:///D:/a.html",
            "about:blank",
            "http://localhost:5173/",
            "http://a.localhost:5173/",
            "http://shop.test/",
            "http://127.0.0.1:80/",
            "http://[::1]/",
            "http://192.168.1.5/",
            "http://10.0.0.2/",
            "http://nas/",
            "http://nas.local/",
        ] {
            assert_eq!(ads.is_on(page), None, "{page}");
            assert!(!ads.blocks(ad, page, page, "script"), "{page}");
            assert_eq!(ads.style(page, page), None, "{page}");
        }
    }

    #[test]
    fn a_site_shows_its_ads_while_the_owner_has_blocking_off_there() {
        let (folder, ads) = ads("||ads.example^\n##.ad");
        let ad = "https://ads.example/a.js";
        ads.set(NEWS, false).unwrap();
        let again = Ads::new(folder.path());
        assert_eq!(again.is_on("http://shop.example.com/"), Some(false));
        assert_eq!(again.is_on("https://other.example/"), Some(true));
        assert!(!ads.blocks(ad, NEWS, "https://frame.example/", "script"));
        assert_eq!(ads.style(NEWS, NEWS), None);
        ads.set(NEWS, true).unwrap();
        assert!(ads.blocks(ad, NEWS, NEWS, "script"));
        assert_eq!(Ads::new(folder.path()).is_on(NEWS), Some(true));
    }

    #[test]
    fn a_rule_goes_by_the_document_that_asks() {
        let (_folder, ads) = ads("||video.example^$third-party");
        let player = "https://video.example/player";
        assert!(ads.blocks(player, NEWS, NEWS, "subdocument"));
        assert!(!ads.blocks("https://video.example/a.js", NEWS, player, "script"));
    }

    #[test]
    fn a_site_can_have_rules_and_exceptions_of_its_own() {
        let list = "##.ad\n##.promo\n##.gone > b\n##[title=\"ad\"]\n###top\n#@#.gone > b\n#@#[title=\"ad\"]\nexample.com#@#.promo\nexample.com##.own\nother.example##.others";
        let (_folder, ads) = ads(list);
        let style = ads.style(NEWS, NEWS).unwrap();
        let hides = |selector: &str| style.contains(&format!("{selector}{{display"));
        assert!(hides(".ad") && hides("#top") && hides(".own"), "{style}");
        assert!(
            !hides(".promo")
                && !hides(".gone > b")
                && !hides("[title")
                && !hides("ad\"]")
                && !hides(".others"),
            "{style}"
        );
        let in_frame = ads.style("https://other.example/", NEWS).unwrap();
        assert_eq!(in_frame, ".others{display:none!important}\n");
    }

    #[test]
    fn a_rule_that_counts_on_a_copy_does_not_overrule_an_exception() {
        let list = "||player.example/ads.js\n@@||player.example/ads.js$domain=example.com\n\
                    ||player.example/ads.js$script,redirect=noop.js,domain=example.com,important\n\
                    ||example.com/images/$image,redirect-rule=1x1.gif,important";
        let (_folder, ads) = ads(list);
        let player = "https://player.example/ads.js";
        let other = "https://other.example/";
        assert!(ads.blocks(player, other, other, "script"));
        assert!(!ads.blocks(player, NEWS, NEWS, "script"));
        let picture = "https://www.example.com/images/a.jpg";
        assert!(!ads.blocks(picture, NEWS, NEWS, "image"));
    }

    #[test]
    fn a_script_is_only_one_that_feresa_ships() {
        let list = "example.com##+js(set, a.b, true)\nexample.com##+js(trusted-set, c, '{\"value\": 1}')\n\
                    other.example##+js(set, d, 1)\nyoutube.com##+js(set, e, 1)";
        let (_folder, ads) = ads(list);
        let script = ads.script(NEWS, NEWS).unwrap();
        assert!(script.contains("function setConstant("));
        assert!(
            script.contains("setConstant(\"a.b\", \"true\")"),
            "{script}"
        );
        assert!(!script.contains("\"c\"") && !script.contains("\"d\""));
        let youtube = "https://www.youtube.com/watch";
        for page in [youtube, "https://none.example/", "http://localhost/"] {
            assert_eq!(ads.script(page, page), None, "{page}");
        }
        assert_eq!(ads.script(youtube, NEWS), None);
        assert_eq!(ads.script(NEWS, youtube), None);
        ads.set(NEWS, false).unwrap();
        assert_eq!(ads.script(NEWS, NEWS), None);
    }

    #[test]
    fn what_css_can_say_is_css_and_the_rest_is_for_the_page() {
        let list = "example.com##.a:style(margin: 0 !important)\nexample.com##.b:has-text(Sponsored):upward(2)\n\
                    example.com##.c:remove()";
        let (_folder, ads) = ads(list);
        let style = ads.style(NEWS, NEWS).unwrap();
        assert_eq!(style, ".a{margin: 0 !important}\n");
        let mut special = serde_json::to_value(ads.special(NEWS, NEWS)).unwrap();
        let all = special.as_array_mut().unwrap();
        all.sort_by_key(|one| one.to_string().len());
        assert_eq!(
            special,
            serde_json::json!([
                { "selector": [{ "type": "css-selector", "arg": ".c" }], "action": { "type": "remove" } },
                { "selector": [
                    { "type": "css-selector", "arg": ".b" },
                    { "type": "has-text", "arg": "Sponsored" },
                    { "type": "upward", "arg": "2" },
                ] },
            ])
        );
        let youtube = "https://www.youtube.com/";
        for page in ["http://localhost/", youtube] {
            assert!(ads.special(NEWS, page).is_empty(), "{page}");
        }
    }

    #[test]
    fn no_script_for_trusted_lists_is_shipped() {
        let scripts: Vec<Resource> = serde_json::from_str(&unpacked(SCRIPTS)).unwrap();
        assert!(scripts.len() > 100);
        for Resource { name, aliases, .. } in scripts {
            let is_trusted = |name: &String| name.starts_with("trusted-");
            assert!(
                !is_trusted(&name) && !aliases.iter().any(is_trusted),
                "{name}"
            );
        }
    }

    #[test]
    fn the_shipped_lists_find_the_shipped_scripts() {
        let folder = tempfile::tempdir().unwrap();
        let ads = Ads::new(folder.path());
        ads.load();
        let mail = "https://www.dailymail.com/home/index.html";
        let script = ads.script(mail, mail).unwrap();
        assert!(script.contains("HTMLIFrameElement"), "{script}");
    }

    #[test]
    fn only_the_lines_for_this_browser_count() {
        let text = "a\n!#if env_firefox\nb\n!#if env_chromium\nc\n!#endif\n!#else\nd\n!#endif\n\
                    !#if !env_mobile && env_chromium\ne\n!#endif\n!#if env_safari || ext_ublock\nf\n!#endif\n\
                    g";
        assert_eq!(for_feresa(text), "a\nd\ne\nf\ng\n");
    }

    #[test]
    fn a_page_in_place_of_a_list_or_half_of_one_is_not_kept() {
        let folder = tempfile::tempdir().unwrap();
        let ads = Ads::new(folder.path());
        assert_eq!(ads.due().len(), LISTS.len());
        let whole = LISTS[0].shipped();
        let half = &whole[..whole.floor_char_boundary(whole.len() / 3)];
        assert!(!ads.keep("easylist", "<html>Sign in</html>").unwrap());
        assert!(!ads.keep("easylist", half).unwrap());
        assert_eq!(ads.due().len(), LISTS.len());
        assert!(ads.keep("easylist", &whole).unwrap());
        assert!(ads.due().iter().all(|list| list.name != "easylist"));
    }
}
