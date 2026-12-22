use feresa_protocol::{Bookmark, DownloadRecord, PageSuggestion, PageVisit};
use rusqlite::{Connection, params};

use super::{from_sql_name, now_ms, sql_name};

const KEPT_MS: i64 = 90 * 24 * 60 * 60 * 1000;
/// A page picks its own address and title, and these rows share the backups with the chats.
const MAX_URL_BYTES: usize = 4096;
const MAX_TITLE_CHARS: usize = 300;

pub fn visit(db: &Connection, url: &str, title: &str) -> anyhow::Result<()> {
    drop_old(db)?;
    if !is_kept(url) {
        return Ok(());
    }
    db.execute(
        "INSERT INTO page_visits (url, title, visits, visited_ms) VALUES (?1, ?2, 1, ?3)
         ON CONFLICT (url) DO UPDATE SET
             title = excluded.title, visits = visits + 1, visited_ms = excluded.visited_ms",
        params![url, cut(title), now_ms()],
    )?;
    Ok(())
}

pub fn retitle(db: &Connection, url: &str, title: &str) -> anyhow::Result<()> {
    db.execute(
        "UPDATE page_visits SET title = ?2 WHERE url = ?1",
        params![url, cut(title)],
    )?;
    Ok(())
}

/// Newest first, only visits before `before_ms`.
pub fn history(
    db: &Connection,
    query: &str,
    before_ms: Option<i64>,
    limit: u32,
) -> anyhow::Result<Vec<PageVisit>> {
    drop_old(db)?;
    let mut statement = db.prepare_cached(
        "SELECT url, title, visited_ms FROM page_visits
         WHERE visited_ms < ?1 ORDER BY visited_ms DESC",
    )?;
    let visits = statement.query_map([before_ms.unwrap_or(i64::MAX)], |row| {
        Ok(PageVisit {
            url: row.get(0)?,
            title: row.get(1)?,
            visited_ms: row.get(2)?,
        })
    })?;
    first_matching(visits, query, limit, |visit| [&visit.title, &visit.url])
}

/// Bookmarks first, then the most visited pages. A bookmark is also found by the title its page
/// was last visited under.
pub fn suggest(db: &Connection, query: &str, limit: u32) -> anyhow::Result<Vec<PageSuggestion>> {
    drop_old(db)?;
    let mut statement = db.prepare_cached(
        "SELECT b.url, b.title, 1 AS bookmarked, coalesce(v.visits, 0) AS visits,
                coalesce(v.visited_ms, 0) AS visited_ms, coalesce(v.title, '') AS visited_title
         FROM bookmarks b LEFT JOIN page_visits v ON v.url = b.url
         UNION ALL
         SELECT url, title, 0, visits, visited_ms, title FROM page_visits
         WHERE url NOT IN (SELECT url FROM bookmarks)
         ORDER BY bookmarked DESC, visits DESC, visited_ms DESC",
    )?;
    let pages = statement.query_map([], |row| {
        let page = PageSuggestion {
            url: row.get(0)?,
            title: row.get(1)?,
            bookmarked: row.get(2)?,
        };
        Ok((page, row.get::<_, String>(5)?))
    })?;
    let found = first_matching(pages, query, limit, |(page, visited_title)| {
        [&page.title, &page.url, visited_title]
    })?;
    Ok(found.into_iter().map(|(page, _)| page).collect())
}

/// Forgets the visits to `url`, or without one every visit and download.
pub fn forget(db: &mut Connection, url: Option<&str>) -> anyhow::Result<()> {
    let tx = db.transaction()?;
    if let Some(url) = url {
        tx.execute("DELETE FROM page_visits WHERE url = ?1", [url])?;
    } else {
        tx.execute("DELETE FROM page_visits", [])?;
        tx.execute("DELETE FROM downloads", [])?;
    }
    Ok(tx.commit()?)
}

