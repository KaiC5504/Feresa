//! What every issue Claude writes carries, from a chat or for the New issue page: a category in
//! front of its title, its type and one priority.

use feresa_protocol::PRIORITIES;

/// What the categories and priorities mean, for Claude wherever it writes an issue. A macro, as
/// `concat!` takes no constant.
macro_rules! issue_rules {
    () => {
        include_str!("guides/issue_rules.md")
    };
}
pub(crate) use issue_rules;

/// Finer than the labels, and what a title starts with in square brackets.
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

/// GitHub's own labels that say what an issue is.
const TYPES: [&str; 4] = ["bug", "enhancement", "documentation", "question"];

/// What an issue of Claude's lacks to say what it is and how soon it should be done.
pub(crate) fn type_and_priority(labels: &[String]) -> Result<(), String> {
    let count = |known: &[&str]| {
        let is_known = |label: &&String| known.iter().any(|k| k.eq_ignore_ascii_case(label));
        labels.iter().filter(is_known).count()
    };
    if count(&TYPES) > 0 && count(&PRIORITIES) == 1 {
        return Ok(());
    }
    Err(format!(
        "An issue's labels must have its type, one of {TYPES:?}, and exactly one priority of {PRIORITIES:?}."
    ))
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

/// Refuses a title of Claude's that does not start with exactly one category.
pub(crate) fn has_category(title: &str) -> Result<(), String> {
    if let Some((category, rest)) = split(title)
        && !rest.is_empty()
        && split(rest).is_none()
        && title.trim() == format!("[{category}] {rest}")
    {
        return Ok(());
    }
    let choices = CATEGORIES.map(|category| format!("[{category}]"));
    Err(format!(
        "An issue's title must start with exactly one category, as in \"[BUG] The list jumps\". The categories are {}.",
        choices.join(", ")
    ))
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
