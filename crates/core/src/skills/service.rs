//! The `Keeper` as a Windows service. Claude and every other program run with the owner's own rights, so what they must
//! not be able to do by themselves is done by a program that has more, and that only says yes to the right PIN.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_service::{
    Rights, Runs, Service, ask_admin, connect, folder_in_programs, make_private, once_free, stopped,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{sleep, timeout};

use super::keeper::{Ask, Denied, Keeper, Said};
use super::lock::{APPROVES_WITHIN, LOCK, SCRIPT, run_script};
use crate::lock;
use crate::store::now_ms;

pub(super) static SERVICE: Service = Service {
    name: "FeresaSkills",
    title: "Feresa skill approval",
    about: "Approves a skill for Claude once its owner has typed their PIN in Feresa.",
    argument: "skills-service",
    pipe: r"\\.\pipe\feresa-skills",
};
const PROGRAM: &str = "feresa-skills.exe";
const SAID: &str = "setup.log";
const LOG: &str = "service.log";
const MAX_FRAME: u32 = 64 << 10;
/// How long a client may take to ask, and to read its answer.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long the owner may take to say yes, and the work after it.
const ACCEPTED_WITHIN: Duration = Duration::from_secs(180);
/// How long a service that was just started may take to listen.
const STARTS_WITHIN: Duration = Duration::from_secs(10);

fn home() -> PathBuf {
    folder_in_programs("Feresa Skills")
}

/// Outside what the owner's programs can read, as the hash of a short PIN is soon undone.
fn private() -> PathBuf {
    home().join("private")
}

fn log(line: &str) {
    let _ = fs::write(home().join(LOG), line);
}

/// Only Windows' service manager can start it.
pub fn service() -> ExitCode {
    feresa_service::run(Runs {
        service: &SERVICE,
        tidy: APPROVES_WITHIN,
        log,
        work: || Box::pin(listen()),
    })
}

async fn listen() -> io::Result<()> {
    let script = Path::new(LOCK).join(SCRIPT);
    let keeper = Arc::new(Mutex::new(Keeper::new(private(), script, run_script)));
    let rights = Rights::new()?;
    let mut next = rights.pipe(SERVICE.pipe, true)?;
    let mut talks = JoinSet::new();
    loop {
        tokio::select! {
            connected = next.connect() => connected?,
            () = stopped() => break,
        }
        let pipe = std::mem::replace(&mut next, rights.pipe(SERVICE.pipe, false)?);
        while talks.try_join_next().is_some() {}
        talks.spawn(talk(pipe, keeper.clone()));
    }
    let _ = timeout(APPROVES_WITHIN, talks.join_all()).await;
    Ok(())
}

/// One question and its answer.
async fn talk(
    mut with: impl AsyncRead + AsyncWrite + Unpin,
    keeper: Arc<Mutex<Keeper>>,
) -> io::Result<()> {
    let asked = timeout(PATIENCE, read(&mut with)).await??;
    let said = match serde_json::from_slice::<Ask>(&asked) {
        Ok(ask) => spawn_blocking(move || lock(&keeper).answer(ask, now_ms())).await?,
        // From a Feresa newer than this service.
        Err(_) => Said::Denied(Denied::NotSetUp),
    };
    write(&mut with, &serde_json::to_vec(&said)?).await?;
    // What the client has not read yet goes with the pipe, so it is the one to hang up.
    let _ = timeout(PATIENCE, with.read_u8()).await;
    Ok(())
}

