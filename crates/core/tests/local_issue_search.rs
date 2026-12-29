//! What a search among the issues Feresa keeps itself finds.

#[path = "common/lab.rs"]
mod lab;

use feresa_core::github::FakeGh;
use feresa_protocol::*;
use lab::Lab;

#[tokio::test]
async fn a_search_takes_quotes_labels_and_words_apart() {
    let lab = Lab::with(|config| config.gh = FakeGh::new()).await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    for (title, label) in [
        ("The Window is blank", "two words"),
        ("A blank  page", "two"),
        ("Of the title", "words"),
    ] {
        client
            .call::<GithubCreateIssue>(GithubCreateIssueParams {
                project_id: project.id.clone(),
                title: title.into(),
                body: String::new(),
                labels: vec![label.into()],
                assignees: Vec::new(),
            })
            .await
            .unwrap();
    }
    for (query, found) in [
        ("", &[1, 2, 3][..]),
        ("  \t ", &[1, 2, 3]),
        ("BLANK", &[1, 2]),
        ("blank\twindow", &[1]),
        ("\"window is\"", &[1]),
        ("\"window  is\"", &[]),
        ("\"blank  page\"", &[2]),
        ("win\"dow is\" the", &[1]),
        ("window \"is blank", &[1]),
        ("label:two", &[2]),
        ("label:\"Two Words\"", &[1]),
        ("label:\"two words\"blank", &[]),
        ("\"\" label:words", &[3]),
        ("sort:created-asc updated:>=2026-01-01 page", &[2]),
    ] {
        let page = client
            .call::<GithubList>(GithubListParams {
                project_id: project.id.clone(),
                kind: GithubKind::Issue,
                closed: false,
                query: query.into(),
                cursor: None,
                priority_first: None,
                cached: None,
            })
            .await
            .unwrap();
        let mut numbers: Vec<_> = page.items.iter().map(|issue| issue.number).collect();
        numbers.sort();
        assert_eq!(numbers, found, "{query:?}");
    }
}
