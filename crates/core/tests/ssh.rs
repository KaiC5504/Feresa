//! A host's folders and files, over the SFTP server that comes with Git in place of a host.

#[path = "common/lab.rs"]
mod lab;

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_core::CoreConfig;
use feresa_protocol::*;
use feresa_testing::{look_again, until};
use lab::{Client, Lab};

const HOST: &str = "vps";

fn served_by_git(config: &mut CoreConfig) {
    let server = std::env::var_os("ProgramFiles")
        .map(|programs| PathBuf::from(programs).join(r"Git\usr\lib\ssh\sftp-server.exe"))
        .filter(|server| server.is_file())
        .expect("Git for Windows is installed for all users");
    config.ssh.file_server = Some(server);
}

/// The folder as the server names it: `/c/Users/me`.
fn there(path: &Path) -> String {
    let path = dunce::canonicalize(path).unwrap();
    let path = path.to_str().unwrap().replace('\\', "/");
    let (drive, rest) = path.split_once(':').unwrap();
    format!("/{}{rest}", drive.to_lowercase())
}

async fn folder(client: &mut Client, path: &str) -> SshFolder {
    client
        .call::<SshFolderGet>(SshFolderParams {
            host: HOST.into(),
            path: Some(path.into()),
        })
        .await
        .unwrap()
}

async fn file(client: &mut Client, path: String) -> Result<SshFile, RpcError> {
    let host = HOST.into();
    client
        .call::<SshFileGet>(SshPathParams { host, path })
        .await
}

async fn save(client: &mut Client, path: String) {
    let host = HOST.into();
    client
        .call::<SshSave>(SshPathParams { host, path })
        .await
        .unwrap();
}

async fn send(
    client: &mut Client,
    folder: &str,
    paths: &[&Path],
    replace: bool,
) -> Result<SshSent, RpcError> {
    client
        .call::<SshSend>(SshSendParams {
            host: HOST.into(),
            folder: folder.into(),
            paths: paths.iter().map(|p| p.to_str().unwrap().into()).collect(),
            replace,
        })
        .await
}

async fn all_ended(client: &mut Client) {
    while !client
        .call::<SshTransfers>(Empty {})
        .await
        .unwrap()
        .is_empty()
    {
        look_again().await;
    }
}

/// Stops the one transfer there is, once part of its file has arrived.
async fn stop_under_way(client: &mut Client) {
    let id = loop {
        let under_way = client.call::<SshTransfers>(Empty {}).await.unwrap();
        assert_eq!(under_way.len(), 1);
        if under_way[0].done > 0 {
            break under_way[0].id.clone();
        }
        look_again().await;
    };
    client
        .call::<SshTransferStop>(SshTransferParams { id })
        .await
        .unwrap();
    all_ended(client).await;
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Bytes in which a chunk that is lost, doubled or misplaced shows.
fn counted(len: usize) -> Vec<u8> {
    (0u32..).flat_map(u32::to_le_bytes).take(len).collect()
}

#[tokio::test]
async fn a_folder_lists_its_folders_first() {
    let lab = Lab::with(served_by_git).await;
    let host = feresa_testing::tempdir().unwrap();
    for name in ["src", "Apps"] {
        fs::create_dir(host.path().join(name)).unwrap();
    }
    fs::write(host.path().join("notes.md"), "hello").unwrap();
    fs::write(host.path().join(".env"), "").unwrap();
    fs::write(host.path().join("\u{4e2d}.txt"), "").unwrap();
    let mut client = lab.client().await;

    let at = there(host.path());
    let shown = folder(&mut client, &at).await;
    assert_eq!(shown.path, at);
    let entries: Vec<_> = shown
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.folder, entry.size))
        .collect();
    assert_eq!(
        entries,
        [
            ("Apps", true, None),
            ("src", true, None),
            (".env", false, Some(0)),
            ("notes.md", false, Some(5)),
            ("\u{4e2d}.txt", false, Some(0)),
        ]
    );

    let home = client
        .call::<SshFolderGet>(SshFolderParams {
            host: HOST.into(),
            path: None,
        })
        .await
        .unwrap();
    assert!(home.path.starts_with('/'), "{}", home.path);

    let gone = client
        .call::<SshFolderGet>(SshFolderParams {
            host: HOST.into(),
            path: Some(format!("{at}/none")),
        })
        .await
        .unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);
    lab.stop().await;
}

