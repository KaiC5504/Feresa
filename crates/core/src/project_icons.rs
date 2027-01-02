//! Each project's own app icon, looked up in its folder, for the window and phones to show. The
//! database keeps them, so a core that has just started knows them at once.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::prelude::{BASE64_STANDARD as BASE64, Engine as _};
use feresa_protocol::{OnProjectChanged, Project, ProjectId};
use ignore::WalkBuilder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, watch};
use tokio::time::MissedTickBehavior;

use crate::Core;
use crate::store::projects::{self, Icon};

/// The largest it is drawn is 46 points, on a screen with 3 pixels to each.
const SIDE: u32 = 144;
/// The window draws it at 16 points.
const SMALL_SIDE: u32 = 64;
const LEAST_SIDE: u32 = 48;
const MOST_SIDE: u32 = 4096;
const MOST_BYTES: u64 = 8 << 20;
const MOST_MEMORY: u64 = 128 << 20;
const MOST_ENTRIES: usize = 40_000;
const DEEPEST: usize = 9;
/// Pictures looked at before a project counts as having none.
const MOST_TRIES: usize = 12;
/// An icon may change while the core runs.
const AGAIN: Duration = Duration::from_hours(6);
/// Code of others, whose icons are not the project's.
const OTHERS: [&str; 9] = [
    "build",
    "dist",
    "fixtures",
    "node_modules",
    "pods",
    "target",
    "testdata",
    "third_party",
    "vendor",
];

/// The id of each project's icon.
pub(crate) type Known = HashMap<ProjectId, String>;

#[derive(Default)]
pub(crate) struct Icons {
    /// Told after the database, with all that it then has.
    changed: watch::Sender<Known>,
    look: Notify,
}

impl Icons {
    pub fn changes(&self) -> watch::Receiver<Known> {
        self.changed.subscribe()
    }

    /// There may be a new project.
    pub fn look_again(&self) {
        self.look.notify_one();
    }
}

pub(crate) async fn keep(core: Arc<Core>) {
    let mut seen = HashSet::new();
    let mut all_again = tokio::time::interval(AGAIN);
    all_again.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = all_again.tick() => seen.clear(),
            () = core.icons.look.notified() => {}
        }
        look(&core, &mut seen).await;
    }
}

/// Looks in the folders of the projects not `seen` yet.
async fn look(core: &Arc<Core>, seen: &mut HashSet<ProjectId>) {
    let read = |db: &mut Connection| Ok((projects::list(db)?, projects::icons(db)?));
    let (projects, known) = match core.store.call(read).await {
        Ok(read) => read,
        Err(err) => {
            return tracing::error!("reading the projects to look for their icons failed: {err:#}");
        }
    };
    for project in projects {
        if project.chats || !seen.insert(project.id.clone()) {
            continue;
        }
        let (folder, before) = (
            PathBuf::from(&project.path),
            known.get(&project.id).cloned(),
        );
        let look = tokio::task::spawn_blocking(move || {
            // One that cannot be reached now, as on a drive that is away, keeps its icon.
            if !folder.is_dir() {
                return None;
            }
            let found = find(&folder).map(|picture| (id_of(&picture), picture));
            if found.as_ref().map(|(id, _)| id) == before.as_ref() {
                return None;
            }
            Some(found.and_then(|(id, picture)| {
                let small = small(&picture)?;
                Some(Icon { id, picture, small })
            }))
        });
        if let Ok(Some(icon)) = look.await
            && let Err(err) = keep_icon(core, project, icon).await
        {
            tracing::error!("keeping a project's icon failed: {err:#}");
        }
    }
}

async fn keep_icon(core: &Arc<Core>, project: Project, icon: Option<Icon>) -> anyhow::Result<()> {
    let of = core.clone();
    core.commit(move |db, out| {
        if let Some(project) = projects::set_icon(db, &project.id, icon.as_ref())? {
            out.broadcast::<OnProjectChanged>(&project);
        }
        of.icons.changed.send_replace(projects::icons(db)?);
        Ok(())
    })
    .await
}

fn small(picture: &[u8]) -> Option<String> {
    let picture = image::load_from_memory(picture).ok()?;
    let small = picture.resize_exact(SMALL_SIDE, SMALL_SIDE, FilterType::Lanczos3);
    let mut png = Cursor::new(Vec::new());
    small.write_to(&mut png, ImageFormat::Png).ok()?;
    let data = BASE64.encode(png.into_inner());
    Some(format!("data:image/png;base64,{data}"))
}

fn id_of(picture: &[u8]) -> String {
    let digest = Sha256::digest(picture);
    digest.iter().take(8).fold(String::new(), |mut id, byte| {
        let _ = write!(id, "{byte:02x}");
        id
    })
}

/// The project's icon as a square PNG.
fn find(folder: &Path) -> Option<Vec<u8>> {
    let walker = WalkBuilder::new(folder)
        .require_git(false)
        .max_depth(Some(DEEPEST))
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let is_folder = entry.file_type().is_some_and(|kind| kind.is_dir());
            entry.depth() == 0 || !(is_folder && OTHERS.contains(&name.as_str()))
        })
        .build();
    let mut found: Vec<_> = walker
        .take(MOST_ENTRIES)
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let inside = entry.path().strip_prefix(folder).ok()?;
            let kind = kind(inside)?;
            let bytes = entry.metadata().ok()?.len();
            // Of one icon in many sizes, the largest.
            let order = (kind, entry.depth(), std::cmp::Reverse(bytes));
            (bytes <= MOST_BYTES).then(|| (order, entry.into_path()))
        })
        .collect();
    found.sort();
    let mut tries = found.into_iter().take(MOST_TRIES);
    tries.find_map(|(_, path)| drawn(&path))
}

