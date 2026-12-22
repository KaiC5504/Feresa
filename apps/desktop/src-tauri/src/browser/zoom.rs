//! Each site's zoom. WebView2 forgets what the owner set at the page's next load.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use tauri::Url;

/// The steps WebView2's own keys take.
const STEPS: [f64; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

#[derive(Default)]
pub struct Zooms {
    by_site: HashMap<String, f64>,
    changed: bool,
}

impl Zooms {
    pub fn read(path: &Path) -> HashMap<String, f64> {
        let read = fs::read(path).ok();
        read.and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub fn fill(&mut self, by_site: HashMap<String, f64>) {
        if !self.changed {
            self.by_site = by_site;
        }
    }

    pub fn of(&self, address: &str) -> f64 {
        self.by_site.get(&site(address)).copied().unwrap_or(1.0)
    }

    pub fn set(&mut self, address: &str, zoom: f64) {
        self.changed = true;
        if is_same(zoom, 1.0) {
            self.by_site.remove(&site(address));
        } else {
            self.by_site.insert(site(address), zoom);
        }
    }

    /// What to write, once after each change.
    pub fn take_changes(&mut self) -> Option<Vec<u8>> {
        std::mem::take(&mut self.changed)
            .then(|| serde_json::to_vec(&self.by_site).ok())
            .flatten()
    }
}

pub fn write(path: &Path, text: &[u8]) -> io::Result<()> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(temp, path)
}

/// Empty for local files. Sites whose address the parser refuses share a name no host can have.
pub fn site(address: &str) -> String {
    match Url::parse(address) {
        Ok(url) => url.host_str().unwrap_or_default().into(),
        Err(_) if address.is_empty() => String::new(),
        Err(_) => "?".into(),
    }
}

pub fn is_same(one: f64, other: f64) -> bool {
    (one - other).abs() < 0.001
}

pub fn step(from: f64, larger: bool) -> f64 {
    let next = if larger {
        STEPS.iter().find(|step| **step > from + 0.001)
    } else {
        STEPS.iter().rev().find(|step| **step < from - 0.001)
    };
    next.copied().unwrap_or(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_goes_to_the_next_size_and_stops_at_the_ends() {
        assert_eq!((step(1.0, true), step(1.0, false)), (1.1, 0.9));
        assert_eq!((step(1.2, true), step(1.2, false)), (1.25, 1.1));
        assert_eq!((step(5.0, true), step(0.25, false)), (5.0, 0.25));
    }

    #[test]
    fn a_site_keeps_its_zoom_and_100_percent_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zoom.json");
        let mut zooms = Zooms::default();
        assert_eq!(zooms.take_changes(), None);
        zooms.set("https://a.com/one", 1.5);
        zooms.set("https://b.com/", 2.0);
        zooms.set("https://b.com/", 1.0);
        zooms.set("file:///D:/a.html", 1.25);
        write(&path, &zooms.take_changes().unwrap()).unwrap();
        assert_eq!(zooms.take_changes(), None);

        let mut again = Zooms::default();
        again.fill(Zooms::read(&path));
        assert_eq!(again.by_site.len(), 2);
        assert_eq!(again.of("https://a.com/two"), 1.5);
        assert_eq!(again.of("https://www.a.com/"), 1.0);
        assert_eq!(again.of("file:///C:/b.html"), 1.25);
        assert_eq!(again.of("http://xn--a.example/"), 1.0);
        assert!(Zooms::read(&dir.path().join("gone.json")).is_empty());
    }
}