async fn read(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let len = from.read_u32_le().await?;
    if len > MAX_FRAME {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len as usize];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn write(to: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    to.write_u32_le(bytes.len() as u32).await?;
    to.write_all(bytes).await?;
    to.flush().await
}

async fn exchange(mut with: impl AsyncRead + AsyncWrite + Unpin, ask: &Ask) -> io::Result<Said> {
    write(&mut with, &serde_json::to_vec(ask)?).await?;
    let said = read(&mut with).await?;
    Ok(serde_json::from_slice(&said)?)
}

/// Asks the service on this device.
pub(super) async fn ask(ask: Ask) -> io::Result<Said> {
    if !SERVICE.is_set_up() {
        return Ok(Said::Denied(Denied::NotSetUp));
    }
    let pipe = timeout(STARTS_WITHIN, async {
        loop {
            if let Some(pipe) = connect(SERVICE.pipe).await? {
                return io::Result::Ok(pipe);
            }
            sleep(Duration::from_millis(100)).await;
        }
    });
    let gone = |_| io::Error::other("its Windows service “Feresa skill approval” does not answer");
    let pipe = pipe.await.map_err(gone)??;
    timeout(APPROVES_WITHIN + PATIENCE, exchange(pipe, &ask))
        .await
        .map_err(gone)?
}

/// Has the owner allow at the Windows prompt that the service is put in, or put in anew. The first choice after that
/// has to come with the key that has this hash. Blocks until that is done.
///
/// With `again` the program that is in already does it: nobody but an administrator can have changed that one, which
/// does not hold for the folder this one runs from.
pub(super) fn set_up(key_hash: &str, again: bool) -> Result<(), Denied> {
    let installed = home().join(PROGRAM);
    let program = if again && installed.exists() {
        installed
    } else {
        std::env::current_exe()?
    };
    let bring_back = |window: windows::Win32::Foundation::HWND| {
        crate::programs::behind::bring_to_front(window.0);
    };
    let with = format!("skills-install {key_hash}");
    match ask_admin(&program, &with, Some(bring_back), ACCEPTED_WITHIN) {
        Ok(true) => Ok(()),
        Ok(false) => {
            let why = fs::read_to_string(home().join(SAID)).unwrap_or_default();
            Err(Denied::Failed {
                message: if why.is_empty() {
                    "it was not put in".into()
                } else {
                    why
                },
            })
        }
        Err(err) if err.kind() == ErrorKind::PermissionDenied => Err(Denied::Declined),
        Err(err) => Err(err.into()),
    }
}

fn put_in(key_hash: &str) -> Result<(), String> {
    let why = |what: &'static str| move |err: io::Error| format!("{what}: {err}");
    if key_hash.len() != 64 || !key_hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("no key was named".into());
    }
    let (home, private) = (home(), private());
    fs::create_dir_all(&home).map_err(why("the folder could not be made"))?;
    make_private(&private)
        .map_err(|err| why("the private folder could not be made")(err.into()))?;
    SERVICE
        .stop()
        .map_err(|err| why("the one from before does not stop")(err.into()))?;
    let own = std::env::current_exe().map_err(why("the program was not found"))?;
    let program = home.join(PROGRAM);
    if own != program {
        once_free(|| fs::copy(&own, &program)).map_err(why("the program could not be copied"))?;
    }
    Keeper::begin(&private, key_hash).map_err(why("the choice could not be kept"))?;
    SERVICE
        .start(&program)
        .map_err(|err| why("the service did not start")(err.into()))
}

/// Needs an administrator, and leaves the reason in a file when it does not work.
pub fn install(key_hash: &str) -> ExitCode {
    let done = put_in(key_hash);
    let program = home().join(PROGRAM);
    if done.is_err() && SERVICE.is_set_up() && program.exists() {
        // The one from before stays, though it may have forgotten the PIN.
        let _ = SERVICE.start(&program);
    }
    let why = done.as_ref().err().map_or("", String::as_str);
    let _ = fs::write(home().join(SAID), why);
    if done.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Needs an administrator. What was approved stays so.
pub fn remove() -> ExitCode {
    let gone = SERVICE.remove().map_err(io::Error::from).and_then(|()| {
        if home().exists() {
            once_free(|| fs::remove_dir_all(home()))
        } else {
            Ok(())
        }
    });
    match gone {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use feresa_protocol::SkillProof;

    use super::*;

    fn keeper(private: &Path) -> Arc<Mutex<Keeper>> {
        let keeper = Keeper::new(private.into(), "pin.ps1".into(), |_, _| Ok(()));
        Arc::new(Mutex::new(keeper))
    }

    #[tokio::test]
    async fn a_question_over_the_pipe_gets_its_answer() {
        let dir = tempfile::tempdir().unwrap();
        let key = "the key";
        Keeper::begin(dir.path(), &super::super::keeper::hash_of(key)).unwrap();
        let keeper = keeper(dir.path());
        let choose = Ask::Choose {
            proof: SkillProof::Button,
            pin: None,
            current: None,
            key: Some(key.into()),
        };
        for (ask, answer) in [
            (choose, Said::Done),
            (
                Ask::State,
                Said::State {
                    proof: Some(SkillProof::Button),
                    locked_until_ms: None,
                },
            ),
        ] {
            let (client, service) = tokio::io::duplex(256);
            let served = tokio::spawn(talk(service, keeper.clone()));
            assert_eq!(exchange(client, &ask).await.unwrap(), answer);
            served.await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn what_it_does_not_understand_approves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut client, service) = tokio::io::duplex(256);
        let served = tokio::spawn(talk(service, keeper(dir.path())));
        write(&mut client, br#"{"ask":"approve_all"}"#)
            .await
            .unwrap();
        let said: Said = serde_json::from_slice(&read(&mut client).await.unwrap()).unwrap();
        assert_eq!(said, Said::Denied(Denied::NotSetUp));
        drop(client);
        served.await.unwrap().unwrap();

        let (mut client, service) = tokio::io::duplex(256);
        client.write_u32_le(MAX_FRAME + 1).await.unwrap();
        let refused = talk(service, keeper(dir.path())).await.unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::InvalidData);
    }
}
