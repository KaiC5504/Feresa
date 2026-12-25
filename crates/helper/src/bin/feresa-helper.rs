//! `feresa-helper --data-dir <dir> [--dev] [--second]`, started by the core; with `--successor`
//! by the helper it takes over from. Debug builds also take
//! `--trust <exe>`, the one program allowed to connect instead of the core beside it.

#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::process::ExitCode;

use feresa_helper::server::{ServerConfig, Trust, serve, succeed};
use feresa_helper_protocol::Slot;

fn main() -> ExitCode {
    let Some((cfg, successor)) = config() else {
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
    let served = runtime.block_on(async {
        if successor {
            succeed(cfg).await
        } else {
            serve(cfg).await
        }
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// The config, and whether another helper started this one to take over from it.
fn config() -> Option<(ServerConfig, bool)> {
    let mut data_dir = None;
    let mut dev = false;
    let mut trust = Trust::CoreBeside;
    let mut slot = Slot::Main;
    let mut successor = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str()? {
            "--data-dir" => data_dir = Some(PathBuf::from(args.next()?)),
            "--dev" => dev = true,
            "--second" => slot = Slot::Second,
            "--successor" => successor = true,
            "--trust" if cfg!(debug_assertions) => trust = Trust::Exe(args.next()?.into()),
            _ => return None,
        }
    }
    let core_exe = std::env::current_exe()
        .ok()?
        .with_file_name("feresa-core.exe");
    let cfg = ServerConfig {
        dev,
        slot,
        ..ServerConfig::new(data_dir?, core_exe, trust)
    };
    Some((cfg, successor))
}
