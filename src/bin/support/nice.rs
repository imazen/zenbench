use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub(crate) fn run(
    program: &Path,
    args: &[OsString],
    wait: u64,
    timeout: u64,
    jobs: Option<usize>,
    memory_mib: Option<u64>,
) -> io::Result<i32> {
    if wait == 0 || timeout == 0 || jobs == Some(0) || memory_mib == Some(0) {
        return Err(io::Error::other(
            "wait, timeout, jobs and memory must be positive",
        ));
    }
    let started = Instant::now();
    let budget = Duration::from_secs(wait);
    let mut reservation =
        crate::coordination::Reservation::acquire_shared("nice background task", budget)?;
    let monitor = zenbench::platform::SystemMonitor::new();
    let state = loop {
        let state = monitor.snapshot();
        // Require 4 GiB available RAM on normal hosts, scaling down to 1/4 of
        // total RAM on small containers/VMs so they do not deadlock forever.
        let min_ram_bytes = (4 * 1024_u64.pow(3)).min(state.total_ram_bytes / 4);
        if state.available_ram_bytes >= min_ram_bytes && state.cpu_load <= 0.8 {
            break state;
        }
        if started.elapsed() >= budget {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "resource admission deadline expired; task not started",
            ));
        }
        eprintln!(
            "[zenbench nice] waiting: CPU {:.0}%, available RAM {} MiB",
            state.cpu_load * 100.0,
            state.available_ram_bytes / 1024 / 1024
        );
        std::thread::sleep(Duration::from_secs(1));
    };
    let jobs = jobs.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get().saturating_sub(4).max(1))
            .unwrap_or(1)
    });
    let memory = memory_mib
        .unwrap_or((state.total_ram_bytes / 2 / 1024 / 1024).min(24 * 1024))
        .max(1);
    if memory_mib.is_some() && memory > state.available_ram_bytes / 1024 / 1024 {
        return Err(io::Error::other(
            "requested memory ceiling exceeds currently available RAM",
        ));
    }
    eprintln!(
        "[zenbench nice] admitted; jobs={jobs}, coordination={}",
        crate::coordination::directory()?.display()
    );
    #[cfg(windows)]
    let _priority = {
        let mut limits = win32job::ExtendedLimitInfo::new();
        limits.limit_priority_class(win32job::PriorityClass::BelowNormal);
        match win32job::Job::create_with_limit_info(&limits)
            .and_then(|job| job.assign_current_process().map(|()| job))
        {
            Ok(job) => Some(job),
            Err(e) => {
                eprintln!(
                    "[zenbench nice] warning: could not set BelowNormal priority via nested Job ({e}); running with inherited priority"
                );
                None
            }
        }
    };
    #[cfg(target_os = "linux")]
    let (mut command, unit_scope) = {
        let unit = format!(
            "zenbench-nice-{}-{}.scope",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        if systemd_user_available() {
            // Scope mode inherits cwd and the complete environment without putting
            // secret environment values into an argv list or a retained manifest.
            let mut command = Command::new("systemd-run");
            command
                .args(["--user", "--scope", "--quiet"])
                .arg(format!("--unit={unit}"))
                .arg(format!("--property=MemoryMax={}M", memory))
                .arg("--property=MemorySwapMax=0");
            append_unix_low_priority(&mut command, program);
            (command, Some(unit))
        } else {
            if memory_mib.is_some() {
                return Err(io::Error::other(
                    "--memory-mib requires an active Linux systemd user session",
                ));
            }
            eprintln!(
                "[zenbench nice] systemd user bus unavailable (container/root/headless); running without a hard memory ceiling"
            );
            let command = build_unix_low_priority_command(program);
            (command, None)
        }
    };
    #[cfg(not(target_os = "linux"))]
    let (mut command, unit_scope): (Command, Option<String>) = {
        if memory_mib.is_some() {
            return Err(io::Error::other(
                "memory ceilings currently require Linux systemd user scopes",
            ));
        }
        #[cfg(unix)]
        let command = build_unix_low_priority_command(program);
        #[cfg(not(unix))]
        let command = Command::new(program);
        eprintln!("[zenbench nice] no hard memory ceiling on this platform; foreground tasks only");
        (command, None)
    };
    command
        .args(args)
        .env("CARGO_BUILD_JOBS", jobs.to_string())
        .env("RAYON_NUM_THREADS", jobs.to_string())
        .env("OMP_NUM_THREADS", jobs.to_string());
    let status = super::supervisor::run(
        command,
        Duration::from_secs(timeout),
        &mut reservation,
        unit_scope.as_deref(),
        &[],
        &mut None,
    )?;
    Ok(status.code().unwrap_or(1))
}

#[cfg(target_os = "linux")]
fn systemd_user_available() -> bool {
    Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(unix)]
fn command_on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

#[cfg(target_os = "linux")]
fn append_unix_low_priority(command: &mut Command, program: &Path) {
    if command_on_path("nice") {
        command.args(["nice", "-n", "19"]);
    }
    if command_on_path("ionice") {
        command.args(["ionice", "-c", "3"]);
    }
    command.arg(program);
}

#[cfg(unix)]
fn build_unix_low_priority_command(program: &Path) -> Command {
    if command_on_path("nice") {
        let mut c = Command::new("nice");
        c.args(["-n", "19"]);
        #[cfg(target_os = "linux")]
        if command_on_path("ionice") {
            c.args(["ionice", "-c", "3"]);
        }
        c.arg(program);
        c
    } else {
        #[cfg(target_os = "linux")]
        if command_on_path("ionice") {
            let mut c = Command::new("ionice");
            c.args(["-c", "3"]).arg(program);
            return c;
        }
        Command::new(program)
    }
}
