//! What every issue Claude writes carries, from a chat or for the New issue page: a category in
//! front of its title, the label of that category, one priority, and `rare` for the rare ones.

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

pub(crate) const LOW: &str = PRIORITIES[2];
/// Folds an issue away under the others in the window's list (`RARE` in `github/lists.ts`).
pub(crate) const RARE: &str = "rare";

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

/// Holds Claude to its reason for the lowest priority, as it gave that too easily. The answer is the
/// labels with `rare` among them exactly when the reason is that.
pub(crate) fn reasoned(
    labels: Vec<String>,
    why_low: Option<&str>,
    why_rare: Option<&str>,
) -> Result<Vec<String>, String> {
    let said = |why: Option<&str>| why.is_some_and(|why| !why.trim().is_empty());
    let rare = said(why_rare);
    if rare && !is_low(&labels) {
        return Err(format!(
            "why_rare goes only with {LOW:?}: give that priority in the same call."
        ));
    }
    if !rare && is_rare(&labels) {
        return Err(format!(
            "The label {RARE:?} is only for what is truly rare in normal use. Say what makes it so in why_rare, or leave the label out."
        ));
    }
    if is_low(&labels) && !rare && !said(why_low) {
        return Err(format!(
            "{LOW:?} is only for what is truly rare in normal use or waits for something else. Say in why_rare what makes it rare or in why_low what it waits for, or take the priority above it."
        ));
    }
    Ok(with_rare(rare, labels))
}

/// Why Claude may file what it found itself rather than fix it, and what each means.
pub(crate) const LEFT_BECAUSE: [(&str, &str); 5] = [
    ("other_part", "it is outside what this session changes"),
    (
        "big",
        "the fix alone is more work than the whole task you were given, or two tries at it failed",
    ),
    (
        "owner_decides",
        "it needs the owner's choice, such as a look",
    ),
    (
        "waits",
        "for something that is not there yet, such as a device or another issue",
    ),
    (
        RARE_BUT_SERIOUS,
        "rare, and could lose data, open a security hole, charge wrongly or not be undone",
    ),
];
const RARE_BUT_SERIOUS: &str = "rare_but_serious";

/// Holds Claude to fixing what belongs to its work, as filing it is the easier way out. The answer
/// is the issue's text with the reason under it, for the owner to judge.
pub(crate) fn left_for_later(
    body: &str,
    because: Option<&str>,
    why: Option<&str>,
    rare: bool,
) -> Result<String, String> {
    let why = why.map(str::trim).filter(|why| !why.is_empty());
    let known = because.filter(|it| LEFT_BECAUSE.iter().any(|(name, _)| name == it));
    let (Some(because), Some(why)) = (known, why) else {
        let reasons = LEFT_BECAUSE.map(|(name, means)| format!("{name} ({means})"));
        return Err(format!(
            "Not filed. Fix it now if it is in the part you are changing, can happen in normal use and is small, also when nobody named it. Otherwise give left_because, one of {}, and the facts in why_not_now.",
            reasons.join(", ")
        ));
    };
    if rare && because != RARE_BUT_SERIOUS {
        return Err(format!(
            "Not filed. A rare problem is filed only with left_because {RARE_BUT_SERIOUS:?}, when it could lose data, open a security hole, charge wrongly or not be undone. Any other rare one is a line in your report."
        ));
    }
    Ok(format!(
        "{}\n\n**Why it was not fixed right away:** {why}",
        body.trim_end()
    ))
}

pub(crate) fn with_rare(rare: bool, mut labels: Vec<String>) -> Vec<String> {
    labels.retain(|label| !label.eq_ignore_ascii_case(RARE));
    if rare {
        labels.push(RARE.to_owned());
    }
    labels
}

pub(crate) fn is_rare(labels: &[String]) -> bool {
    labels.iter().any(|label| label.eq_ignore_ascii_case(RARE))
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

fn category_of(label: &str) -> Option<&'static str> {
    CATEGORIES
        .into_iter()
        .find(|category| label_of(category).eq_ignore_ascii_case(label.trim()))
}

