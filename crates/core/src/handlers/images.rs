//! Images sent in a chat, kept under `<data_dir>\images\<thread>\<image id>`.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_protocol::{ImageGetParams, ImageInput, ImageRef, RpcError, ThreadId};

use crate::router::{Ctx, bad_request, blocking, internal, not_found};
use crate::store::{is_id, new_id};

/// What an agent accepts, and the extension each is stored with.
const TYPES: &[(&str, &str)] = &[
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
];

pub(crate) const IMAGES_DIR: &str = "images";

/// What kind of image an id `store` made names; `None` for any other, which could lead out of
/// the folder it is joined to.
pub(crate) fn media_type(id: &str) -> Option<&'static str> {
    let (stem, extension) = id.split_once('.')?;
    let (media, _) = TYPES.iter().find(|(_, known)| *known == extension)?;
    is_id(stem).then_some(*media)
}

fn folder(data_dir: &Path, thread: &ThreadId) -> PathBuf {
    data_dir.join(IMAGES_DIR).join(&thread.0)
}

/// Stores the images of a message and returns what its item refers to them by.
pub(crate) async fn store(
    data_dir: &Path,
    thread: &ThreadId,
    images: &[ImageInput],
) -> Result<Vec<ImageRef>, RpcError> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let mut named = Vec::new();
    for image in images {
        let Some((_, extension)) = TYPES.iter().find(|(media, _)| *media == image.media_type)
        else {
            return Err(bad_request(format!(
                "Feresa can send PNG, JPEG, GIF and WebP images, not {}.",
                image.media_type
            )));
        };
        named.push((format!("{}.{extension}", new_id()), image.clone()));
    }
    let folder = folder(data_dir, thread);
    blocking(move || {
        let mut decoded = Vec::new();
        for (id, image) in &named {
            let bytes = BASE64
                .decode(&image.data_base64)
                .map_err(|_| bad_request("An image is not valid base64."))?;
            decoded.push((id, bytes));
        }
        std::fs::create_dir_all(&folder)
            .map_err(|err| internal(anyhow::anyhow!("creating {}: {err}", folder.display())))?;
        for (id, bytes) in decoded {
            let path = folder.join(id);
            std::fs::write(&path, bytes)
                .map_err(|err| internal(anyhow::anyhow!("writing {}: {err}", path.display())))?;
        }
        Ok(named
            .iter()
            .map(|(id, image)| ImageRef {
                id: id.clone(),
                media_type: image.media_type.clone(),
                width: None,
                height: None,
            })
            .collect())
    })
    .await?
}

/// Gives a thread the images of another. One that cannot be copied is only missing in the new one.
pub(super) async fn copy(data_dir: &Path, from: &ThreadId, to: &ThreadId) {
    let (from, to) = (folder(data_dir, from), folder(data_dir, to));
    let copied = blocking(move || {
        let Ok(images) = std::fs::read_dir(&from) else {
            return Ok(());
        };
        std::fs::create_dir_all(&to)?;
        for image in images.flatten() {
            std::fs::copy(image.path(), to.join(image.file_name()))?;
        }
        std::io::Result::Ok(())
    });
    if let Ok(Err(err)) = copied.await {
        tracing::warn!("copying the images of a forked chat failed: {err}");
    }
}

/// Deletes the images of threads that were deleted. A folder that cannot go is only logged:
/// nothing refers to it any more.
pub(super) async fn delete(data_dir: &Path, threads: Vec<ThreadId>) {
    let folders: Vec<PathBuf> = threads
        .iter()
        .map(|thread| folder(data_dir, thread))
        .collect();
    let deleted = blocking(move || {
        for folder in folders {
            match std::fs::remove_dir_all(&folder) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!("cannot delete {}: {err}", folder.display());
                }
                _ => {}
            }
        }
    })
    .await;
    if let Err(err) = deleted {
        tracing::warn!(
            "deleting the images of deleted chats failed: {}",
            err.message
        );
    }
}

/// The images of a message already in the chat, as they were sent, leaving out any that is no
/// longer stored.
pub(crate) async fn load(
    data_dir: &Path,
    thread: &ThreadId,
    images: &[ImageRef],
) -> Result<Vec<ImageInput>, RpcError> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let folder = folder(data_dir, thread);
    let images = images.to_vec();
    blocking(move || {
        let mut loaded = Vec::new();
        for image in images {
            if media_type(&image.id).is_none() {
                continue;
            }
            let path = folder.join(&image.id);
            match std::fs::read(&path) {
                Ok(bytes) => loaded.push(ImageInput {
                    media_type: image.media_type,
                    data_base64: BASE64.encode(bytes),
                }),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(internal(anyhow::anyhow!(
                        "reading {}: {err}",
                        path.display()
                    )));
                }
            }
        }
        Ok(loaded)
    })
    .await?
}

pub(super) async fn get(ctx: Ctx, params: ImageGetParams) -> Result<ImageInput, RpcError> {
    // Both ids become path components, so only names Feresa itself makes are accepted.
    let media_type = media_type(&params.image_id)
        .filter(|_| is_id(&params.thread_id.0))
        .ok_or_else(|| bad_request("That is not an image id."))?;
    let path = folder(&ctx.core.config.data_dir, &params.thread_id).join(&params.image_id);
    let bytes = blocking(move || std::fs::read(path))
        .await?
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                not_found("There is no such image.")
            } else {
                internal(anyhow::anyhow!("reading an image: {err}"))
            }
        })?;
    Ok(ImageInput {
        media_type: media_type.into(),
        data_base64: BASE64.encode(bytes),
    })
}

/// How long an image is, and up to `most` bytes of it from `at` on.
pub(crate) async fn part(
    data_dir: &Path,
    thread: &ThreadId,
    id: &str,
    at: u64,
    most: usize,
) -> Result<(u64, Vec<u8>), RpcError> {
    if media_type(id).is_none() || !is_id(&thread.0) {
        return Err(bad_request("That is not an image id."));
    }
    let path = folder(data_dir, thread).join(id);
    let read = move || {
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(at))?;
        let mut bytes = Vec::new();
        file.take(most as u64).read_to_end(&mut bytes)?;
        Ok((size, bytes))
    };
    blocking(read)
        .await?
        .map_err(|err: std::io::Error| match err.kind() {
            std::io::ErrorKind::NotFound => not_found("There is no such image."),
            _ => internal(anyhow::anyhow!("reading an image: {err}")),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_a_stored_image_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let thread = ThreadId(new_id());
        let stored = format!("{}.png", new_id());
        let folder = folder(dir.path(), &thread);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(&stored), "an image").unwrap();
        std::fs::write(dir.path().join("device.png"), "a secret").unwrap();
        let ids = [stored.as_str(), "../../device.png"];
        let images = ids.map(|id| ImageRef {
            id: id.into(),
            media_type: "image/png".into(),
            width: None,
            height: None,
        });
        let loaded = load(dir.path(), &thread, &images).await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].data_base64, BASE64.encode("an image"));
    }
}
