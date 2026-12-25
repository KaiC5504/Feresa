//! What the core keeps for the window's web pages: history, bookmarks and the list of downloads.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use feresa_core::store::Store;
use feresa_core::store::migrations::MIGRATIONS;
use feresa_core::store::sessions;
use feresa_core::{CoreConfig, RunningCore, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const TIMEOUT: Duration = Duration::from_secs(60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct Browser {
    running: RunningCore,
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
}

impl Browser {
    async fn start(dir: &Path) -> Browser {
        let running = start(CoreConfig::new(dir.to_path_buf(), true), base_router())
            .await
            .unwrap();
        let mut request = format!("ws://127.0.0.1:{}/", running.port)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{}", running.token)).unwrap(),
        );
        let (ws, _) = connect_async(request).await.unwrap();
        let mut browser = Browser {
            running,
            ws,
            next_id: 1,
        };
        browser
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "browser tests".into(),
            })
            .await;
        browser
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> M::Result {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: M::NAME.into(),
            params: serde_json::to_value(params).unwrap(),
        };
        self.ws
            .send(Message::text(serde_json::to_string(&frame).unwrap()))
            .await
            .unwrap();
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("timed out waiting for a frame")
                .expect("the connection closed")
                .unwrap();
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str(&text).unwrap() {
                ServerFrame::Result { id: got, result } if got == id => {
                    return serde_json::from_value(result).unwrap();
                }
                ServerFrame::Error { error, .. } => panic!("{}: {error:?}", M::NAME),
                _ => {}
            }
        }
    }

    async fn visit(&mut self, url: &str, title: &str) {
        self.call::<BrowserVisit>(BrowserVisitParams {
            url: url.into(),
            title: title.into(),
            retitles: false,
        })
        .await;
    }

    async fn retitle(&mut self, url: &str, title: &str) {
        self.call::<BrowserVisit>(BrowserVisitParams {
            url: url.into(),
            title: title.into(),
            retitles: true,
        })
        .await;
    }

    /// Moves the page's visit to `visited_ms`.
    async fn date(&self, url: &str, visited_ms: i64) {
        let url = url.to_owned();
        let moved = self
            .running
            .core
            .store
            .call(move |db| {
                Ok(db.execute(
                    "UPDATE page_visits SET visited_ms = ?2 WHERE url = ?1",
                    rusqlite::params![url, visited_ms],
                )?)
            })
            .await
            .unwrap();
        assert_eq!(moved, 1);
    }

    async fn history(
        &mut self,
        query: Option<&str>,
        before_ms: Option<i64>,
        limit: u32,
    ) -> Vec<PageVisit> {
        self.call::<BrowserHistory>(BrowserHistoryParams {
            query: query.map(Into::into),
            before_ms,
            limit,
        })
        .await
    }

    async fn suggest(&mut self, query: &str, limit: u32) -> Vec<(String, bool)> {
        self.call::<BrowserSuggest>(BrowserSuggestParams {
            query: query.into(),
            limit,
        })
        .await
        .into_iter()
        .map(|page| (page.url, page.bookmarked))
        .collect()
    }

    async fn bookmark(&mut self, url: &str, title: &str, on: bool) -> Vec<Bookmark> {
        self.call::<BrowserSetBookmark>(BrowserSetBookmarkParams {
            url: url.into(),
            title: title.into(),
            on,
        })
        .await
    }
}

fn urls(visits: &[PageVisit]) -> Vec<&str> {
    visits.iter().map(|visit| visit.url.as_str()).collect()
}

fn download(id: &str, started_ms: i64, state: DownloadState) -> DownloadRecord {
    DownloadRecord {
        id: id.into(),
        url: format!("https://example.com/{id}.zip"),
        path: format!(r"C:\nowhere\{id}.zip"),
        started_ms,
        state,
    }
}

