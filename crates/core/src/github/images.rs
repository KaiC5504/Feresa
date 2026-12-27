//! Images in GitHub's HTML and in Markdown files, fetched by the core because the window loads nothing
//! from the web.

use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_protocol::{ImageInput, RpcError};
use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use ureq::Agent;
use ureq::http::Uri;
use ureq::http::header::LOCATION;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::router::{bad_request, blocking, unavailable};

const MAX_BYTES: u64 = 10 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(30);
const NOT_GITHUB: &str = "Feresa loads images only from GitHub.";
const NOT_HTTPS: &str = "Feresa loads images only from https addresses.";

const CACHE_CAP: u64 = 200 * 1024 * 1024;
/// GitHub signs these URLs with a `jwt` that changes on every API fetch and lasts five minutes.
const SIGNED_HOST: &str = "private-user-images.githubusercontent.com";

/// The page copy's longest side: the column is under 900 CSS pixels, so it stays sharp at 175 %.
const PAGE_SIDE: u32 = 1600;
/// A smaller image than this goes to the page as it is.
const PAGE_BYTES: usize = 512 * 1024;
const PAGE_QUALITY: u8 = 85;

/// Fetches images from `github.com` and `*.githubusercontent.com` over one shared connection pool,
/// and keeps them on disk so a page opened again, or after a restart, shows them at once.
#[derive(Clone)]
pub struct Images {
    agent: Agent,
    cache: DiskCache,
}

impl Images {
    pub fn new(cache_dir: PathBuf) -> Self {
        Images {
            agent: agent(),
            cache: DiskCache::new(cache_dir, CACHE_CAP),
        }
    }

    /// A copy sized for the page, or with `full` the file as GitHub has it. Redirects are followed
    /// only within GitHub's hosts.
    pub async fn get(&self, url: &str, full: bool) -> Result<ImageInput, RpcError> {
        let uri = on_github(url)?;
        let images = self.clone();
        blocking(move || {
            let key = cache_key(&uri);
            let bytes = images
                .cache
                .get(&key, full, || fetch(&images.agent, uri, on_github))?;
            Ok(encode(bytes))
        })
        .await?
    }

    /// A copy sized for the page, from any site. It is not kept: a badge changes at the same address.
    pub async fn from_web(&self, url: &str) -> Result<ImageInput, RpcError> {
        let uri = on_https(url)?;
        let agent = self.agent.clone();
        blocking(move || {
            let bytes = fetch(&agent, uri, on_https)?;
            Ok(encode(page_copy(&bytes).unwrap_or(bytes)))
        })
        .await?
    }
}

fn on_github(url: &str) -> Result<Uri, RpcError> {
    let uri = on_https(url).map_err(|_| bad_request(NOT_GITHUB))?;
    let host = uri.host().map(str::to_ascii_lowercase).unwrap_or_default();
    if host == "github.com" || host.ends_with(".githubusercontent.com") {
        Ok(uri)
    } else {
        Err(bad_request(NOT_GITHUB))
    }
}

/// A file may come from anybody, and its addresses must not reach what runs on this computer or its
/// network: nothing there answers with a public certificate, so no request gets as far as being sent.
fn on_https(url: &str) -> Result<Uri, RpcError> {
    let uri: Uri = url.parse().map_err(|_| bad_request(NOT_HTTPS))?;
    let allowed = uri.scheme_str() == Some("https")
        && uri.port_u16().is_none_or(|port| port == 443)
        && !uri
            .authority()
            .is_some_and(|authority| authority.as_str().contains('@'));
    if allowed {
        Ok(uri)
    } else {
        Err(bad_request(NOT_HTTPS))
    }
}

/// What the cache knows an image by. A signed attachment is the same file whatever its `jwt`.
fn cache_key(uri: &Uri) -> String {
    let host = uri.host().map(str::to_ascii_lowercase).unwrap_or_default();
    if host == SIGNED_HOST {
        format!("{host}{}", uri.path())
    } else {
        let rest = uri.path_and_query().map_or("/", |path| path.as_str());
        format!("{host}{rest}")
    }
}

// ring is deprecated only for lacking post-quantum key exchange, which fetching public files
// does not need; the other provider needs build tools the project does not ask for.
#[allow(deprecated)]
pub(crate) fn tls() -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build()
}

fn agent() -> Agent {
    Agent::config_builder()
        .tls_config(tls())
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .user_agent("Feresa")
        .build()
        .new_agent()
}

