use std::fmt;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    Item, ItemBody, ItemId, SessionId, ThreadId, ThreadMeta, ThreadStatus, ToolResult, TurnId,
    Usage,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadEvent {
    /// Replaces the item with that id. A new one goes to the end, but before the queued messages
    /// there, which so stay last in the order they go out; a new queued message goes after them.
    Upsert {
        item: Item,
    },
    Removed {
        item_id: ItemId,
    },
    /// A queued message changed its place: it now comes just before `before`, or last.
    Moved {
        item_id: ItemId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        before: Option<ItemId>,
    },
    TextDelta {
        item_id: ItemId,
        field: DeltaField,
        text: String,
    },
    TurnStarted {
        turn_id: TurnId,
    },
    TurnEnded {
        turn_id: TurnId,
        outcome: TurnOutcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        usage: Option<Usage>,
    },
    Status {
        status: ThreadStatus,
    },
    Meta {
        meta: ThreadMeta,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DeltaField {
    /// The text of an `AssistantText` or `Thinking` item.
    Text,
    /// The output of a tool step's `Command` result.
    Output,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadState {
    pub seq: u64,
    pub items: Vec<Item>,
    pub status: ThreadStatus,
    pub meta: ThreadMeta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    Gap { expected: u64, got: u64 },
    UnknownItem(ItemId),
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gap { expected, got } => {
                write!(f, "event {got} arrived but {expected} was expected")
            }
            Self::UnknownItem(ItemId(id)) => write!(f, "item {id} is not in this thread"),
        }
    }
}

impl std::error::Error for ApplyError {}

impl ThreadState {
    pub fn new() -> Self {
        Self {
            seq: 0,
            items: Vec::new(),
            status: ThreadStatus::Idle,
            meta: ThreadMeta::default(),
        }
    }

    /// `seq` must be `self.seq + 1`. On `Gap` the state is unchanged and the caller must load a fresh snapshot.
    pub fn apply(&mut self, seq: u64, event: &ThreadEvent) -> Result<(), ApplyError> {
        let expected = self.seq + 1;
        if seq != expected {
            return Err(ApplyError::Gap { expected, got: seq });
        }
        self.seq = seq;
        match event {
            ThreadEvent::Upsert { item } => match self.item_mut(&item.id) {
                Some(existing) => *existing = item.clone(),
                None => {
                    let at = if is_queued(item) {
                        self.items.len()
                    } else {
                        self.queue_start()
                    };
                    self.items.insert(at, item.clone());
                }
            },
            ThreadEvent::Removed { item_id } => match self.position(item_id) {
                Some(at) => drop(self.items.remove(at)),
                None => return Err(ApplyError::UnknownItem(item_id.clone())),
            },
            ThreadEvent::Moved { item_id, before } => {
                let Some(from) = self.position(item_id) else {
                    return Err(ApplyError::UnknownItem(item_id.clone()));
                };
                let item = self.items.remove(from);
                let to = match before {
                    Some(before) => match self.position(before) {
                        Some(to) => to,
                        None => {
                            self.items.insert(from, item);
                            return Err(ApplyError::UnknownItem(before.clone()));
                        }
                    },
                    None => self.items.len(),
                };
                self.items.insert(to, item);
            }
            ThreadEvent::TextDelta {
                item_id,
                field,
                text,
            } => {
                let target = self
                    .item_mut(item_id)
                    .and_then(|item| delta_target(&mut item.body, *field));
                match target {
                    Some(target) => target.push_str(text),
                    None => return Err(ApplyError::UnknownItem(item_id.clone())),
                }
            }
            ThreadEvent::TurnStarted { .. } | ThreadEvent::TurnEnded { .. } => {}
            ThreadEvent::Status { status } => self.status = *status,
            ThreadEvent::Meta { meta } => self.meta = meta.clone(),
        }
        Ok(())
    }

    /// Where the queued messages at the end begin.
    fn queue_start(&self) -> usize {
        let queued = self.items.iter().rev().take_while(|item| is_queued(item));
        self.items.len() - queued.count()
    }

    fn position(&self, id: &ItemId) -> Option<usize> {
        // Searched from the end: updates and deltas almost always target the newest items.
        self.items.iter().rposition(|item| item.id == *id)
    }

    fn item_mut(&mut self, id: &ItemId) -> Option<&mut Item> {
        self.position(id).map(|at| &mut self.items[at])
    }
}

impl Default for ThreadState {
    fn default() -> Self {
        Self::new()
    }
}

fn is_queued(item: &Item) -> bool {
    matches!(item.body, ItemBody::UserMessage { queued: true, .. })
}

/// The string a delta to `field` appends to, if `body` has one.
fn delta_target(body: &mut ItemBody, field: DeltaField) -> Option<&mut String> {
    match (field, body) {
        (
            DeltaField::Text,
            ItemBody::AssistantText { text, .. } | ItemBody::Thinking { text, .. },
        ) => Some(text),
        (DeltaField::Output, ItemBody::ToolStep(step)) => {
            let result = step.result.get_or_insert_with(|| ToolResult::Command {
                output: String::new(),
                exit_code: None,
                truncated: false,
            });
            match result {
                ToolResult::Command { output, .. } => Some(output),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Something in a chat the owner may want to hear about; `item_id` names the card it is about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadAlert {
    pub thread_id: ThreadId,
    pub session_id: SessionId,
    pub kind: AlertKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<ItemId>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    Finished,
    Approval,
    Question,
    Plan,
    Failed,
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use serde_json::{Value, json};

    use super::*;
    use crate::{StepStatus, TodoEntry, TodoStatus, ToolKind, ToolStep};

    /// Applies events to a state and keeps every step as a reduce case for the TypeScript port.
    struct Case {
        name: &'static str,
        state: ThreadState,
        steps: Vec<Step>,
    }

    #[derive(Serialize)]
    struct Step {
        before: ThreadState,
        seq: u64,
        event: ThreadEvent,
        after: ThreadState,
        verdict: &'static str,
    }

    impl Case {
        fn new(name: &'static str) -> Self {
            Self {
                name,
                state: ThreadState::new(),
                steps: Vec::new(),
            }
        }

        fn apply(&mut self, seq: u64, event: ThreadEvent) -> Result<(), ApplyError> {
            let before = self.state.clone();
            let result = self.state.apply(seq, &event);
            let verdict = match &result {
                Ok(()) => "ok",
                Err(ApplyError::Gap { .. }) => "gap",
                Err(ApplyError::UnknownItem(_)) => "unknown_item",
            };
            self.steps.push(Step {
                before,
                seq,
                event,
                after: self.state.clone(),
                verdict,
            });
            result
        }

        /// With `UPDATE_GOLDEN=1` writes the steps to `tests/golden/reduce/<name>.json`;
        /// otherwise requires that file to hold them already.
        fn finish(self) {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/golden/reduce")
                .join(format!("{}.json", self.name));
            if std::env::var("UPDATE_GOLDEN").as_deref() == Ok("1") {
                let text = serde_json::to_string_pretty(&self.steps).unwrap();
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, text + "\n").unwrap();
            } else {
                let committed = fs::read_to_string(&path)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok());
                assert!(
                    committed == Some(serde_json::to_value(&self.steps).unwrap()),
                    "{} is out of date: run the tests with UPDATE_GOLDEN=1",
                    path.display()
                );
            }
        }
    }

    fn item(id: &str, body: ItemBody) -> Item {
        Item {
            id: ItemId(id.into()),
            turn_id: Some(TurnId("u1".into())),
            parent_id: None,
            at_ms: 1_766_200_000_000,
            body,
        }
    }

    fn message(id: &str, queued: bool) -> Item {
        item(
            id,
            ItemBody::UserMessage {
                text: id.into(),
                images: vec![],
                mentions: vec![],
                attachments: vec![],
                queued,
                held_back: false,
                worked: None,
            },
        )
    }

    fn ids(state: &ThreadState) -> Vec<&str> {
        state.items.iter().map(|item| item.id.0.as_str()).collect()
    }

    #[test]
    fn queued_messages_stay_last_in_the_order_they_go_out() {
        let mut case = Case::new("queue");
        let upsert = |item: Item| ThreadEvent::Upsert { item };
        let moved = |id: &str, before: Option<&str>| ThreadEvent::Moved {
            item_id: ItemId(id.into()),
            before: before.map(|id| ItemId(id.into())),
        };
        case.apply(1, upsert(message("now", false))).unwrap();
        case.apply(2, upsert(message("a", true))).unwrap();
        case.apply(3, upsert(message("b", true))).unwrap();
        case.apply(4, upsert(message("c", true))).unwrap();
        case.apply(5, upsert(assistant_text("answer", "Yes")))
            .unwrap();
        assert_eq!(ids(&case.state), ["now", "answer", "a", "b", "c"]);

        case.apply(6, moved("c", Some("a"))).unwrap();
        assert_eq!(ids(&case.state), ["now", "answer", "c", "a", "b"]);
        case.apply(7, moved("a", None)).unwrap();
        assert_eq!(ids(&case.state), ["now", "answer", "c", "b", "a"]);
        case.apply(8, moved("b", Some("b"))).unwrap_err();
        case.apply(9, moved("gone", None)).unwrap_err();
        assert_eq!(ids(&case.state), ["now", "answer", "c", "b", "a"]);

        let gone = |id: &str| ThreadEvent::Removed {
            item_id: ItemId(id.into()),
        };
        case.apply(10, gone("b")).unwrap();
        case.apply(11, gone("b")).unwrap_err();
        // The first goes out, and what the agent does next comes after it.
        case.apply(12, upsert(message("c", false))).unwrap();
        case.apply(13, upsert(assistant_text("next", "On it")))
            .unwrap();
        assert_eq!(ids(&case.state), ["now", "answer", "c", "next", "a"]);
        case.finish();
    }

    fn assistant_text(id: &str, text: &str) -> Item {
        item(
            id,
            ItemBody::AssistantText {
                text: text.into(),
                streaming: true,
            },
        )
    }

    fn upsert(item: Item) -> ThreadEvent {
        ThreadEvent::Upsert { item }
    }

    fn delta(id: &str, field: DeltaField, text: &str) -> ThreadEvent {
        ThreadEvent::TextDelta {
            item_id: ItemId(id.into()),
            field,
            text: text.into(),
        }
    }

    #[test]
    fn upsert_appends_a_new_item_and_replaces_an_existing_one_in_place() {
        let mut case = Case::new("upsert_appends_a_new_item_and_replaces_an_existing_one_in_place");
        case.apply(1, upsert(assistant_text("a", "first"))).unwrap();
        case.apply(2, upsert(assistant_text("b", "second")))
            .unwrap();
        case.apply(3, upsert(assistant_text("a", "first, edited")))
            .unwrap();
        assert_eq!(
            case.state.items,
            [
                assistant_text("a", "first, edited"),
                assistant_text("b", "second")
            ]
        );
        assert_eq!(case.state.seq, 3);
        case.finish();
    }

    #[test]
    fn text_delta_appends_to_assistant_text_and_thinking() {
        let mut case = Case::new("text_delta_appends_to_assistant_text_and_thinking");
        case.apply(1, upsert(assistant_text("a", "He"))).unwrap();
        case.apply(2, delta("a", DeltaField::Text, "llo")).unwrap();
        let thinking = ItemBody::Thinking {
            text: "Hm".into(),
            streaming: true,
        };
        case.apply(3, upsert(item("t", thinking))).unwrap();
        case.apply(4, delta("t", DeltaField::Text, "m")).unwrap();
        assert_eq!(case.state.items[0], assistant_text("a", "Hello"));
        assert_eq!(
            case.state.items[1].body,
            ItemBody::Thinking {
                text: "Hmm".into(),
                streaming: true,
            }
        );
        case.finish();
    }

    #[test]
    fn output_delta_appends_to_a_command_result() {
        let mut case = Case::new("output_delta_appends_to_a_command_result");
        let step = ToolStep {
            kind: ToolKind::Command,
            title: "ls".into(),
            detail: None,
            status: StepStatus::Running,
            input: json!({ "command": "ls" }),
            result: None,
            duration_ms: None,
            elapsed_s: None,
        };
        case.apply(1, upsert(item("s", ItemBody::ToolStep(step))))
            .unwrap();
        let result = |case: &Case| match &case.state.items[0].body {
            ItemBody::ToolStep(step) => step.result.clone(),
            other => panic!("not a tool step: {other:?}"),
        };

        case.apply(2, delta("s", DeltaField::Output, "a\n"))
            .unwrap();
        assert_eq!(
            result(&case),
            Some(ToolResult::Command {
                output: "a\n".into(),
                exit_code: None,
                truncated: false,
            })
        );
        case.apply(3, delta("s", DeltaField::Output, "b\n"))
            .unwrap();
        assert_eq!(
            result(&case),
            Some(ToolResult::Command {
                output: "a\nb\n".into(),
                exit_code: None,
                truncated: false,
            })
        );
        case.finish();
    }

    #[test]
    fn apply_reports_a_gap() {
        let mut case = Case::new("apply_reports_a_gap");
        case.state.seq = 4;
        case.state.items.push(assistant_text("a", "kept"));
        let before = case.state.clone();

        let gap = case.apply(6, upsert(assistant_text("b", "skipped")));
        assert_eq!(
            gap,
            Err(ApplyError::Gap {
                expected: 5,
                got: 6
            })
        );
        assert_eq!(
            gap.unwrap_err().to_string(),
            "event 6 arrived but 5 was expected"
        );
        assert_eq!(case.state, before);
        assert_eq!(
            case.apply(4, upsert(assistant_text("b", "repeated"))),
            Err(ApplyError::Gap {
                expected: 5,
                got: 4
            })
        );
        assert_eq!(case.state, before);
        case.finish();
    }

    #[test]
    fn delta_for_an_unknown_item_is_an_error_but_advances_seq() {
        let mut case = Case::new("delta_for_an_unknown_item_is_an_error_but_advances_seq");
        case.apply(1, upsert(assistant_text("a", "kept"))).unwrap();
        let items = case.state.items.clone();

        let unknown = case.apply(2, delta("missing", DeltaField::Text, "lost"));
        assert_eq!(
            unknown,
            Err(ApplyError::UnknownItem(ItemId("missing".into())))
        );
        assert_eq!(
            unknown.unwrap_err().to_string(),
            "item missing is not in this thread"
        );
        assert_eq!(case.state.seq, 2);
        assert_eq!(case.state.items, items);
        case.finish();
    }

    #[test]
    fn delta_on_the_wrong_kind_of_item_is_ignored_like_unknown() {
        let mut case = Case::new("delta_on_the_wrong_kind_of_item_is_ignored_like_unknown");
        let todo = ItemBody::Todo {
            entries: vec![TodoEntry {
                text: "Write the tests".into(),
                status: TodoStatus::InProgress,
            }],
        };
        case.apply(1, upsert(item("todo", todo))).unwrap();
        let items = case.state.items.clone();

        assert_eq!(
            case.apply(2, delta("todo", DeltaField::Text, "lost")),
            Err(ApplyError::UnknownItem(ItemId("todo".into())))
        );
        assert_eq!(case.state.seq, 2);
        assert_eq!(case.state.items, items);

        let step = |result: Option<ToolResult>| {
            ItemBody::ToolStep(ToolStep {
                kind: ToolKind::Command,
                title: "ls".into(),
                detail: None,
                status: StepStatus::Done,
                input: json!({ "command": "ls" }),
                result,
                duration_ms: None,
                elapsed_s: None,
            })
        };
        let bodies = [
            ("diff", step(Some(ToolResult::Diff { files: Vec::new() }))),
            (
                "text",
                step(Some(ToolResult::Text {
                    text: "a".into(),
                    truncated: false,
                })),
            ),
            (
                "error",
                step(Some(ToolResult::Error {
                    message: "failed".into(),
                })),
            ),
            ("step", step(None)),
            ("a", assistant_text("a", "kept").body),
        ];
        for (id, body) in bodies {
            let seq = case.state.seq + 1;
            case.apply(seq, upsert(item(id, body))).unwrap();
        }
        let items = case.state.items.clone();
        let deltas = [
            ("diff", DeltaField::Output),
            ("text", DeltaField::Output),
            ("error", DeltaField::Output),
            ("step", DeltaField::Text),
            ("a", DeltaField::Output),
        ];
        for (id, field) in deltas {
            let seq = case.state.seq + 1;
            assert_eq!(
                case.apply(seq, delta(id, field, "lost")),
                Err(ApplyError::UnknownItem(ItemId(id.into())))
            );
            assert_eq!(case.state.seq, seq);
            assert_eq!(case.state.items, items);
        }
        case.finish();
    }

    #[test]
    fn status_and_meta_replace_the_current_values() {
        let mut case = Case::new("status_and_meta_replace_the_current_values");
        case.apply(
            1,
            ThreadEvent::Status {
                status: ThreadStatus::Running,
            },
        )
        .unwrap();
        assert_eq!(case.state.status, ThreadStatus::Running);

        let first = ThreadMeta {
            model: Some("opus".into()),
            ..ThreadMeta::default()
        };
        case.apply(
            2,
            ThreadEvent::Meta {
                meta: first.clone(),
            },
        )
        .unwrap();
        assert_eq!(case.state.meta, first);
        let second = ThreadMeta {
            effort: Some("high".into()),
            ..ThreadMeta::default()
        };
        case.apply(
            3,
            ThreadEvent::Meta {
                meta: second.clone(),
            },
        )
        .unwrap();
        assert_eq!(case.state.meta, second);
        case.finish();
    }

    #[test]
    fn turn_events_do_not_change_items() {
        let mut case = Case::new("turn_events_do_not_change_items");
        case.apply(1, upsert(assistant_text("a", "kept"))).unwrap();
        let items = case.state.items.clone();

        let turn_id = TurnId("u1".into());
        case.apply(
            2,
            ThreadEvent::TurnStarted {
                turn_id: turn_id.clone(),
            },
        )
        .unwrap();
        let usage = Usage {
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: None,
            duration_ms: 1200,
        };
        let ended = ThreadEvent::TurnEnded {
            turn_id,
            outcome: TurnOutcome::Completed,
            usage: Some(usage),
        };
        case.apply(3, ended).unwrap();
        assert_eq!(case.state.items, items);
        assert_eq!(case.state.seq, 3);
        case.finish();
    }
}