/// Oldest first.
pub fn bookmarks(db: &Connection) -> anyhow::Result<Vec<Bookmark>> {
    let mut statement = db.prepare_cached(
        "SELECT url, title, created_ms FROM bookmarks ORDER BY created_ms, rowid",
    )?;
    let bookmarks = statement
        .query_map([], |row| {
            Ok(Bookmark {
                url: row.get(0)?,
                title: row.get(1)?,
                created_ms: row.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(bookmarks)
}

/// A page bookmarked already only takes the new title.
pub fn add_bookmark(db: &Connection, url: &str, title: &str) -> anyhow::Result<()> {
    if !is_kept(url) {
        return Ok(());
    }
    db.execute(
        "INSERT INTO bookmarks (url, title, created_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT (url) DO UPDATE SET title = excluded.title",
        params![url, cut(title), now_ms()],
    )?;
    Ok(())
}

pub fn remove_bookmark(db: &Connection, url: &str) -> anyhow::Result<()> {
    db.execute("DELETE FROM bookmarks WHERE url = ?1", [url])?;
    Ok(())
}

/// Newest first.
pub fn downloads(db: &Connection) -> anyhow::Result<Vec<DownloadRecord>> {
    drop_old(db)?;
    let mut statement = db.prepare_cached(
        "SELECT id, url, path, started_ms, state FROM downloads
         ORDER BY started_ms DESC, rowid DESC",
    )?;
    let downloads = statement
        .query_map([], |row| {
            Ok(DownloadRecord {
                id: row.get(0)?,
                url: row.get(1)?,
                path: row.get(2)?,
                started_ms: row.get(3)?,
                state: from_sql_name(4, &row.get::<_, String>(4)?)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(downloads)
}

/// Always kept, but an address that is too long or holds the file itself is cut to its scheme.
pub fn add_download(db: &Connection, download: &DownloadRecord) -> anyhow::Result<()> {
    let url = if download.url.len() > MAX_URL_BYTES || has_scheme(&download.url, "data:") {
        let scheme_end = download.url.find(':').map_or(0, |colon| colon + 1);
        &download.url[..scheme_end]
    } else {
        &download.url
    };
    db.execute(
        "INSERT INTO downloads (id, url, path, started_ms, state) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET
             url = excluded.url, path = excluded.path, started_ms = excluded.started_ms,
             state = excluded.state",
        params![
            download.id,
            url,
            download.path,
            download.started_ms,
            sql_name(&download.state)?
        ],
    )?;
    Ok(())
}

fn drop_old(db: &Connection) -> anyhow::Result<()> {
    let oldest = now_ms() - KEPT_MS;
    db.prepare_cached("DELETE FROM page_visits WHERE visited_ms < ?1")?
        .execute([oldest])?;
    db.prepare_cached("DELETE FROM downloads WHERE started_ms < ?1")?
        .execute([oldest])?;
    Ok(())
}

/// `about:` is what a tab shows before it has a page, `data:` holds the page itself, and a `blob:`
/// is gone with the page that made it.
fn is_kept(url: &str) -> bool {
    url.len() <= MAX_URL_BYTES
        && !["about:", "data:", "blob:"]
            .iter()
            .any(|scheme| has_scheme(url, scheme))
}

fn has_scheme(url: &str, scheme: &str) -> bool {
    url.get(..scheme.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
}

fn cut(title: &str) -> String {
    title.chars().take(MAX_TITLE_CHARS).collect()
}

/// The first `limit` rows with `query` in one of their `texts`. Matched here rather than with
/// `LIKE`, which ignores case for ASCII letters only and reads `%` and `_` as wildcards.
fn first_matching<T, const N: usize>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
    query: &str,
    limit: u32,
    texts: impl Fn(&T) -> [&String; N],
) -> anyhow::Result<Vec<T>> {
    let query = query.trim().to_lowercase();
    let matching = rows.filter(|row| match row {
        Ok(row) => texts(row)
            .iter()
            .any(|text| text.to_lowercase().contains(&query)),
        Err(_) => true,
    });
    Ok(matching.take(limit as usize).collect::<Result<_, _>>()?)
}
