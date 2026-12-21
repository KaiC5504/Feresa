//! `feresa-helper --data-dir <dir> [--dev]`, started by the core. Debug builds also take
//! `--trust <exe>`, the one program allowed to connect instead of the core beside it.

#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use feresa_helper::engine::Limits;
use feresa_helper::server::{RestartRule, ServerConfig, Trust, serve};

fn main() -> ExitCode {
    let Some(cfg) = config() else {
        return ExitCode::from(2);
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => return ExitCode::FAILURE,
    };
    // `serve` logs why it stops; with no console there is nowhere else to say it.
    match runtime.block_on(serve(cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn config() -> Option<ServerConfig> {
    let mut data_dir = None;
    let mut dev = false;
    let mut trust = Trust::CoreBeside;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str()? {
            "--data-dir" => data_dir = Some(PathBuf::from(args.next()?)),
            "--dev" => dev = true,
            "--trust" if cfg!(debug_assertions) => trust = Trust::Exe(args.next()?.into()),
            _ => return None,
        }
    }
    Some(ServerConfig {
        data_dir: data_dir?,
        core_exe: std::env::current_exe()
            .ok()?
            .with_file_name("feresa-core.exe"),
        dev,
        trust,
        limits: Limits::default(),
        restart: RestartRule::default(),
        no_core_exit: Duration::from_secs(30 * 60),
    })
}
