//! Plays the core for core_link's and update's tests. `stand-in.mode` in the data folder picks the
//! part: `serve` writes core.json and accepts connections, `silent` never answers and writes its
//! pid to `stand-in.pid`, `next` waits for its turn as `next.json` says, `next differs` says there that
//! it reads the data differently, no mode only waits, `exit <code>` exits at once with that code. A mode
//! file of several lines gives each start the next line, the last one staying. `--version` prints
//! `stand-in.version` from beside the program.

use std::net::TcpListener;
use std::path::PathBuf;
use std::time::Duration;
use std::{env, fs, process, thread};

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|arg| arg == "--version") {
        let exe = env::current_exe().expect("own path");
        let line = fs::read_to_string(exe.with_file_name("stand-in.version")).unwrap_or_default();
        println!("{}", line.trim());
        return;
    }
    let at = args
        .iter()
        .position(|arg| arg == "--data-dir")
        .expect("--data-dir");
    let data_dir = PathBuf::from(&args[at + 1]);
    let mode = next_mode(&data_dir);
    if let Some(code) = mode.strip_prefix("exit ") {
        process::exit(code.parse().expect("exit <code>"));
    }

    // Never outlives a test run, even if the test that started it fails before ending it.
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(15));
        process::exit(0);
    });

    if let Some(differs) = mode.strip_prefix("next") {
        let differs = match differs.trim() {
            "" => "null".to_owned(),
            _ => r#""made to by a check""#.to_owned(),
        };
        let file = format!(
            r#"{{"port":1,"token":"next","pid":{},"differs":{differs}}}"#,
            process::id()
        );
        fs::write(data_dir.join("next.json.tmp"), file).unwrap();
        fs::rename(data_dir.join("next.json.tmp"), data_dir.join("next.json")).unwrap();
    }
    if mode != "serve" {
        if mode == "silent" {
            fs::write(data_dir.join("stand-in.pid"), process::id().to_string()).unwrap();
        }
        thread::sleep(Duration::from_secs(15));
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let file = format!(
        r#"{{"port":{port},"token":"fresh","pid":{},"protocol_version":1}}"#,
        process::id()
    );
    fs::write(data_dir.join("core.json.tmp"), file).unwrap();
    fs::rename(data_dir.join("core.json.tmp"), data_dir.join("core.json")).unwrap();
    for stream in listener.incoming() {
        drop(stream);
    }
}

fn next_mode(data_dir: &std::path::Path) -> String {
    let path = data_dir.join("stand-in.mode");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    if lines.len() > 1 {
        fs::write(&path, lines[1..].join("\n")).unwrap();
    }
    lines.first().copied().unwrap_or_default().to_owned()
}