/// `allowed` is asked about each address the image moved to.
fn fetch(
    agent: &Agent,
    mut uri: Uri,
    allowed: fn(&str) -> Result<Uri, RpcError>,
) -> Result<Vec<u8>, RpcError> {
    let failed = |err: ureq::Error| unavailable(format!("The image could not be fetched: {err}"));
    for _ in 0..=MAX_REDIRECTS {
        let mut response = agent.get(&uri).call().map_err(failed)?;
        let status = response.status();
        if status.is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|location| location.to_str().ok())
                .ok_or_else(|| unavailable("The image moved without saying where."))?;
            uri = allowed(&resolve(&uri, location))?;
            continue;
        }
        if !status.is_success() {
            return Err(unavailable(format!(
                "The site answered {status} for the image."
            )));
        }
        let declared = response.body().content_length();
        return read_image(declared, response.body_mut().as_reader());
    }
    Err(unavailable("The image moved too many times."))
}

/// A `Location` may leave out the scheme and host.
fn resolve(from: &Uri, location: &str) -> String {
    if location.starts_with('/') && !location.starts_with("//") {
        let authority = from.authority().map(|a| a.as_str()).unwrap_or_default();
        format!("https://{authority}{location}")
    } else {
        location.to_owned()
    }
}

fn read_image(declared: Option<u64>, body: impl Read) -> Result<Vec<u8>, RpcError> {
    let too_big = || bad_request("That image is larger than 10 MB.");
    if declared.is_some_and(|length| length > MAX_BYTES) {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    body.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| unavailable(format!("The image could not be fetched: {err}")))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_big());
    }
    media_type(&bytes).ok_or_else(|| bad_request("That file is not an image."))?;
    Ok(bytes)
}

fn encode(bytes: Vec<u8>) -> ImageInput {
    ImageInput {
        // Only images reach the cache, so the fallback is never used.
        media_type: media_type(&bytes).unwrap_or("image/png").to_owned(),
        data_base64: BASE64.encode(bytes),
    }
}

/// From the bytes, not from what the server says.
fn media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && matches!(&bytes[8..12], b"avif" | b"avis")
    {
        Some("image/avif")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if is_svg(bytes) {
        Some("image/svg+xml")
    } else {
        None
    }
}

/// Badges and diagrams in READMEs and issues are often SVG; shown as an image, it runs nothing.
fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let head = String::from_utf8_lossy(head);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg"))
}

/// A smaller copy for the page, or `None` when the image goes as it is: already small, moving, or
/// not a still PNG, JPEG or WebP.
fn page_copy(bytes: &[u8]) -> Option<Vec<u8>> {
    let format = match media_type(bytes)? {
        "image/png" if !moving_png(bytes) => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/webp" if !moving_webp(bytes) => ImageFormat::WebP,
        _ => return None,
    };
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    if width.max(height) <= PAGE_SIDE && bytes.len() <= PAGE_BYTES {
        return None;
    }
    // The browser turns a phone photo upright from its EXIF; the copy carries no EXIF.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    if image.width().max(image.height()) > PAGE_SIDE {
        image = image.thumbnail(PAGE_SIDE, PAGE_SIDE);
    }
    let mut out = Vec::new();
    if see_through(&image) {
        image
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .ok()?;
    } else {
        JpegEncoder::new_with_quality(&mut out, PAGE_QUALITY)
            .encode_image(&image.to_rgb8())
            .ok()?;
    }
    (out.len() < bytes.len()).then_some(out)
}

/// Screenshots are often RGBA with every pixel opaque; only real transparency keeps PNG.
fn see_through(image: &DynamicImage) -> bool {
    image.color().has_alpha() && image.to_rgba8().pixels().any(|pixel| pixel.0[3] < u8::MAX)
}

/// An APNG names its animation (`acTL`) before its first frame's data.
fn moving_png(bytes: &[u8]) -> bool {
    let mut at = 8;
    while let Some(head) = bytes.get(at..at + 8) {
        match &head[4..8] {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => {}
        }
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        at = at.saturating_add(12).saturating_add(length);
    }
    false
}

fn moving_webp(bytes: &[u8]) -> bool {
    const ANIMATION: u8 = 0x02;
    bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_some_and(|flags| flags & ANIMATION != 0)
}

/// Each image as `<hash>.full`, the file as GitHub has it, and `<hash>.page` when the page gets a
/// smaller copy. The least recently used files go once the folder is over its cap.
#[derive(Clone)]
struct DiskCache {
    dir: PathBuf,
    cap: u64,
    evicting: Arc<Mutex<()>>,
}

