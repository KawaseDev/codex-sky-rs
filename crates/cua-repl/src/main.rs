use std::collections::HashMap;
use std::process::{Command, ExitStatus, Stdio};

use anyhow::{Result, anyhow};
use cua_repl::{Platform, create_launch_environment, resolve_node_repl_path};

#[cfg(unix)]
mod unix_signals {
    use std::ffi::c_int;
    use std::sync::atomic::{AtomicI32, Ordering};

    const SIGHUP: c_int = 1;
    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;

    static CHILD_PID: AtomicI32 = AtomicI32::new(0);

    unsafe extern "C" {
        fn kill(pid: c_int, sig: c_int) -> c_int;
        fn signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
    }

    extern "C" fn forward_signal(sig: c_int) {
        let pid = CHILD_PID.load(Ordering::SeqCst);
        if pid > 0 {
            unsafe {
                let _ = kill(pid, sig);
            }
        }
    }

    pub struct SignalForwardGuard;

    impl SignalForwardGuard {
        pub fn install(child_pid: u32) -> Self {
            if let Ok(pid) = i32::try_from(child_pid) {
                CHILD_PID.store(pid, Ordering::SeqCst);
                unsafe {
                    let _ = signal(SIGHUP, forward_signal);
                    let _ = signal(SIGINT, forward_signal);
                    let _ = signal(SIGTERM, forward_signal);
                }
            }
            Self
        }
    }

    impl Drop for SignalForwardGuard {
        fn drop(&mut self) {
            CHILD_PID.store(0, Ordering::SeqCst);
        }
    }
}

fn run() -> Result<i32> {
    let env: HashMap<String, String> = std::env::vars().collect();
    let platform = Platform::current()?;
    let node_repl_path = resolve_node_repl_path(&env)?;
    let launch_env = create_launch_environment(&env, platform)?;

    let mut command = Command::new(&node_repl_path);
    command
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(&launch_env)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    let mut child = command.spawn().map_err(|err| {
        anyhow!(
            "failed to spawn node_repl at {}: {err}",
            node_repl_path.display()
        )
    })?;

    #[cfg(unix)]
    let _signal_guard = unix_signals::SignalForwardGuard::install(child.id());

    let status = child
        .wait()
        .map_err(|err| anyhow!("failed to wait for node_repl process: {err}"))?;

    Ok(exit_code_from_status(&status))
}

fn exit_code_from_status(status: &ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            eprintln!("cua_repl could not start: {err}");
            std::process::exit(1);
        }
    }
}