/// How surely a file is the app's icon, by its path; the lowest is the surest.
fn kind(path: &Path) -> Option<u8> {
    let lower = |part: &std::ffi::OsStr| part.to_string_lossy().to_lowercase();
    let extension = lower(path.extension()?);
    if !["png", "webp", "jpg", "jpeg", "ico"].contains(&extension.as_str()) {
        return None;
    }
    let stem = lower(path.file_stem()?);
    let set = path.parent()?.file_name().map(lower).unwrap_or_default();
    if let Some(set) = set.strip_suffix(".appiconset") {
        let other_look = stem.contains("dark") || stem.contains("tinted");
        return Some(u8::from(set != "appicon") + 2 * u8::from(other_look));
    }
    // "icon-512", "icon_256x256" and "icon@2x" are one icon in other sizes.
    let name = stem.trim_end_matches(|c: char| c.is_ascii_digit() || "x@-_".contains(c));
    match name {
        "ic_launcher" => Some(4),
        "app_icon" | "app-icon" | "appicon" | "apple-touch-icon" => Some(5),
        "icon" | "logo" => Some(6),
        "favicon" | "android-chrome" => Some(7),
        _ => None,
    }
}

fn drawn(path: &Path) -> Option<Vec<u8>> {
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MOST_SIDE);
    limits.max_image_height = Some(MOST_SIDE);
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    let (short, long) = {
        let (width, height) = (picture.width(), picture.height());
        (width.min(height), width.max(height))
    };
    // A wide one is a banner or a name, not an icon.
    if short < LEAST_SIDE || long * 4 > short * 5 {
        return None;
    }
    let small = picture.resize_to_fill(SIDE, SIDE, FilterType::Lanczos3);
    let mut png = Vec::new();
    DynamicImage::from(on_a_ground(&small.to_rgba8()))
        .to_rgb8()
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .ok()?;
    Some(png)
}

/// Fills what shows through: with white behind a dark drawing, else with the grey of a card.
fn on_a_ground(picture: &RgbaImage) -> RgbaImage {
    let solid = picture.pixels().filter(|pixel| pixel[3] > 127);
    let (count, light) = solid.fold((0_u64, 0_u64), |(count, light), pixel| {
        let sum: u64 = pixel.0[..3].iter().map(|part| u64::from(*part)).sum();
        (count + 1, light + sum / 3)
    });
    let ground = if count > 0 && light / count < 90 {
        255
    } else {
        42
    };
    let mut out = RgbaImage::from_pixel(
        picture.width(),
        picture.height(),
        Rgba([ground, ground, ground, 255]),
    );
    image::imageops::overlay(&mut out, picture, 0, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(folder: &Path, path: &str, (width, height): (u32, u32), color: [u8; 4]) {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        RgbaImage::from_pixel(width, height, Rgba(color))
            .save(path)
            .unwrap();
    }

    /// The color in the middle of the icon found.
    fn found(folder: &Path) -> Option<[u8; 3]> {
        let picture = image::load_from_memory(&find(folder)?).unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (SIDE, SIDE));
        Some(picture.get_pixel(SIDE / 2, SIDE / 2).0)
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const SET: &str = "ios/App/Assets.xcassets/AppIcon.appiconset";

    #[test]
    fn the_surest_picture_is_the_icon() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        assert_eq!(found(folder), None);
        put(folder, "screenshot.png", (300, 300), BLUE);
        put(folder, "node_modules/it/icon.png", (300, 300), BLUE);
        put(folder, "logo.png", (400, 100), BLUE);
        put(folder, "web/favicon-16x16.png", (16, 16), BLUE);
        assert_eq!(found(folder), None, "none of these is the app's icon");
        put(folder, "public/favicon.png", (64, 64), BLUE);
        assert_eq!(found(folder), Some([0, 0, 255]));
        put(folder, "game/icons/icon-512.png", (512, 512), GREEN);
        assert_eq!(found(folder), Some([0, 255, 0]));
        put(folder, &format!("{SET}/icon-dark.png"), (1024, 1024), BLUE);
        put(folder, &format!("{SET}/icon.png"), (200, 200), RED);
        assert_eq!(found(folder), Some([255, 0, 0]));
        std::fs::write(folder.join(format!("{SET}/icon.png")), "broken").unwrap();
        assert_eq!(found(folder), Some([0, 0, 255]), "the next best");
    }

    #[test]
    fn a_dark_drawing_gets_a_white_ground() {
        let dir = tempfile::tempdir().unwrap();
        for (ink, ground) in [(0, 255), (240, 42)] {
            let mut picture = RgbaImage::new(SIDE, SIDE);
            for x in 0..20 {
                picture.put_pixel(x, 0, Rgba([ink, ink, ink, 255]));
            }
            picture.save(dir.path().join("icon.png")).unwrap();
            assert_eq!(found(dir.path()), Some([ground; 3]));
        }
    }
}