#[tokio::test]
async fn a_late_title_is_no_visit_and_brings_no_page_back() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    for url in [
        "https://often.test/",
        "https://often.test/",
        "https://late.test/",
    ] {
        browser.visit(url, "Loading").await;
    }
    browser.date("https://late.test/", now_ms() - 5_000).await;
    let before = browser.history(None, None, 10).await;
    for _ in 0..3 {
        browser.retitle("https://late.test/", "Late").await;
        browser.retitle("https://gone.test/", "Gone").await;
    }
    let mut after = browser.history(None, None, 10).await;
    let late = after.iter_mut().find(|it| it.url == "https://late.test/");
    assert_eq!(
        late.map(|it| std::mem::replace(&mut it.title, "Loading".into())),
        Some("Late".into())
    );
    assert_eq!(after, before);
    let found = browser.suggest("test", 8).await;
    assert_eq!(
        found[0].0, "https://often.test/",
        "the late one was counted again"
    );
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_page_visited_twice_is_one_entry_at_its_newest_time() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let before = now_ms();
    browser.visit("https://a.test/", "Old title").await;
    browser.date("https://a.test/", before - 5000).await;
    browser.visit("https://b.test/", "B").await;
    browser.date("https://b.test/", before - 1000).await;
    browser.visit("https://a.test/", "New title").await;

    let history = browser.history(None, None, 50).await;
    assert_eq!(urls(&history), ["https://a.test/", "https://b.test/"]);
    assert_eq!(history[0].title, "New title");
    assert!((before..=now_ms()).contains(&history[0].visited_ms));
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn history_is_searched_and_read_a_page_at_a_time() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let now = now_ms();
    for (at, (url, title)) in [
        ("https://a.test/docs", "Guide"),
        ("https://b.test/", "The DOCS"),
        ("file:///C:/site/index.html", "Local"),
    ]
    .into_iter()
    .enumerate()
    {
        browser.visit(url, title).await;
        browser.date(url, now - 1000 * at as i64).await;
    }

    let first = browser.history(None, None, 2).await;
    assert_eq!(urls(&first), ["https://a.test/docs", "https://b.test/"]);
    let next = browser.history(None, Some(first[1].visited_ms), 2).await;
    assert_eq!(urls(&next), ["file:///C:/site/index.html"]);
    let docs = browser.history(Some("docs"), None, 50).await;
    assert_eq!(urls(&docs), ["https://a.test/docs", "https://b.test/"]);
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn visits_older_than_90_days_go() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let now = now_ms();
    for (url, days) in [("https://old.test/", 91), ("https://kept.test/", 89)] {
        browser.visit(url, "Page").await;
        browser.date(url, now - days * DAY_MS).await;
    }
    for (id, days) in [("old", 91), ("kept", 89)] {
        browser
            .call::<BrowserAddDownload>(download(id, now - days * DAY_MS, DownloadState::Done))
            .await;
    }

    assert_eq!(
        browser.suggest("page", 8).await,
        [("https://kept.test/".to_owned(), false)]
    );
    assert_eq!(
        urls(&browser.history(None, None, 50).await),
        ["https://kept.test/"]
    );
    let downloads = browser.call::<BrowserDownloads>(Empty {}).await;
    assert_eq!(downloads.len(), 1);
    assert_eq!(downloads[0].id, "kept");
    let left: i64 = browser
        .running
        .core
        .store
        .call(|db| {
            Ok(db.query_row(
                "SELECT (SELECT count(*) FROM page_visits) + (SELECT count(*) FROM downloads)",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(left, 2, "the old rows are deleted, not only hidden");
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn suggestions_put_bookmarks_first_then_the_most_visited() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    for (url, title, times) in [
        ("https://once.test/", "Café one", 1),
        ("https://often.test/", "CAFÉ two", 3),
        ("https://café.test/", "Address only", 2),
        ("https://starred.test/", "Visited title", 1),
        ("https://other.test/100%25_a", "Sale: 100% off_now", 1),
        ("https://other.test/plain", "Sale: 100 offnow", 1),
    ] {
        for _ in 0..times {
            browser.visit(url, title).await;
        }
    }
    browser
        .bookmark("https://starred.test/", "Starred café", true)
        .await;
    browser
        .bookmark("https://never-visited.test/", "Another café", true)
        .await;

    let found = browser.suggest("café", 8).await;
    let expected = [
        ("https://starred.test/", true),
        ("https://never-visited.test/", true),
        ("https://often.test/", false),
        ("https://café.test/", false),
        ("https://once.test/", false),
    ]
    .map(|(url, bookmarked)| (url.to_owned(), bookmarked));
    assert_eq!(found, expected);
    assert_eq!(browser.suggest(" CAFÉ ", 3).await, expected[..3]);

    let literal = [("https://other.test/100%25_a".to_owned(), false)];
    assert_eq!(browser.suggest("100%", 8).await, literal);
    assert_eq!(browser.suggest("off_", 8).await, literal);
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_bookmark_is_renamed_in_place_and_removed() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let made = browser.bookmark("https://a.test/", "A", true).await;
    browser.bookmark("https://b.test/", "B", true).await;

    let renamed = browser.bookmark("https://a.test/", "A again", true).await;
    assert_eq!(renamed.len(), 2);
    assert_eq!(
        renamed[0],
        Bookmark {
            title: "A again".into(),
            ..made[0].clone()
        }
    );
    assert_eq!(
        browser.call::<BrowserBookmarks>(Empty {}).await,
        renamed,
        "the list set_bookmark answers is the one kept"
    );
    let left = browser.bookmark("https://a.test/", "", false).await;
    assert_eq!(left, renamed[1..]);
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn downloads_are_listed_newest_first_and_survive_a_restart() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let now = now_ms();
    let kept = [
        download("new", now, DownloadState::Failed),
        download("mid", now - 1000, DownloadState::Cancelled),
        download("old", now - 2000, DownloadState::Done),
    ];
    for at in [1, 0, 2] {
        browser.call::<BrowserAddDownload>(kept[at].clone()).await;
    }
    browser.running.stop(Stop::Quit).await;

    let mut browser = Browser::start(dir.path()).await;
    assert_eq!(browser.call::<BrowserDownloads>(Empty {}).await, kept);
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn forgetting_everything_keeps_bookmarks() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    browser.visit("https://a.test/", "A").await;
    browser.visit("https://b.test/", "B").await;
    let bookmarks = browser.bookmark("https://a.test/", "A", true).await;
    browser
        .call::<BrowserAddDownload>(download("d", now_ms(), DownloadState::Done))
        .await;

    browser
        .call::<BrowserForget>(BrowserForgetParams {
            url: Some("https://a.test/".into()),
        })
        .await;
    assert_eq!(
        urls(&browser.history(None, None, 50).await),
        ["https://b.test/"]
    );
    assert_eq!(browser.call::<BrowserDownloads>(Empty {}).await.len(), 1);

    browser
        .call::<BrowserForget>(BrowserForgetParams { url: None })
        .await;
    assert!(browser.history(None, None, 50).await.is_empty());
    assert!(browser.call::<BrowserDownloads>(Empty {}).await.is_empty());
    assert_eq!(browser.call::<BrowserBookmarks>(Empty {}).await, bookmarks);
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn about_blank_is_never_kept() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    for url in ["about:blank", "About:Blank#blocked"] {
        browser.visit(url, "").await;
        assert!(browser.bookmark(url, "Blank", true).await.is_empty());
    }
    assert!(browser.history(None, None, 50).await.is_empty());
    assert!(browser.suggest("", 8).await.is_empty());
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn an_address_too_long_or_holding_its_content_is_not_kept() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let longest = format!("https://a.test/{}", "a".repeat(4096 - 15));
    for url in [
        format!("{longest}a"),
        "Data:text/html,hello".into(),
        "blob:https://a.test/1".into(),
    ] {
        browser.visit(&url, "Page").await;
        assert!(browser.bookmark(&url, "Page", true).await.is_empty());
    }
    assert!(browser.history(None, None, 50).await.is_empty());

    browser.visit(&longest, "Page").await;
    assert_eq!(urls(&browser.history(None, None, 50).await), [&longest]);
    assert_eq!(browser.bookmark(&longest, "Page", true).await.len(), 1);
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_long_title_is_cut_to_300_characters() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let (long, cut) = ("é".repeat(301), "é".repeat(300));
    for _ in 0..2 {
        browser.visit("https://a.test/", &long).await;
        assert_eq!(browser.history(None, None, 50).await[0].title, cut);
        let bookmarks = browser.bookmark("https://a.test/", &long, true).await;
        assert_eq!(bookmarks[0].title, cut);
    }
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_download_with_a_huge_address_keeps_only_its_scheme() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    let now = now_ms();
    let long = format!("https://a.test/{}", "a".repeat(4096));
    for (at, (url, kept)) in [
        (long.as_str(), "https:"),
        ("data:text/plain,hello", "data:"),
        ("blob:https://a.test/1", "blob:https://a.test/1"),
    ]
    .into_iter()
    .enumerate()
    {
        let record = DownloadRecord {
            url: url.into(),
            ..download(&format!("d{at}"), now + at as i64, DownloadState::Done)
        };
        browser.call::<BrowserAddDownload>(record.clone()).await;
        let newest = browser.call::<BrowserDownloads>(Empty {}).await.remove(0);
        assert_eq!(
            newest,
            DownloadRecord {
                url: kept.into(),
                ..record
            }
        );
    }
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_bookmark_is_also_found_by_the_title_it_was_last_visited_under() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut browser = Browser::start(dir.path()).await;
    browser.visit("https://a.test/", "Release notes").await;
    browser.bookmark("https://a.test/", "My page", true).await;
    for query in ["release", "my page"] {
        let found = browser
            .call::<BrowserSuggest>(BrowserSuggestParams {
                query: query.into(),
                limit: 8,
            })
            .await;
        assert_eq!(
            found,
            [PageSuggestion {
                url: "https://a.test/".into(),
                title: "My page".into(),
                bookmarked: true,
            }]
        );
    }
    browser.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_schema_10_database_moves_up_and_keeps_its_sessions() {
    let dir = feresa_testing::tempdir().unwrap();
    let path = dir.path().join("feresa.db");
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        for script in &MIGRATIONS[..10] {
            db.execute_batch(script).unwrap();
        }
        db.pragma_update(None, "user_version", 10).unwrap();
        db.execute_batch(
            r"INSERT INTO projects (id, name, path, path_key, is_git, created_ms)
                  VALUES ('p', 'app', 'C:\app', 'c:\app', 0, 0);
              INSERT INTO sessions (id, project_id, title, workdir, created_ms, updated_ms)
                  VALUES ('s', 'p', 'Kept session', 'C:\app', 0, 0);
              INSERT INTO threads (id, session_id, agent, title, status, created_ms, updated_ms)
                  VALUES ('t', 's', 'claude', 'Chat', 'idle', 0, 0);
              INSERT INTO items (thread_id, item_id, pos, json) VALUES ('t', 'i', 0, '{}');
              INSERT INTO prefs (key, json) VALUES ('k', '1');",
        )
        .unwrap();
    }
    let store = Store::open(&path, None).unwrap();
    let (schema, session, rows) = store
        .call(|db| {
            let schema: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            let session = sessions::get(db, &SessionId("s".into()))?;
            let rows: (i64, i64, i64, i64) = db.query_row(
                "SELECT (SELECT count(*) FROM threads), (SELECT count(*) FROM items),
                        (SELECT count(*) FROM prefs), (SELECT count(*) FROM page_visits)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            Ok((schema, session, rows))
        })
        .await
        .unwrap();
    assert_eq!(schema, MIGRATIONS.len() as i64);
    assert_eq!(session.unwrap().title, "Kept session");
    assert_eq!(rows, (1, 1, 1, 0));
}
