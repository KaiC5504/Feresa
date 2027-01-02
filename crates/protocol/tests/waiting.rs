use feresa_protocol::{BackgroundTask, TaskEnd, TaskKind, TaskOutcome, ThreadMeta, WakeUp};

fn task(kind: TaskKind, name: &str) -> BackgroundTask {
    BackgroundTask {
        id: name.into(),
        kind,
        name: name.into(),
        detail: None,
        by_subagent: false,
        for_good: false,
        item_id: None,
        started_ms: 1_000,
        ended: None,
    }
}

fn runs(tasks: Vec<BackgroundTask>) -> ThreadMeta {
    ThreadMeta {
        background_tasks: tasks,
        ..ThreadMeta::default()
    }
}

fn what(meta: &ThreadMeta) -> Option<String> {
    meta.waiting().and_then(|waiting| waiting.what)
}

#[test]
fn whatever_ends_by_itself_is_waited_for() {
    for kind in [TaskKind::Command, TaskKind::Monitor, TaskKind::Other] {
        let mut meta = runs(vec![task(kind, "Build it")]);
        assert_eq!(meta.waits_for(), 1, "{kind:?}");
        assert_eq!(what(&meta).as_deref(), Some("Build it"));
        meta.background_tasks[0].for_good = true;
        assert_eq!((meta.waits_for(), meta.waiting()), (0, None), "{kind:?}");
        meta.background_tasks[0].for_good = false;
        meta.background_tasks[0].ended = Some(TaskEnd {
            outcome: TaskOutcome::Done,
            at_ms: 2_000,
        });
        assert_eq!((meta.waits_for(), meta.waiting()), (0, None), "{kind:?}");
    }
}

#[test]
fn a_wait_is_named_by_agents_then_the_newest_command_then_the_next_wake_up() {
    let wake_up = |id: &str, at_ms| WakeUp {
        id: id.into(),
        prompt: "Look again".into(),
        at_ms,
        repeats: false,
    };
    let mut meta = runs(Vec::new());
    meta.wake_ups = vec![wake_up("b", 9_000), wake_up("a", 5_000)];
    let waiting = meta.waiting().unwrap();
    assert_eq!((waiting.what, waiting.until_ms), (None, Some(5_000)));
    assert_eq!(meta.waits_for(), 2);

    meta.background_tasks = vec![
        task(TaskKind::Command, "Build"),
        task(TaskKind::Command, "Test"),
    ];
    assert_eq!(what(&meta).as_deref(), Some("Test"));
    assert_eq!(meta.waiting().unwrap().until_ms, None);
    meta.background_agents = 2;
    assert_eq!(what(&meta).as_deref(), Some("2 agents"));

    assert!(meta.stop_background(3_000));
    assert_eq!((meta.waits_for(), meta.waiting()), (0, None));
}