impl DiskCache {
    fn new(dir: PathBuf, cap: u64) -> Self {
        DiskCache {
            dir,
            cap,
            evicting: Arc::default(),
        }
    }

    fn get(
        &self,
        key: &str,
        full: bool,
        download: impl FnOnce() -> Result<Vec<u8>, RpcError>,
    ) -> Result<Vec<u8>, RpcError> {
        let name = file_name(key);
        if !full && let Some(page) = self.read(&name, "page") {
            return Ok(page);
        }
        let original = match self.read(&name, "full") {
            Some(original) => original,
            None => {
                let original = download()?;
                self.write(&name, "full", &original);
                original
            }
        };
        if full {
            return Ok(original);
        }
        Ok(match page_copy(&original) {
            Some(page) => {
                self.write(&name, "page", &page);
                page
            }
            None => original,
        })
    }

    fn read(&self, name: &str, kind: &str) -> Option<Vec<u8>> {
        let path = self.dir.join(format!("{name}.{kind}"));
        let bytes = fs::read(&path).ok()?;
        touch(&path);
        Some(bytes)
    }

    /// The cache only saves time, so a file it cannot write is left out.
    fn write(&self, name: &str, kind: &str, bytes: &[u8]) {
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let path = self.dir.join(format!("{name}.{kind}"));
        // Written aside and moved in, so a reader never sees half a file.
        let temp = self
            .dir
            .join(format!("{name}.{kind}.{}.tmp", uuid::Uuid::now_v7()));
        if fs::write(&temp, bytes).is_err() || fs::rename(&temp, &path).is_err() {
            let _ = fs::remove_file(&temp);
            return;
        }
        touch(&path);
        let _held = self
            .evicting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evict(&self.dir, self.cap);
    }
}

