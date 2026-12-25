//! A stand-in for `feresa-helper` in the host tests: it serves a data folder's helper pipe well
//! enough to be found, greeted, replaced and shut down. `--build <b>` makes it claim another
//! build; `--mute <n>` holds `helper.lock` and leaves its first n clients without an answer;
//! `--late <ms>` writes `helper.json` that long after its pipe is there;
//! `--squat` makes it a stranger that holds the pipe's name, reports how many bytes its
//! one client sent it, and exits. `--serve <core>` runs the real helper's server for that one core
//! program; `--wait` does nothing for a while, as a child for it, and `--echo` says back each line
//! it reads until one says `end`. Beside a file `serve-for`, which holds that program and the newest
//! protocol version to speak, it is the real helper however it is started.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use feresa_agents::host::helper_build;
use feresa_helper::server::{self, RestartRule, ServerConfig, Trust};
use feresa_helper_protocol::{
    FromHelper, HELPER_LOCK, HelperFile, PROTOCOL, Slot, ToHelper, Welcome, codes, pipe_name,
    read_frame_async, write_frame_async,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::time::timeout;

const TOKEN: &str = "stand-in-token";
/// So a test that fails part way leaves no stand-in running for long.
const IDLE_EXIT: Duration = Duration::from_secs(10 * 60);

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        let at = args.iter().position(|arg| arg == flag)?;
        args.get(at + 1).cloned()
    };
    if args.iter().any(|arg| arg == "--echo") {
        return echo();
    }
    let dir = PathBuf::from(value("--data-dir").expect("--data-dir <dir>"));
    if args.iter().any(|arg| arg == "--wait") {
        return tokio::time::sleep(IDLE_EXIT).await;
    }
    if let Some(core) = value("--serve") {
        return serve_for_real(dir, core.into(), PROTOCOL[1], &args).await;
    }
    let beside = std::env::current_exe()
        .expect("own path")
        .with_file_name("serve-for");
    if let Ok(told) = fs::read_to_string(beside) {
        let (core, version) = told.split_once('\n').expect("a program and a version");
        let version = version.trim().parse().expect("a version");
        return serve_for_real(dir, core.into(), version, &args).await;
    }
    if args.iter().any(|arg| arg == "--squat") {
        return squat(&dir).await;
    }
    let build = value("--build").unwrap_or_else(|| {
        helper_build(&std::env::current_exe().expect("own path")).expect("own build")
    });
    let mute = value("--mute").map(|n| n.parse().expect("--mute <n>"));
    let _lock = mute.map(|_| {
        let lock = fs::File::create(dir.join(HELPER_LOCK)).expect("make helper.lock");
        lock.try_lock().expect("helper.lock is free");
        lock
    });
    let late = value("--late").map_or(0, |ms| ms.parse().expect("--late <ms>"));
    let late = Duration::from_millis(late);
    serve(&dir, &build, mute.unwrap_or(0), late).await;
}

fn echo() {
    for line in std::io::stdin().lines() {
        let line = line.expect("a line");
        println!("{line}");
        if line == "end" {
            return;
        }
    }
}

async fn serve_for_real(data_dir: PathBuf, core_exe: PathBuf, version: u32, args: &[String]) {
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    let cfg = ServerConfig {
        dev: true,
        restart: RestartRule {
            max: 0,
            ..RestartRule::default()
        },
        no_core_exit: IDLE_EXIT,
        slot: match has("--second") {
            true => Slot::Second,
            false => Slot::Main,
        },
        protocol: [PROTOCOL[0], version],
        successor: std::env::current_exe()
            .expect("own path")
            .with_file_name("feresa-helper.exe"),
        ..ServerConfig::new(data_dir, core_exe.clone(), Trust::Exe(core_exe))
    };
    let served = match has("--successor") {
        true => server::succeed(cfg).await,
        false => server::serve(cfg).await,
    };
    served.expect("serve the data folder");
}

async fn serve(dir: &Path, build: &str, mut mute: u32, late: Duration) {
    let name = pipe_name(dir);
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)
        .expect("the pipe name is free");
    tokio::time::sleep(late).await;
    HelperFile {
        pid: std::process::id(),
        pipe: name.clone(),
        token: TOKEN.into(),
        build: build.into(),
        protocol: PROTOCOL,
    }
    .write(dir)
    .expect("write helper.json");
    while let Ok(Ok(())) = timeout(IDLE_EXIT, server.connect()).await {
        let next = ServerOptions::new()
            .create(&name)
            .expect("another instance");
        let mut connection = std::mem::replace(&mut server, next);
        if mute > 0 {
            mute -= 1;
            while read_frame_async(&mut connection).await.is_ok() {}
            continue;
        }
        if talk(connection, build).await {
            break;
        }
    }
    HelperFile::remove(dir).expect("remove helper.json");
}

/// True once the core asked for Shutdown.
async fn talk(mut pipe: NamedPipeServer, build: &str) -> bool {
    let Ok(frame) = read_frame_async(&mut pipe).await else {
        return false;
    };
    let reply = match ToHelper::from_frame(frame) {
        Ok(ToHelper::Hello(hello)) if hello.token == TOKEN => FromHelper::Welcome(Welcome {
            version: PROTOCOL[1],
            helper_build: build.into(),
            pid: std::process::id(),
            children: Vec::new(),
        }),
        _ => FromHelper::Error {
            child: None,
            code: codes::REFUSED.into(),
            message: "not a core".into(),
        },
    };
    let refused = matches!(reply, FromHelper::Error { .. });
    if write_frame_async(&mut pipe, &reply.to_frame())
        .await
        .is_err()
        || pipe.flush().await.is_err()
        || refused
    {
        return false;
    }
    loop {
        match read_frame_async(&mut pipe).await.map(ToHelper::from_frame) {
            Ok(Ok(ToHelper::Shutdown)) => return true,
            Ok(Ok(ToHelper::Detach)) | Err(_) => return false,
            Ok(_) => {}
        }
    }
}

async fn squat(dir: &Path) {
    let name = pipe_name(dir);
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)
        .expect("the pipe name is free");
    fs::write(dir.join("squat.ready"), "").expect("write squat.ready");
    let mut heard = 0;
    if let Ok(Ok(())) = timeout(IDLE_EXIT, server.connect()).await {
        let mut buf = [0; 4096];
        while let Ok(Ok(read @ 1..)) = timeout(IDLE_EXIT, server.read(&mut buf)).await {
            heard += read;
        }
    }
    let report = dir.join("squat.txt.tmp");
    fs::write(&report, heard.to_string()).expect("write the report");
    fs::rename(&report, dir.join("squat.txt")).expect("put the report in place");
}