#[tokio::test]
async fn a_very_full_folder_says_how_much_it_leaves_out() {
    let lab = Lab::with(served_by_git).await;
    let host = feresa_testing::tempdir().unwrap();
    for n in 0..2_003 {
        fs::write(host.path().join(format!("{n:04}")), "").unwrap();
    }
    let mut client = lab.client().await;
    let shown = folder(&mut client, &there(host.path())).await;
    assert_eq!((shown.entries.len(), shown.left_out), (2_000, 3));
    lab.stop().await;
}

#[tokio::test]
async fn a_file_shows_as_what_it_is() {
    let lab = Lab::with(served_by_git).await;
    let host = feresa_testing::tempdir().unwrap();
    let png = [&b"\x89PNG\r\n\x1a\n"[..], &[0; 40]].concat();
    let long = "a line of text\n".repeat(20_000);
    fs::write(host.path().join("long.log"), &long).unwrap();
    fs::write(host.path().join("a.png"), &png).unwrap();
    fs::write(host.path().join("a.bin"), [1, 0, 2]).unwrap();
    let huge = fs::File::create(host.path().join("huge.log")).unwrap();
    fs::write(host.path().join("huge.log"), "x".repeat(40_000)).unwrap();
    huge.set_len(3 * 1024 * 1024).unwrap();
    let mut client = lab.client().await;
    let at = there(host.path());

    assert_eq!(
        file(&mut client, format!("{at}/long.log")).await.unwrap(),
        SshFile::Text {
            size: long.len() as u64,
            text: long,
        }
    );
    assert_eq!(
        file(&mut client, format!("{at}/a.png")).await.unwrap(),
        SshFile::Picture {
            media_type: "image/png".into(),
            data: BASE64.encode(&png),
            size: 48,
        }
    );
    assert_eq!(
        file(&mut client, format!("{at}/a.bin")).await.unwrap(),
        SshFile::Other { size: 3 }
    );
    assert_eq!(
        file(&mut client, format!("{at}/huge.log")).await.unwrap(),
        SshFile::TooBig {
            size: 3 * 1024 * 1024
        }
    );
    let gone = file(&mut client, format!("{at}/none")).await.unwrap_err();
    assert_eq!(gone.message, "none is not on vps any more.");
    lab.stop().await;
}

#[tokio::test]
async fn a_saved_file_is_whole_and_replaces_nothing() {
    let lab = Lab::with(served_by_git).await;
    let host = feresa_testing::tempdir().unwrap();
    let bytes = counted(5_000_001);
    fs::write(host.path().join("data.bin"), &bytes).unwrap();
    fs::write(host.path().join("empty"), "").unwrap();
    let downloads = lab.dir.path().join("downloads");
    fs::create_dir(&downloads).unwrap();
    fs::write(downloads.join("data.bin"), "the owner's").unwrap();
    let mut client = lab.client().await;
    let at = there(host.path());

    save(&mut client, format!("{at}/data.bin")).await;
    save(&mut client, format!("{at}/empty")).await;
    all_ended(&mut client).await;
    assert_eq!(names(&downloads), ["data (2).bin", "data.bin", "empty"]);
    assert!(fs::read(downloads.join("data (2).bin")).unwrap() == bytes);
    assert_eq!(
        fs::read_to_string(downloads.join("data.bin")).unwrap(),
        "the owner's"
    );
    lab.stop().await;
}

#[tokio::test]
async fn a_sent_file_replaces_one_only_when_that_is_agreed() {
    let lab = Lab::with(served_by_git).await;
    let (host, here) = (
        feresa_testing::tempdir().unwrap(),
        feresa_testing::tempdir().unwrap(),
    );
    let bytes = counted(5_000_001);
    let (new, known) = (here.path().join("new.bin"), here.path().join("known.txt"));
    fs::write(&new, &bytes).unwrap();
    fs::write(&known, "the new one").unwrap();
    fs::write(host.path().join("known.txt"), "the old one").unwrap();
    let mut client = lab.client().await;
    let at = there(host.path());

    let sent = send(&mut client, &at, &[&new, &known], false)
        .await
        .unwrap();
    assert_eq!(sent.there, ["known.txt"]);
    all_ended(&mut client).await;
    assert_eq!(names(host.path()), ["known.txt"], "nothing is sent yet");
    assert_eq!(
        fs::read_to_string(host.path().join("known.txt")).unwrap(),
        "the old one"
    );

    let sent = send(&mut client, &at, &[&new, &known], true).await.unwrap();
    assert!(sent.there.is_empty());
    all_ended(&mut client).await;
    assert_eq!(names(host.path()), ["known.txt", "new.bin"]);
    assert!(fs::read(host.path().join("new.bin")).unwrap() == bytes);
    assert_eq!(
        fs::read_to_string(host.path().join("known.txt")).unwrap(),
        "the new one"
    );

    let refused = send(&mut client, &at, &[here.path()], false).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::BadRequest);
    lab.stop().await;
}

