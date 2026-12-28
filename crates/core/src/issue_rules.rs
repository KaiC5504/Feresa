//! What every issue Claude writes carries, from a chat or for the New issue page: a category in
//! front of its title, the label of that category, and one priority.

use feresa_protocol::PRIORITIES;

/// What the categories and priorities mean, for Claude wherever it writes an issue. A macro, as
/// `concat!` takes no constant.
macro_rules! issue_rules {
    () => {
        include_str!("guides/issue_rules.md")
    };
}
pub(crate) use issue_rules;

/// What a title starts with in square brackets. Each has a label, `label_of`, to filter by.
pub(crate) const CATEGORIES: [&str; 9] = [
    "BUG",
    "PERFORMANCE",
    "FEATURE",
    "IMPROVEMENT",
    "DESIGN",
    "SECURITY",
    "TESTS",
    "DOCS",
    "QUESTION",
];

const LOW: &str = PRIORITIES[2];

/// GitHub's own label for what is a feature or an improvement here.
const ENHANCEMENT: &str = "enhancement";

/// What a draft of Claude's lacks, all at once, of the title and the labels that are given.
pub(crate) fn follows(title: Option<&str>, labels: Option<&[String]>) -> Result<(), String> {
    let title = title.and_then(|title| has_category(title).err());
    let labels = labels.and_then(|labels| one_priority(labels).err());
    let missing: Vec<String> = title.into_iter().chain(labels).collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(missing.join(" "))
}

/// Holds Claude to its reason for the lowest priority, as it gave that too easily.
pub(crate) fn low_has_reason(labels: &[String], why: Option<&str>) -> Result<(), String> {
    if !is_low(labels) || why.is_some_and(|why| !why.trim().is_empty()) {
        return Ok(());
    }
    Err(format!(
        "{LOW:?} is only for what is truly rare in normal use or waits for something else. Say in why_low which it is, or take the priority above it."
    ))
}

pub(crate) fn is_low(labels: &[String]) -> bool {
    labels.iter().any(|label| label.eq_ignore_ascii_case(LOW))
}

fn one_priority(labels: &[String]) -> Result<(), String> {
    if labels.iter().filter(|label| is_priority(label)).count() == 1 {
        return Ok(());
    }
    Err(format!(
        "An issue's labels must have exactly one priority of {PRIORITIES:?}."
    ))
}

/// GitHub's own label where it has one for the category.
fn label_of(category: &str) -> String {
    match category {
        "DOCS" => "documentation".into(),
        category => category.to_lowercase(),
    }
}

/// Whether the label says what an issue is, which only its title's category decides.
pub(crate) fn says_category(label: &str) -> bool {
    let label = label.trim();
    label.eq_ignore_ascii_case(ENHANCEMENT)
        || CATEGORIES
            .iter()
            .any(|category| label_of(category).eq_ignore_ascii_case(label))
}

/// The labels with that of the title's category first, in place of any other category's. A title
/// without a category leaves them as they are.
pub(crate) fn matching(title: &str, labels: Vec<String>) -> Vec<String> {
    let Some((category, _)) = split(title) else {
        return labels;
    };
    let own = label_of(category);
    let (said, mut others): (Vec<_>, Vec<_>) =
        labels.into_iter().partition(|label| says_category(label));
    // As the project spells it, if it does.
    let spelled = said.into_iter().find(|it| it.eq_ignore_ascii_case(&own));
    others.insert(0, spelled.unwrap_or(own));
    others
}

pub(crate) fn is_priority(label: &str) -> bool {
    PRIORITIES.iter().any(|it| it.eq_ignore_ascii_case(label))
}

/// The labels with this priority in place of any other.
pub(crate) fn with_priority(priority: &str, mut labels: Vec<String>) -> Vec<String> {
    labels.retain(|label| !is_priority(label));
    labels.push(priority.to_owned());
    labels
}

fn known(category: &str) -> Option<&'static str> {
    CATEGORIES
        .into_iter()
        .find(|known| known.eq_ignore_ascii_case(category.trim()))
}

/// The category a title starts with, however it is spelled, and the title after it.
fn split(title: &str) -> Option<(&'static str, &str)> {
    let (category, rest) = title.trim_start().strip_prefix('[')?.split_once(']')?;
    Some((known(category)?, rest.trim()))
}

