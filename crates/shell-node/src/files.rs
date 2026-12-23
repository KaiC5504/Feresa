//! Addresses, the file picker, and files dropped on the window.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Instant;

use feresa_shell::browser::address;
use feresa_shell::dropped::Dropped;
use feresa_shell::links;
use feresa_shell::picker::Picker;
use napi::Result;
use napi_derive::napi;
use serde_json::Value;

use crate::{aside, read, refused, value};

static PICKER: LazyLock<Picker> = LazyLock::new(Picker::default);
static DROPPED: LazyLock<Dropped> = LazyLock::new(Dropped::default);

/// The address for what was typed in the address box.
#[napi]
pub async fn address_typed(typed: String) -> Result<String> {
    aside(move || address::read(&typed).into()).await
}

/// The address Claude means, if it is one of a page or of a file here.
#[napi]
pub async fn address_written(workdir: String, written: String) -> Result<Option<String>> {
    aside(move || address::written(Path::new(&workdir), &written).map(Into::into)).await
}

/// Whether it is a web page, and not a file that Claude reads better itself.
#[napi]
pub fn address_is_for_claude(url: String) -> bool {
    address::is_for_claude(&url)
}

/// For each path, the address of the page it names on this computer.
#[napi]
pub async fn local_pages(workdir: String, paths: Vec<String>) -> Result<Vec<Option<String>>> {
    aside(move || {
        let page = |path: &String| address::local_page(Path::new(&workdir), path).map(Into::into);
        paths.iter().map(page).collect()
    })
    .await
}

/// The link as it may be opened outside of Feresa.
#[napi]
pub fn outside_link(url: String) -> Result<String> {
    links::outside_link(&url).map(Into::into).map_err(refused)
}

#[napi]
pub async fn picker_open(kind: Value) -> Result<Value> {
    let kind = read(kind)?;
    value(aside(move || PICKER.opened(kind)).await?)
}

#[napi]
pub async fn picker_list(id: i64, path: String) -> Result<Value> {
    let listing = aside(move || PICKER.list(id as u64, &path)).await?;
    value(listing.map_err(refused)?)
}

#[napi]
pub fn picker_finish(id: i64, paths: Vec<String>) -> Result<()> {
    let paths: Vec<_> = paths.into_iter().map(PathBuf::from).collect();
    PICKER.picked(id as u64, &paths, &DROPPED).map_err(refused)
}

#[napi]
pub fn picker_close(id: i64) {
    PICKER.close(id as u64);
}

/// Only what is told here, or picked, can be read.
#[napi]
pub fn dropped(paths: Vec<String>) {
    let paths: Vec<_> = paths.into_iter().map(PathBuf::from).collect();
    DROPPED.remember(&paths, Instant::now());
}

#[napi]
pub async fn describe_dropped(path: String) -> Result<Value> {
    let file = aside(move || DROPPED.describe(Path::new(&path))).await?;
    value(file.map_err(refused)?)
}

#[napi]
pub async fn read_dropped_image(path: String, max_bytes: i64) -> Result<Value> {
    let image = aside(move || DROPPED.read_image(Path::new(&path), max_bytes as u64)).await?;
    value(image.map_err(refused)?)
}