/// Marks a file as just used: Windows does not keep reading times by default.
fn touch(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Removes the least recently used files until the folder holds at most `cap` bytes.
fn evict(dir: &Path, cap: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            let used = meta.modified().ok()?;
            meta.is_file().then(|| (used, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= cap {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// FNV-1a: the same name for a key on every build, which `DefaultHasher` does not promise.
fn file_name(key: &str) -> String {
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use image::{GenericImageView, Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;

    fn png(len: usize) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(len, 0);
        bytes
    }

    /// Noise, so the PNG is too big to go to the page as it is.
    fn photo(width: u32, height: u32) -> DynamicImage {
        let mut seed = 1u32;
        DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [r, g, b, _] = seed.to_le_bytes();
            Rgb([r, g, b])
        }))
    }

    fn encoded(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        image.write_to(&mut Cursor::new(&mut out), format).unwrap();
        out
    }

    fn decoded(bytes: &[u8]) -> DynamicImage {
        image::load_from_memory(bytes).unwrap()
    }

    #[test]
    fn image_over_10_mb_is_refused() {
        let limit = MAX_BYTES as usize;
        assert_eq!(read_image(None, &png(limit)[..]).unwrap().len(), limit);

        for (declared, bytes) in [(None, png(limit + 1)), (Some(MAX_BYTES + 1), png(16))] {
            let err = read_image(declared, &bytes[..]).unwrap_err();
            assert_eq!(err.message, "That image is larger than 10 MB.");
        }
    }

    #[test]
    fn the_media_type_comes_from_the_bytes() {
        assert_eq!(media_type(&png(16)), Some("image/png"));
        assert_eq!(media_type(b"\xFF\xD8\xFF\xE0rest"), Some("image/jpeg"));
        assert_eq!(media_type(b"GIF89a...."), Some("image/gif"));
        assert_eq!(media_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(
            media_type(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            Some("image/svg+xml")
        );
        assert_eq!(media_type(b"<html><script>alert(1)</script>"), None);
        let err = read_image(None, &b"<html></html>"[..]).unwrap_err();
        assert_eq!(err.message, "That file is not an image.");
        assert_eq!(encode(png(16)).media_type, "image/png");
    }

    #[test]
    fn only_github_hosts_are_fetched() {
        for url in [
            "https://github.com/user-attachments/assets/1",
            "https://private-user-images.githubusercontent.com/1/2.png?jwt=x",
            "https://camo.githubusercontent.com/abc",
            "https://GitHub.com/a.png",
        ] {
            assert!(on_github(url).is_ok(), "{url}");
        }
        let from: Uri = "https://github.com/a".parse().unwrap();
        assert_eq!(resolve(&from, "/b.png"), "https://github.com/b.png");
        assert_eq!(
            resolve(&from, "https://example.com/b.png"),
            "https://example.com/b.png"
        );
        assert!(on_github(&resolve(&from, "//example.com/b.png")).is_err());
    }

    #[test]
    fn other_sites_are_fetched_only_over_https() {
        for url in [
            "https://img.shields.io/badge/a-b",
            "https://example.com:443/a.png",
        ] {
            assert!(on_https(url).is_ok(), "{url}");
        }
        for url in [
            "http://example.com/a.png",
            "https://example.com:8443/a.png",
            "https://user@example.com/a.png",
            "file:///C:/a.png",
            "/a.png",
            "//example.com/a.png",
        ] {
            assert!(on_https(url).is_err(), "{url}");
        }
    }

    #[test]
    fn a_signed_attachment_keeps_its_key_whatever_its_jwt() {
        let key = |url: &str| cache_key(&on_github(url).unwrap());
        let signed = "https://private-user-images.githubusercontent.com/1/2-a.png";
        assert_eq!(
            key(&format!("{signed}?jwt=one")),
            key(&format!("{signed}?jwt=two"))
        );
        assert_eq!(
            key(&format!("{signed}?jwt=one")),
            "private-user-images.githubusercontent.com/1/2-a.png"
        );
        // Elsewhere the query can name a different picture.
        assert_ne!(
            key("https://camo.githubusercontent.com/a?v=1"),
            key("https://camo.githubusercontent.com/a?v=2")
        );
        assert_eq!(key("https://GitHub.com/a.png"), "github.com/a.png");
        assert_ne!(file_name("a"), file_name("b"));
    }

    #[test]
    fn a_cached_image_is_not_fetched_again_even_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("images");
        let big = encoded(&photo(2400, 1200), ImageFormat::Png);
        let fetches = Cell::new(0);
        let download = || {
            fetches.set(fetches.get() + 1);
            Ok(big.clone())
        };

        let cache = DiskCache::new(folder.clone(), CACHE_CAP);
        let page = cache.get("k", false, download).unwrap();
        assert_ne!(page, big);
        assert_eq!(cache.get("k", false, download).unwrap(), page);
        assert_eq!(cache.get("k", true, download).unwrap(), big);
        assert_eq!(fetches.get(), 1);

        let restarted = DiskCache::new(folder.clone(), CACHE_CAP);
        assert_eq!(restarted.get("k", false, download).unwrap(), page);
        assert_eq!(restarted.get("k", true, download).unwrap(), big);
        assert_eq!(fetches.get(), 1);

        // Without its page copy, the page copy is made again from the full file.
        fs::remove_file(folder.join(format!("{}.page", file_name("k")))).unwrap();
        assert_eq!(restarted.get("k", false, download).unwrap(), page);
        assert_eq!(fetches.get(), 1);
    }

    #[test]
    fn a_failed_fetch_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_path_buf(), CACHE_CAP);
        let err = cache
            .get("k", false, || Err(unavailable("down")))
            .unwrap_err();
        assert_eq!(err.message, "down");
        assert_eq!(cache.get("k", false, || Ok(png(16))).unwrap(), png(16));
    }

    #[test]
    fn the_least_recently_used_images_go_past_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_path_buf(), 250);
        let path = |key: &str| dir.path().join(format!("{}.full", file_name(key)));
        let image = |n: u8| move || Ok([png(8), vec![n; 92]].concat());
        cache.get("one", true, image(1)).unwrap();
        cache.get("two", true, image(2)).unwrap();
        // "one" was used again after "two", so "two" is the oldest.
        let early = SystemTime::now() - Duration::from_secs(60);
        for (key, used) in [("two", early), ("one", early + Duration::from_secs(1))] {
            let file = fs::File::options().write(true).open(path(key)).unwrap();
            file.set_modified(used).unwrap();
        }
        cache.get("three", true, image(3)).unwrap();

        let left = ["one", "two", "three"].map(|key| path(key).exists());
        assert_eq!(left, [true, false, true]);
        let fetched = Cell::new(false);
        cache
            .get("two", true, || {
                fetched.set(true);
                image(2)()
            })
            .unwrap();
        assert!(fetched.get());
    }

    #[test]
    fn a_big_screenshot_goes_to_the_page_as_a_smaller_jpeg() {
        let original = encoded(&photo(1080, 2400), ImageFormat::Png);
        let page = page_copy(&original).unwrap();
        assert_eq!(media_type(&page), Some("image/jpeg"));
        assert_eq!(decoded(&page).dimensions(), (720, 1600));
        assert!(page.len() < original.len());
    }

    #[test]
    fn a_see_through_image_stays_png() {
        let mut image = RgbaImage::from_pixel(2000, 1000, Rgba([200, 30, 30, 255]));
        image.put_pixel(5, 5, Rgba([0, 0, 0, 0]));
        let original = encoded(&DynamicImage::ImageRgba8(image), ImageFormat::Png);
        let page = page_copy(&original).unwrap();
        assert_eq!(media_type(&page), Some("image/png"));
        assert_eq!(decoded(&page).dimensions(), (1600, 800));

        // Opaque RGBA, as most screenshots are, becomes JPEG.
        let opaque = DynamicImage::ImageRgba8(photo(1800, 900).to_rgba8());
        let original = encoded(&opaque, ImageFormat::Png);
        assert_eq!(
            media_type(&page_copy(&original).unwrap()),
            Some("image/jpeg")
        );
    }

    #[test]
    fn small_moving_and_vector_images_go_as_they_are() {
        assert_eq!(
            page_copy(&encoded(&photo(300, 200), ImageFormat::Png)),
            None
        );
        assert_eq!(
            page_copy(&encoded(&photo(1800, 40), ImageFormat::Gif)),
            None
        );
        assert_eq!(
            page_copy(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            None
        );

        let mut apng = encoded(&photo(1800, 1800), ImageFormat::Png);
        // After the 8-byte signature and the 25-byte IHDR chunk, where an APNG has it.
        let actl = [
            &8u32.to_be_bytes()[..],
            b"acTL",
            &[0, 0, 0, 2, 0, 0, 0, 0],
            &[0; 4],
        ]
        .concat();
        apng.splice(33..33, actl);
        assert!(moving_png(&apng));
        assert_eq!(page_copy(&apng), None);

        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        webp.extend([0x02, 0, 0, 0]);
        assert!(moving_webp(&webp));
    }

    /// Times issue images from GitHub the old way and the new way. Run by hand with signed URLs
    /// fresh from the API, space separated in `FERESA_IMAGE_URLS`.
    #[test]
    #[ignore = "fetches from GitHub"]
    fn time_real_images() {
        use std::time::Instant;
        let urls = std::env::var("FERESA_IMAGE_URLS").expect("FERESA_IMAGE_URLS");
        let urls: Vec<Uri> = urls
            .split_whitespace()
            .map(|url| on_github(url).unwrap())
            .collect();

        let started = Instant::now();
        let mut sent = 0;
        for uri in &urls {
            // As before: a new agent for each image, and the whole file to the window.
            sent += encode(fetch(&agent(), uri.clone(), on_github).unwrap())
                .data_base64
                .len();
        }
        println!(
            "before, one at a time: {:?}, {sent} base64 bytes",
            started.elapsed()
        );

        let dir = tempfile::tempdir().unwrap();
        let images = Images::new(dir.path().to_path_buf());
        let run = |label: &str, full: bool| {
            let started = Instant::now();
            let each: Vec<(Duration, usize)> = std::thread::scope(|scope| {
                let tasks: Vec<_> = urls
                    .iter()
                    .map(|uri| {
                        let images = &images;
                        scope.spawn(move || {
                            let started = Instant::now();
                            let bytes = images
                                .cache
                                .get(&cache_key(uri), full, || {
                                    fetch(&images.agent, uri.clone(), on_github)
                                })
                                .unwrap();
                            let size = encode(bytes).data_base64.len();
                            (started.elapsed(), size)
                        })
                    })
                    .collect();
                tasks.into_iter().map(|task| task.join().unwrap()).collect()
            });
            println!("{label}: {:?} in all, each {each:?}", started.elapsed());
        };
        run("after, fetched in parallel", false);
        run("after, from disk", false);
        run("after, full size from disk", true);
        for uri in &urls {
            let original = images
                .cache
                .get(&cache_key(uri), true, || unreachable!())
                .unwrap();
            let started = Instant::now();
            let page = page_copy(&original);
            println!(
                "shrinking {} bytes to {:?}: {:?}",
                original.len(),
                page.map(|page| page.len()),
                started.elapsed()
            );
        }
    }
}