/// Whether the label says what an issue is, which only its title's category decides.
pub(crate) fn says_category(label: &str) -> bool {
    let label = label.trim();
    label.eq_ignore_ascii_case(ENHANCEMENT) || category_of(label).is_some()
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

/// Whether Feresa gives the label itself: it says the category, the priority or that it is rare.
pub(crate) fn is_set_by_feresa(label: &str) -> bool {
    says_category(label) || is_priority(label) || label.trim().eq_ignore_ascii_case(RARE)
}

pub(crate) fn is_priority(label: &str) -> bool {
    PRIORITIES.iter().any(|it| it.eq_ignore_ascii_case(label))
}

/// The labels with this priority in place of any other. Only the lowest one can be rare; `rare` left
/// out keeps what an issue of that priority says already.
pub(crate) fn with_priority(
    priority: &str,
    rare: Option<bool>,
    mut labels: Vec<String>,
) -> Vec<String> {
    let rare = priority.eq_ignore_ascii_case(LOW) && rare.unwrap_or_else(|| is_rare(&labels));
    labels.retain(|label| !is_priority(label));
    labels.push(priority.to_owned());
    with_rare(rare, labels)
}

/// The title and the labels once the owner ticked or unticked one: there is one priority, only the
/// lowest can be rare, and where the title says the category, that one's label goes with it.
/// `titled` is off for a pull request, whose title says none.
pub(crate) fn ticked(
    title: &str,
    mut labels: Vec<String>,
    name: &str,
    on: bool,
    titled: bool,
) -> (String, Vec<String>) {
    let mut title = title.to_owned();
    if titled
        && split(&title).is_some()
        && let Some(category) = category_of(name)
    {
        if on {
            title = self::titled(category, &title).unwrap_or(title);
        }
        let labels = matching(&title, labels);
        return (title, labels);
    }
    if on && is_priority(name) {
        return (title, with_priority(name, None, labels));
    }
    let prioritised = labels.iter().any(|label| is_priority(label));
    if on && name.eq_ignore_ascii_case(RARE) && prioritised {
        return (title, with_priority(LOW, Some(true), labels));
    }
    labels.retain(|label| !label.eq_ignore_ascii_case(name));
    if on {
        labels.push(name.to_owned());
    } else if is_priority(name) {
        labels = with_rare(false, labels);
    }
    if titled {
        labels = matching(&title, labels);
    }
    (title, labels)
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
    fn a_ticked_label_keeps_to_the_rules() {
        let of = |names: &[&str]| -> Vec<String> { names.iter().map(|&n| n.into()).collect() };
        let after = |title: &str, labels: &[&str], name: &str, on, titled| {
            let (title, labels) = ticked(title, of(labels), name, on, titled);
            (title, labels.join(", "))
        };
        let tick = |title, labels: &[&str], name| after(title, labels, name, true, true);
        let untick = |title, labels: &[&str], name| after(title, labels, name, false, true);
        let is = |title: &str, labels: &str| (title.to_owned(), labels.to_owned());

        let labels = ["feature", "priority: low", "rare", "ui"];
        assert_eq!(
            tick("[FEATURE] A", &labels, "priority: high"),
            is("[FEATURE] A", "feature, ui, priority: high")
        );
        assert_eq!(
            untick("[FEATURE] A", &labels, "priority: low"),
            is("[FEATURE] A", "feature, ui")
        );
        assert_eq!(
            tick("[BUG] A", &["bug", "priority: high"], "rare"),
            is("[BUG] A", "bug, priority: low, rare")
        );
        assert_eq!(
            tick("[FEATURE] A", &labels, "documentation"),
            is("[DOCS] A", "documentation, priority: low, rare, ui")
        );
        assert_eq!(
            untick("[BUG] A", &["bug", "ui"], "bug"),
            is("[BUG] A", "bug, ui")
        );
        assert_eq!(tick("[BUG] A", &["bug"], "ui"), is("[BUG] A", "bug, ui"));
        assert_eq!(
            tick("[BUG] A", &["bug"], "enhancement"),
            is("[BUG] A", "bug")
        );
        assert_eq!(
            untick("[BUG] A", &["bug", "UI"], "ui"),
            is("[BUG] A", "bug")
        );

        // Without a category in the title, and on a pull request, a category is a label like others.
        assert_eq!(tick("A", &["bug"], "feature"), is("A", "bug, feature"));
        assert_eq!(untick("A", &["bug"], "bug"), is("A", ""));
        assert_eq!(tick("A", &["ui"], "rare"), is("A", "ui, rare"));
        assert_eq!(
            after("[BUG] A", &["bug"], "feature", true, false),
            is("[BUG] A", "bug, feature")
        );
    }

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
            let labels = vec!["bug".to_owned(), label.to_owned()];
            let after = |why_low, why_rare| reasoned(labels.clone(), why_low, why_rare);
            assert_eq!(after(None, None).is_err(), needs, "{label}");
            assert_eq!(after(Some(" "), Some(" ")).is_err(), needs);
            assert_eq!(after(Some("Waits for #5."), None), Ok(labels.clone()));
            assert_eq!(after(None, Some("Takes a full disk.")).is_ok(), needs);
        }
    }

    #[test]
    fn an_issue_is_rare_only_by_its_reason_and_only_at_the_lowest_priority() {
        let names =
            |list: &[&str]| -> Vec<String> { list.iter().map(|it| it.to_string()).collect() };
        let low = names(&["bug", LOW]);
        let rare = names(&["bug", LOW, RARE]);
        assert_eq!(
            reasoned(low.clone(), None, Some("A full disk.")),
            Ok(rare.clone())
        );
        assert_eq!(
            reasoned(rare.clone(), None, Some("A full disk.")),
            Ok(rare.clone())
        );
        let refused = reasoned(rare.clone(), Some("Waits for #5."), None).unwrap_err();
        assert!(refused.contains("why_rare"), "{refused}");

        assert_eq!(with_priority(LOW, Some(true), low.clone()), rare);
        assert_eq!(with_priority(LOW, Some(false), rare.clone()), low);
        assert_eq!(with_priority(LOW, None, rare.clone()), rare);
        let high = names(&["bug", "priority: high"]);
        assert_eq!(with_priority("priority: high", Some(true), rare), high);
    }

    #[test]
    fn what_claude_found_is_filed_only_with_a_reason_to_leave_it() {
        let filed = |because, why, rare| left_for_later("Steps.\n", because, why, rare);
        for (because, _) in LEFT_BECAUSE {
            let rare = because == RARE_BUT_SERIOUS;
            assert_eq!(
                filed(Some(because), Some(" In the phone's app. "), rare).as_deref(),
                Ok("Steps.\n\n**Why it was not fixed right away:** In the phone's app."),
                "{because}"
            );
            assert!(filed(Some(because), Some("x"), false).is_ok(), "{because}");
            assert_eq!(
                filed(Some(because), Some("x"), true).is_ok(),
                rare,
                "{because}"
            );
            for why in [None, Some(" ")] {
                assert!(filed(Some(because), why, rare).is_err(), "{because}");
            }
        }
        for because in [None, Some(""), Some("not_asked_for")] {
            let refused = filed(because, Some("The issue does not name it."), false).unwrap_err();
            assert!(refused.contains("Fix it now"), "{refused}");
        }
    }

    #[test]
    fn the_guide_gives_every_reason_to_leave_something() {
        let guide = include_str!("guides/issues.md");
        for (because, _) in LEFT_BECAUSE {
            assert!(guide.contains(&format!("\n- {because}: ")), "{because}");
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