fn has_category(title: &str) -> Result<(), String> {
    if let Some((category, rest)) = split(title)
        && !rest.is_empty()
        && split(rest).is_none()
        && title.trim() == format!("[{category}] {rest}")
    {
        return Ok(());
    }
    let choices = CATEGORIES.map(|category| format!("[{category}]"));
    Err(format!(
        "An issue's title must start with exactly one category in capitals and one space, as in \"[BUG] The list jumps\". The categories are {}.",
        choices.join(", ")
    ))
}

/// The title without its category, for where it stands inside another one.
pub(crate) fn untitled(title: &str) -> &str {
    split(title)
        .map(|(_, rest)| rest)
        .filter(|rest| !rest.is_empty())
        .unwrap_or(title)
}

/// The title with this category in front, in place of any it had; `None` without a known category
/// or any title.
pub(crate) fn titled(category: &str, title: &str) -> Option<String> {
    let category = known(category)?;
    let mut title = title.trim();
    while let Some((_, rest)) = split(title) {
        title = rest;
    }
    (!title.is_empty()).then(|| format!("[{category}] {title}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_starts_with_exactly_one_known_category() {
        for category in CATEGORIES {
            assert_eq!(has_category(&format!("[{category}] Crash")), Ok(()));
        }
        for title in ["[BUG] [x] is not ticked", " [BUG] Crash "] {
            assert_eq!(has_category(title), Ok(()), "{title}");
        }
        for title in [
            "Crash",
            "BUG: Crash",
            "[CRASH] On save",
            "[bug] Crash",
            "[BUG]Crash",
            "[BUG]",
            "[BUG] ",
            "[BUG] [DESIGN] Crash",
            "Crash [BUG]",
        ] {
            let refused = has_category(title).expect_err(title);
            for category in CATEGORIES {
                assert!(refused.contains(&format!("[{category}]")), "{refused}");
            }
        }
    }

    #[test]
    fn a_refusal_names_all_that_is_missing() {
        let labels = ["ui".to_owned()];
        let refused = follows(Some("Crash"), Some(&labels)).unwrap_err();
        assert!(refused.contains("[BUG]") && refused.contains("priority: high"));
        assert_eq!(follows(None, None), Ok(()));
    }

    #[test]
    fn only_the_lowest_priority_needs_a_reason() {
        for (label, needs) in [
            ("priority: high", false),
            ("priority: medium", false),
            ("priority: low", true),
            ("Priority: Low", true),
        ] {
            let labels = ["bug".to_owned(), label.to_owned()];
            assert_eq!(low_has_reason(&labels, None).is_err(), needs, "{label}");
            assert_eq!(low_has_reason(&labels, Some(" ")).is_err(), needs);
            assert_eq!(low_has_reason(&labels, Some("Waits for #5.")), Ok(()));
        }
    }

    #[test]
    fn the_label_follows_the_category() {
        let after = |title: &str, labels: &[&str]| {
            matching(title, labels.iter().map(|it| it.to_string()).collect())
        };
        for category in CATEGORIES {
            let labels = after(&format!("[{category}] x"), &["enhancement", "bug", "ui"]);
            assert_eq!(labels, [label_of(category).as_str(), "ui"], "{category}");
        }
        assert_eq!(after("[DOCS] x", &[]), ["documentation"]);
        assert_eq!(after("[BUG] x", &["ui", "Bug"]), ["Bug", "ui"]);
        assert_eq!(after("Crash", &["design", "bug"]), ["design", "bug"]);
    }

    #[test]
    fn a_title_reads_without_its_category() {
        assert_eq!(untitled("[BUG] Crash"), "Crash");
        for title in ["Crash", "[x] Crash", "[BUG]"] {
            assert_eq!(untitled(title), title);
        }
    }

    #[test]
    fn a_category_goes_in_front_once() {
        for title in ["Crash", " Crash ", "[BUG] Crash", "[design] [BUG]Crash"] {
            assert_eq!(titled("BUG", title).as_deref(), Some("[BUG] Crash"));
        }
        assert_eq!(titled("bug", "Crash").as_deref(), Some("[BUG] Crash"));
        assert_eq!(titled("CRASH", "On save"), None);
        assert_eq!(titled("BUG", " [BUG] "), None);
    }

    #[test]
    fn the_rules_explain_each_category_and_priority() {
        let explained: Vec<&str> = issue_rules!()
            .lines()
            .filter_map(|line| line.strip_prefix("- ")?.split_once(": "))
            .map(|(name, _)| name)
            .collect();
        let priorities = PRIORITIES.map(|label| label.trim_start_matches("priority: "));
        assert_eq!(explained, [&CATEGORIES[..], &priorities[..]].concat());
    }
}