#[tokio::test]
async fn a_stopped_transfer_leaves_nothing_behind() {
    let lab = Lab::with(served_by_git).await;
    let (host, here) = (
        feresa_testing::tempdir().unwrap(),
        feresa_testing::tempdir().unwrap(),
    );
    let big = here.path().join("big.bin");
    fs::File::create(&big)
        .unwrap()
        .set_len(4 * 1024 * 1024 * 1024)
        .unwrap();
    fs::write(host.path().join("big.bin"), "the old one").unwrap();
    let mut client = lab.client().await;
    send(&mut client, &there(host.path()), &[&big], true)
        .await
        .unwrap();
    stop_under_way(&mut client).await;
    // A slow host is still taking in what was sent when the transfer is told as stopped.
    until("the part is gone", || names(host.path()) == ["big.bin"]).await;
    assert_eq!(
        fs::read_to_string(host.path().join("big.bin")).unwrap(),
        "the old one"
    );

    save(&mut client, format!("{}/big.bin", there(here.path()))).await;
    stop_under_way(&mut client).await;
    assert!(names(&lab.dir.path().join("downloads")).is_empty());
    lab.stop().await;
}

/// `cmd` greets and then waits, as a host does whose `.bashrc` prints something.
#[tokio::test]
async fn a_host_that_talks_as_it_signs_in_says_so() {
    let lab = Lab::with(|config| {
        config.ssh.file_server = Some(std::env::var_os("ComSpec").unwrap().into());
    })
    .await;
    let mut client = lab.client().await;
    // Twice, as the first may not leave the host held.
    for _ in 0..2 {
        let home = SshFolderParams {
            host: HOST.into(),
            path: None,
        };
        let refused = client.call::<SshFolderGet>(home).await.unwrap_err();
        assert!(
            refused
                .message
                .starts_with("vps writes something as it signs in"),
            "{}",
            refused.message
        );
    }
    lab.stop().await;
}

/// Signs in with the PC's own `ssh`, at an address where nothing answers.
#[tokio::test]
async fn a_host_that_does_not_answer_says_so_in_both_places() {
    let lab = Lab::with(|config| {
        let settings = &config.ssh.settings;
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(
            settings,
            "Host vps\n  HostName 127.0.0.1\n  Port 1\nHost *\n  User me\n",
        )
        .unwrap();
    })
    .await;
    let mut client = lab.client().await;
    assert_eq!(client.call::<SshHosts>(Empty {}).await.unwrap(), [HOST]);

    let refused = client
        .call::<SshFolderGet>(SshFolderParams {
            host: HOST.into(),
            path: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.message, "vps does not answer.");

    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let terminal = client
        .call::<TerminalCreate>(TerminalCreateParams {
            session_id: session.id.clone(),
            host: Some(HOST.into()),
            run: None,
        })
        .await
        .unwrap();
    assert_eq!(
        (terminal.title.as_str(), terminal.host.as_deref()),
        (HOST, Some(HOST))
    );
    loop {
        let attach = client
            .call::<AttachTerminal>(TerminalAttachParams {
                terminal_id: terminal.id.clone(),
            })
            .await
            .unwrap();
        if attach.scrollback.contains("127.0.0.1 port 1") {
            break;
        }
        look_again().await;
    }

    let option = client
        .call::<TerminalCreate>(TerminalCreateParams {
            session_id: session.id.clone(),
            host: Some("-oProxyCommand=calc".into()),
            run: None,
        })
        .await;
    assert_eq!(option.unwrap_err().code, ErrorCode::BadRequest);

    let lab = lab.restart().await;
    let mut client = lab.client().await;
    let kept = client
        .call::<TerminalList>(TerminalListParams {
            session_id: session.id,
        })
        .await
        .unwrap();
    let kept: Vec<_> = kept.iter().map(|t| (&t.id, t.host.as_deref())).collect();
    assert_eq!(kept, [(&terminal.id, Some(HOST))]);
    lab.stop().await;
}
