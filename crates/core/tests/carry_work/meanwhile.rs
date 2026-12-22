//! What the owner and their programs do around a landing, which its files alone do not show.

use super::*;

/// Node opens files so that they can be deleted under it.
#[cfg(windows)]
#[tokio::test]
async fn a_file_a_program_can_still_write_to_is_given_back() {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_ALL: u32 = 7;
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
    let before = files(&session);
    for path in ["readme.md", "here.txt"] {
        let mut held = std::fs::File::options()
            .append(true)
            .share_mode(SHARE_ALL)
            .open(session.join(path))
            .unwrap();
        let refused = devices
            .land(&work, &devices.pc, back(&session, &last))
            .await;
        assert!(refused.is_err(), "{path}");
        assert_eq!(files(&session), before, "{path}");
        held.write_all(b"the owner's\n").unwrap();
        drop(held);
        assert!(files(&session)[path].ends_with(b"the owner's\n"), "{path}");
        write(&session, path, &before[path]);
    }
}
