//! Files a phone gives to a web page that asked for one. The page reads them when it likes, so they
//! outlive the answer, and this core.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::FILE_PART;
use feresa_protocol::RpcError;

use super::files::on_disk;
use crate::Core;
use crate::devices::files::is_name;
use crate::router::{bad_request, not_found, unavailable};
use crate::store::is_id;

/// In the data folder, by phone and file, as two can have the same name.
const GIVEN: &str = "files-for-pages";
const KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

fn given_by(core: &Core, phone: &str) -> PathBuf {
    core.config.data_dir.join(GIVEN).join(phone)
}

/// Deletes the folders in this one that were made longer ago than that.
fn clear(folder: &Path, longer_ago: Duration) {
    let Ok(inside) = fs::read_dir(folder) else {
        return;
    };
    for one in inside.flatten() {
        let made = one.metadata().and_then(|about| about.modified());
        let is_old = made.is_ok_and(|made| made.elapsed().is_ok_and(|age| age >= longer_ago));
        if is_old && let Err(err) = fs::remove_dir_all(one.path()) {
            tracing::warn!("cannot delete a file for a page: {err}");
        }
    }
}

pub(super) async fn clear_old(core: &Core, phones: Vec<String>) {
    let folders: Vec<PathBuf> = phones.iter().map(|phone| given_by(core, phone)).collect();
    let clearing = move || folders.iter().for_each(|folder| clear(folder, KEPT_FOR));
    let _ = tokio::task::spawn_blocking(clearing).await;
}

/// The phone was removed.
pub(super) async fn forget(core: &Core, phone: &str) {
    let _ = tokio::fs::remove_dir_all(given_by(core, phone)).await;
}

pub(super) async fn take_part(
    core: &Core,
    phone: &str,
    file_id: String,
    folders: Vec<String>,
    name: String,
    at: u64,
    data: String,
) -> Result<(), RpcError> {
    if !is_id(&file_id) || !folders.iter().chain([&name]).all(|one| is_name(one)) {
        return Err(bad_request("That is not a file for a page."));
    }
    let part = BASE64.decode(data).ok();
    let part = part.filter(|part| part.len() <= FILE_PART);
    let part = part.ok_or_else(|| bad_request("That is not a part of a file."))?;
    let from = given_by(core, phone);
    let is_next = on_disk(move || {
        let whole = from.join(file_id);
        let is_alone = folders.is_empty();
        let folder = folders.iter().fold(whole.clone(), |at, one| at.join(one));
        let path = folder.join(name);
        let mut to = if at == 0 {
            clear(&from, KEPT_FOR);
            // The other files of its folder are there already.
            let before = if is_alone {
                fs::remove_dir_all(&whole)
            } else {
                fs::remove_file(&path)
            };
            if let Err(err) = before
                && err.kind() != ErrorKind::NotFound
            {
                return Err(err);
            }
            fs::create_dir_all(&folder)?;
            File::create_new(&path)?
        } else {
            match File::options().append(true).open(&path) {
                Ok(file) if file.metadata()?.len() == at => file,
                Ok(_) => return Ok(false),
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
                Err(err) => return Err(err),
            }
        };
        to.write_all(&part)?;
        Ok(true)
    });
    if is_next.await? {
        return Ok(());
    }
    Err(unavailable("A part of a file is missing."))
}

/// Where the files and folders with these ids are, for the page to read.
pub(super) fn paths(core: &Core, phone: &str, files: &[String]) -> Result<Vec<String>, RpcError> {
    let from = given_by(core, phone);
    let path = |id: &String| {
        let folder = is_id(id).then(|| from.join(id))?;
        let file = fs::read_dir(folder).ok()?.flatten().next()?;
        Some(file.path().to_str()?.to_owned())
    };
    let all: Option<Vec<String>> = files.iter().map(path).collect();
    all.ok_or_else(|| not_found("Those files did not reach the PC. Choose them again."))
}
