//! A stand-in child for the engine's tests. Its arguments are steps, run in order: `echo`,
//! `tree N`, `sleep`, `flood N`, `exit C`, `stderr N`, `console`, `squat <pipe>`.
//!
//! Copied as `feresa-core.exe`, it is the server tests' fake core instead: it notes each start,
//! greets the helper and leaves without a word.

use std::fs::OpenOptions;
use std::io::{self, BufRead, BufWriter, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use feresa_helper_protocol::{
    Hello, HelperFile, MAGIC, PROTOCOL, ToHelper, read_frame, write_frame,
};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
};

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().unwrap();
    if exe.file_stem().is_some_and(|stem| stem == "feresa-core") {
        return fake_core(&args);
    }
    let mut steps = args.iter().map(String::as_str);
    while let Some(step) = steps.next() {
        let mut number = || -> i64 {
            steps
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("{step} needs a number"))
        };
        match step {
            "echo" => echo(),
            "tree" => tree(number()),
            "sleep" => loop {
                thread::sleep(Duration::from_secs(3600));
            },
            "flood" => flood(number()),
            "exit" => {
                let code = number();
                let _ = io::stdout().flush();
                std::process::exit(code as i32);
            }
            "stderr" => to_stderr(number()),
            "console" => console(),
            "squat" => squat(steps.next().expect("squat needs a pipe name")),
            other => panic!("unknown step {other}"),
        }
    }
}

/// Writes back every line it reads until stdin ends.
fn echo() {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line).unwrap_or(0) == 0 {
            return;
        }
        if output
            .write_all(&line)
            .and_then(|()| output.flush())
            .is_err()
        {
            return;
        }
    }
}

/// Starts `n` sleeping copies of itself that share its stdout and stderr, and prints their pids.
fn tree(n: i64) {
    let exe = std::env::current_exe().unwrap();
    for _ in 0..n {
        let pid = Command::new(&exe)
            .arg("sleep")
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap()
            .id();
        println!("pid {pid}");
    }
    let _ = io::stdout().flush();
}

fn flood(n: i64) {
    let mut output = BufWriter::with_capacity(1 << 16, io::stdout().lock());
    for i in 1..=n {
        if writeln!(output, "line {i}").is_err() {
            return;
        }
    }
    let _ = output.flush();
}

fn to_stderr(n: i64) {
    let mut output = BufWriter::new(io::stderr().lock());
    for i in 1..=n {
        let _ = writeln!(output, "err {i}");
    }
    let _ = output.flush();
}

/// Inside a console: `ready`, then `echo=<line>` for each typed line, or `size=<cols>x<rows>`
/// for `size`.
fn console() {
    println!("ready");
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        if line == "size" {
            let (cols, rows) = size();
            println!("size={cols}x{rows}");
        } else {
            println!("echo={line}");
        }
    }
}

fn size() -> (i16, i16) {
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: `info` is the struct the call fills; the std handle is the console's.
    unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) };
    let window = info.srWindow;
    (
        window.Right - window.Left + 1,
        window.Bottom - window.Top + 1,
    )
}

/// Tries to add an instance to someone else's pipe and prints `created` or `refused <code>`.
fn squat(name: &str) {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is NUL-terminated; null attributes give the default security.
    let pipe = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            std::ptr::null(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        println!(
            "refused {}",
            io::Error::last_os_error().raw_os_error().unwrap_or(0)
        );
    } else {
        println!("created");
        // SAFETY: the handle was just made and is closed once.
        unsafe { CloseHandle(pipe) };
    }
}

/// Appends a line to `core-starts.txt` in its data folder, says Hello to the helper, reads the
/// answer and exits.
fn fake_core(args: &[String]) {
    let at = args.iter().position(|arg| arg == "--data-dir").unwrap();
    let dir = PathBuf::from(&args[at + 1]);
    let mut starts = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("core-starts.txt"))
        .unwrap();
    writeln!(starts, "start").unwrap();
    let file = HelperFile::read(&dir).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(&file.pipe) {
            Ok(pipe) => break pipe,
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Err(err) => panic!("no pipe: {err}"),
        }
    };
    let hello = ToHelper::Hello(Hello {
        magic: MAGIC.to_string(),
        versions: PROTOCOL,
        token: file.token,
        data_dir: dir.to_string_lossy().into_owned(),
    });
    write_frame(&mut pipe, &hello.to_frame()).unwrap();
    let _ = read_frame(&mut pipe);
}
