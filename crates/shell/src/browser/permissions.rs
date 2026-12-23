//! What the owner decided for each site, for a browser that does not keep it itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde_json::Value;

use super::asks::{Permission, SitePermission, site};

type BySite = BTreeMap<String, BTreeMap<Permission, bool>>;

/// What Chromium calls them in its `Preferences`.
const CHROMIUMS: [(&str, Permission); 6] = [
    ("media_stream_camera", Permission::Camera),
    ("media_stream_mic", Permission::Microphone),
    ("geolocation", Permission::Location),
    ("geolocation_with_options", Permission::Location),
    ("notifications", Permission::Notifications),
    ("clipboard", Permission::Clipboard),
];

pub struct Decided {
    file: PathBuf,
    by_site: BySite,
}

impl Decided {
    /// `folder` holds the browser's data. Without a file of its own there, the decisions are those
    /// WebView2 kept.
    pub fn read(folder: &Path) -> Self {
        let file = folder.join("permissions.json");
        let own = fs::read(&file);
        let by_site = match own {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_default(),
            Err(_) => {
                let kept = fs::read(folder.join("EBWebView/Default/Preferences"));
                let kept = kept
                    .ok()
                    .and_then(|text| serde_json::from_slice(&text).ok());
                kept.map(|kept| chromiums(&kept)).unwrap_or_default()
            }
        };
        Self { file, by_site }
    }

    pub fn of(&self, site: &str) -> Vec<SitePermission> {
        let all = self.by_site.get(site).into_iter().flatten();
        all.map(|(permission, allowed)| SitePermission {
            permission: *permission,
            allowed: *allowed,
        })
        .collect()
    }

    pub fn is_allowed(&self, site: &str, permission: Permission) -> Option<bool> {
        self.by_site.get(site)?.get(&permission).copied()
    }

    /// `None` lets the site ask again. It holds also when it could not be written.
    pub fn set(
        &mut self,
        site: &str,
        permission: Permission,
        allowed: Option<bool>,
    ) -> io::Result<()> {
        let its = self.by_site.entry(site.into()).or_default();
        match allowed {
            Some(allowed) => its.insert(permission, allowed),
            None => its.remove(&permission),
        };
        self.by_site.retain(|_, its| !its.is_empty());
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        super::zoom::write(&self.file, &serde_json::to_vec(&self.by_site)?)
    }
}

fn chromiums(preferences: &Value) -> BySite {
    let all = &preferences["profile"]["content_settings"]["exceptions"];
    let mut by_site = BySite::new();
    for (name, permission) in CHROMIUMS {
        for (pattern, kept) in all[name].as_object().into_iter().flatten() {
            // `https://a.example:443,*`: who asks, and inside of whom.
            let site = pattern.split(',').next().and_then(site);
            let setting = &kept["setting"];
            let setting = setting.as_u64().or_else(|| setting["precise"].as_u64());
            let allowed = match setting {
                Some(1) => true,
                Some(2) => false,
                _ => continue,
            };
            if let Some(site) = site.filter(|site| site.starts_with("http")) {
                by_site.entry(site).or_default().insert(permission, allowed);
            }
        }
    }
    by_site
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "https://a.example";

    #[test]
    fn a_decision_outlives_the_window_and_can_be_taken_back() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("browser");
        let mut decided = Decided::read(&folder);
        decided.set(A, Permission::Camera, Some(true)).unwrap();
        decided.set(A, Permission::Location, Some(false)).unwrap();
        let mut again = Decided::read(&folder);
        assert_eq!(again.is_allowed(A, Permission::Camera), Some(true));
        assert_eq!(again.is_allowed(A, Permission::Location), Some(false));
        assert_eq!(again.is_allowed(A, Permission::Clipboard), None);
        assert_eq!(again.of(A).len(), 2);
        again.set(A, Permission::Camera, None).unwrap();
        again.set(A, Permission::Location, None).unwrap();
        assert_eq!(Decided::read(&folder).of(A), []);
    }

    #[test]
    fn what_webview2_kept_is_taken_over_once() {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().join("EBWebView/Default");
        fs::create_dir_all(&profile).unwrap();
        let kept = r#"{"profile":{"content_settings":{"exceptions":{
            "notifications":{"https://a.example:443,*":{"setting":1},"file:///*,*":{"setting":1}},
            "media_stream_mic":{"http://b.example:8080,*":{"setting":2}},
            "geolocation":{"https://a.example:443,https://a.example:443":{"setting":0}}}}}}"#;
        fs::write(profile.join("Preferences"), kept).unwrap();
        let mut decided = Decided::read(folder.path());
        assert_eq!(decided.is_allowed(A, Permission::Notifications), Some(true));
        assert_eq!(decided.is_allowed(A, Permission::Location), None);
        let b = "http://b.example:8080";
        assert_eq!(decided.is_allowed(b, Permission::Microphone), Some(false));
        assert_eq!(decided.by_site.len(), 2);
        decided.set(A, Permission::Notifications, None).unwrap();
        assert_eq!(Decided::read(folder.path()).of(A), []);
    }
}
