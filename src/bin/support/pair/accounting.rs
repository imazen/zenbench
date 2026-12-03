//! Scoped descendant CPU accounting for external Confirm invocations:
//! - Linux: delegated cgroup v2 (`cpu.stat usage_usec` vs `/proc/stat`).
//! - Windows: Job Object (`QueryInformationJobObject` `BasicAndIoAccountingInfo`
//!   vs `sysinfo` host CPU).
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "windows", test))]
use std::time::Duration;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::time::Instant;

pub(super) const LINUX_METHOD: &str = "linux-cgroup-v2-cpu-stat";
pub(super) const WINDOWS_METHOD: &str = "windows-job-object-accounting";

#[cfg(target_os = "windows")]
pub(super) const METHOD: &str = WINDOWS_METHOD;
#[cfg(not(target_os = "windows"))]
pub(super) const METHOD: &str = LINUX_METHOD;

pub(super) fn is_scoped_method(value: &serde_json::Value) -> bool {
    matches!(value.as_str(), Some(LINUX_METHOD | WINDOWS_METHOD))
}

#[cfg(target_os = "linux")]
const REEXEC_ENV: &str = "ZENBENCH_ACCOUNTING_REEXEC";

/// If `--accounting-cgroup` (`auto`) was requested in a non-delegated Linux
/// cgroup, re-exec once inside `systemd-run --user --scope -p Delegate=yes` so
/// callers do not have to wrap every `zenbench pair` command by hand.
///
/// Returns `Some(exit_code)` if re-exec ran, or `None` to continue in-process.
pub(crate) fn maybe_reexec_delegated(mode: &str, path: Option<&Path>) -> Option<i32> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (mode, path);
        None
    }
    #[cfg(target_os = "linux")]
    {
        if mode != "confirm"
            || path != Some(Path::new("auto"))
            || std::env::var_os(REEXEC_ENV).is_some()
        {
            return None;
        }
        if validate_parent(Path::new("auto")).is_ok() {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        let status = std::process::Command::new("systemd-run")
            .args(["--user", "--scope", "-p", "Delegate=yes", "--quiet"])
            .arg(&exe)
            .args(&args)
            .env(REEXEC_ENV, "1")
            .status()
            .ok()?;
        Some(status.code().unwrap_or(1))
    }
}

pub(super) fn validate_parent(path: &Path) -> Result<PathBuf, String> {
    #[cfg(target_os = "linux")]
    {
        let path = if path == Path::new("auto") {
            let membership = std::fs::read_to_string("/proc/self/cgroup")
                .map_err(|e| format!("cannot discover current cgroup: {e}"))?;
            current_parent(&membership)?
        } else {
            path.to_path_buf()
        };
        let root = path
            .canonicalize()
            .map_err(|e| format!("accounting parent: {e}"))?;
        require_cgroup_v2(&root)?;
        // Delegation must apply to this caller. Starting outside the subtree
        // can cross CPU affinity, quotas, accounting and resource policy.
        if !members(&root)?
            .lines()
            .any(|pid| pid.parse() == Ok(std::process::id()))
        {
            return Err("the accounting parent must contain the zenbench supervisor. Start with `systemd-run --user --scope -p Delegate=yes zenbench pair PLAN --mode=confirm --accounting-cgroup`".into());
        }
        rustix::fs::access(&root, rustix::fs::Access::WRITE_OK)
            .and_then(|()| {
                rustix::fs::access(root.join("cgroup.procs"), rustix::fs::Access::WRITE_OK)
            })
            .map_err(|e| format!("the current cgroup is not writable ({e}). Start with `systemd-run --user --scope -p Delegate=yes zenbench pair PLAN --mode=confirm --accounting-cgroup`"))?;
        Ok(root)
    }
    #[cfg(target_os = "windows")]
    {
        if path != Path::new("auto") {
            return Err("explicit cgroup paths require Linux; omit the path (or use --accounting-scope) on Windows to use a Job Object".into());
        }
        Ok(PathBuf::from("windows-job-object"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = path;
        Err(
            "scoped descendant CPU accounting requires Linux (cgroup v2) or Windows (Job Object)"
                .into(),
        )
    }
}

#[cfg(target_os = "linux")]
fn current_parent(membership: &str) -> Result<PathBuf, String> {
    let path = membership
        .lines()
        .find_map(|line| line.strip_prefix("0::/"))
        .ok_or("current cgroup v2 membership is unavailable; supply --accounting-cgroup=PATH")?;
    if path.split('/').any(|part| matches!(part, ".." | ".")) {
        return Err("current cgroup membership cannot be resolved to a local path; supply --accounting-cgroup=PATH".into());
    }
    Ok(Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/')))
}

#[cfg(target_os = "linux")]
fn require_cgroup_v2(path: &Path) -> Result<(), String> {
    let stat = rustix::fs::statfs(path).map_err(|e| e.to_string())?;
    if stat.f_type != 0x6367_7270 || !path.join("cgroup.procs").is_file() {
        return Err("accounting path must be a cgroup v2 directory".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn members(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path.join("cgroup.procs"))
        .map_err(|e| format!("cannot read cgroup membership: {e}"))
}

#[cfg(target_os = "linux")]
pub(super) struct Scope {
    path: PathBuf,
    min_window: Duration,
}

#[cfg(target_os = "linux")]
impl Scope {
    pub(super) fn create(parent: &Path) -> Result<Self, String> {
        let host = std::fs::read_to_string("/proc/stat").map_err(|e| e.to_string())?;
        let logical_cpus = host
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|field| {
                field
                    .strip_prefix("cpu")
                    .is_some_and(|cpu| cpu.parse::<u32>().is_ok())
            })
            .count() as u64;
        let min_window = minimum_window(logical_cpus, clock_ticks())
            .ok_or("cannot determine the host CPU counter resolution")?;
        let path = parent.join(format!(
            "zenbench-{}-{:x}",
            std::process::id(),
            super::now()
        ));
        std::fs::create_dir(&path).map_err(|e| format!("cannot create accounting cgroup: {e}"))?;
        let scope = Self { path, min_window };
        if scope.usage()? != 0 || members(&scope.path)?.lines().next().is_some() {
            return Err("fresh accounting cgroup already contains work".into());
        }
        Ok(scope)
    }

    pub(super) fn command(&self, program: &Path) -> Result<std::process::Command, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut command = std::process::Command::new(exe);
        command
            .arg("pair-cpu-scope")
            .arg(&self.path)
            .arg(program)
            .arg("--");
        Ok(command)
    }

    fn usage(&self) -> Result<u64, String> {
        let stat = std::fs::read_to_string(self.path.join("cpu.stat"))
            .map_err(|e| format!("cannot read cgroup cpu.stat: {e}"))?;
        field(&stat, "usage_usec").ok_or_else(|| "missing or malformed cgroup usage_usec".into())
    }

    pub(super) fn sample(&self) -> Result<Sample, String> {
        let owned_before = self.usage()?;
        let host = std::fs::read_to_string("/proc/stat").map_err(|e| e.to_string())?;
        let counters = host_cpu(&host).ok_or("missing or malformed host CPU counters")?;
        let owned_after = self.usage()?;
        if owned_after < owned_before {
            return Err("cgroup CPU counter moved backwards".into());
        }
        Ok(Sample {
            counters,
            owned_before,
            owned_after,
            observed_at: Instant::now(),
        })
    }

    pub(super) fn wait_for_sample(&self, previous: &Sample) {
        if self.min_window > sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            std::thread::sleep(
                self.min_window
                    .saturating_sub(previous.observed_at.elapsed()),
            );
        }
    }

    pub(super) fn verify_empty(&self) -> Result<(), String> {
        let text = std::fs::read_to_string(self.path.join("cgroup.events"))
            .map_err(|e| format!("cannot read cgroup.events: {e}"))?;
        if field(&text, "populated") != Some(0) {
            return Err("accounting cgroup still populated or unreadable after leader exit".into());
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl Drop for Scope {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir(&self.path) {
            eprintln!(
                "[zenbench pair] accounting cgroup remains at {}: {e}",
                self.path.display()
            );
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) struct Scope {
    job: std::sync::Arc<win32job::Job>,
    sys: std::sync::Mutex<sysinfo::System>,
    logical_cpus: usize,
}

#[cfg(target_os = "windows")]
impl Scope {
    pub(super) fn create(_parent: &Path) -> Result<Self, String> {
        let job = std::sync::Arc::new(
            win32job::Job::create().map_err(|e| format!("cannot create accounting job: {e}"))?,
        );
        let info = job
            .query_basic_and_io_accounting_info()
            .map_err(|e| format!("cannot query fresh accounting job: {e}"))?;
        if info.active_processes != 0
            || !info.total_user_time.is_zero()
            || !info.total_kernel_time.is_zero()
        {
            return Err("fresh accounting job already contains work".into());
        }
        let sys = sysinfo::System::new_with_specifics(
            sysinfo::RefreshKind::nothing()
                .with_cpu(sysinfo::CpuRefreshKind::nothing().with_cpu_usage()),
        );
        let logical_cpus = sys.cpus().len();
        if logical_cpus == 0 {
            return Err("cannot determine logical CPU count for Windows Job accounting".into());
        }
        Ok(Self {
            job,
            sys: std::sync::Mutex::new(sys),
            logical_cpus,
        })
    }

    pub(super) fn command(&self, program: &Path) -> Result<std::process::Command, String> {
        Ok(std::process::Command::new(program))
    }

    pub(super) fn windows_job(&self) -> std::sync::Arc<win32job::Job> {
        std::sync::Arc::clone(&self.job)
    }

    fn usage_usec(&self) -> Result<u64, String> {
        let info = self
            .job
            .query_basic_and_io_accounting_info()
            .map_err(|e| format!("cannot query Windows Job accounting: {e}"))?;
        let total = info
            .total_user_time
            .checked_add(info.total_kernel_time)
            .ok_or("Windows Job CPU total overflow")?;
        u64::try_from(total.as_micros()).map_err(|_| "Windows Job CPU counter overflow".into())
    }

    pub(super) fn sample(&self) -> Result<Sample, String> {
        let owned_before = self.usage_usec()?;
        let t_before = Instant::now();
        let host_frac = {
            let mut sys = self
                .sys
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            sys.refresh_cpu_usage();
            let cpus = sys.cpus();
            if cpus.is_empty() {
                return Err("missing host CPU counters".into());
            }
            cpus.iter().map(|c| f64::from(c.cpu_usage())).sum::<f64>() / cpus.len() as f64 / 100.0
        };
        let t_after = Instant::now();
        let owned_after = self.usage_usec()?;
        if owned_after < owned_before {
            return Err("Windows Job CPU counter moved backwards".into());
        }
        Ok(Sample {
            host_frac,
            logical_cpus: self.logical_cpus,
            owned_before,
            owned_after,
            t_before,
            t_after,
        })
    }

    pub(super) fn wait_for_sample(&self, previous: &Sample) {
        let wait = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.saturating_sub(previous.t_after.elapsed());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }

    pub(super) fn verify_empty(&self) -> Result<(), String> {
        let info = self
            .job
            .query_basic_and_io_accounting_info()
            .map_err(|e| format!("cannot verify Windows Job cleanup: {e}"))?;
        if info.active_processes != 0 {
            return Err(format!(
                "accounting Windows Job still has {} active process(es) after leader exit",
                info.active_processes
            ));
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(super) struct Scope;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
impl Scope {
    pub(super) fn create(_parent: &Path) -> Result<Self, String> {
        Err(
            "scoped descendant CPU accounting requires Linux (cgroup v2) or Windows (Job Object)"
                .into(),
        )
    }

    pub(super) fn command(&self, _program: &Path) -> Result<std::process::Command, String> {
        Err(
            "scoped descendant CPU accounting requires Linux (cgroup v2) or Windows (Job Object)"
                .into(),
        )
    }

    pub(super) fn sample(&self) -> Result<Sample, String> {
        Err(
            "scoped descendant CPU accounting requires Linux (cgroup v2) or Windows (Job Object)"
                .into(),
        )
    }

    pub(super) fn wait_for_sample(&self, _previous: &Sample) {}

    pub(super) fn verify_empty(&self) -> Result<(), String> {
        Ok(())
    }
}

pub(crate) fn enter(
    path: &Path,
    program: &Path,
    args: &[std::ffi::OsString],
) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, program, args);
        Err("cgroup accounting requires Linux".into())
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        require_cgroup_v2(path)?;
        std::fs::write(path.join("cgroup.procs"), b"0\n")
            .map_err(|e| format!("cannot enter invocation accounting cgroup: {e}"))?;
        if !members(path)?
            .lines()
            .any(|pid| pid.parse() == Ok(std::process::id()))
        {
            return Err("invocation cgroup membership could not be verified".into());
        }
        Err(std::process::Command::new(program)
            .args(args)
            .exec()
            .to_string())
    }
}

#[cfg(any(target_os = "linux", test))]
fn field(text: &str, name: &str) -> Option<u64> {
    let (key, value) = text
        .lines()
        .filter_map(|l| l.split_once(' '))
        .find(|(k, _)| *k == name)?;
    debug_assert_eq!(key, name);
    value.trim().parse().ok()
}

#[cfg(any(target_os = "linux", test))]
fn host_cpu(text: &str) -> Option<[u64; 8]> {
    let mut fields = text.lines().next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let mut counters = [0; 8];
    for counter in &mut counters {
        *counter = fields.next()?.parse().ok()?;
    }
    // Guest columns already contribute to user and nice above.
    Some(counters)
}

#[cfg(target_os = "linux")]
pub(super) struct Sample {
    counters: [u64; 8],
    owned_before: u64,
    owned_after: u64,
    observed_at: Instant,
}

#[cfg(target_os = "windows")]
pub(super) struct Sample {
    host_frac: f64,
    logical_cpus: usize,
    owned_before: u64,
    owned_after: u64,
    t_before: Instant,
    t_after: Instant,
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(super) struct Sample;

#[cfg(target_os = "linux")]
fn clock_ticks() -> u64 {
    rustix::param::clock_ticks_per_second()
}

#[cfg(any(target_os = "linux", test))]
fn minimum_window(logical_cpus: u64, ticks_per_second: u64) -> Option<Duration> {
    let ticks_per_second = logical_cpus.checked_mul(ticks_per_second)?;
    if ticks_per_second == 0 {
        return None;
    }
    // Aim for 300 total ticks so the six-tick quantization allowance leaves
    // about three percentage points for measured background work. Keep the
    // wait below the strict two-second observation deadline on one CPU.
    Some(
        Duration::from_micros(300_000_000_u64.div_ceil(ticks_per_second))
            .min(Duration::from_millis(1600))
            .max(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL),
    )
}

#[cfg(any(target_os = "linux", test))]
fn linux_foreign_load(
    prev_counters: [u64; 8],
    cur_counters: [u64; 8],
    prev_owned_after: u64,
    cur_owned_before: u64,
    ticks_per_second: u64,
) -> Option<(f64, u64)> {
    // Both owned reads bracket their host read. Subtract only CPU that
    // accrued inside the host interval, across all process lifetimes.
    let owned_usec = cur_owned_before
        .checked_sub(prev_owned_after)?
        .saturating_sub(1);
    if ticks_per_second == 0 {
        return None;
    }
    let mut total = 0u64;
    let mut active = 0u64;
    for (index, (current, old)) in cur_counters.iter().zip(prev_counters).enumerate() {
        let delta = current.checked_sub(old)?;
        total = total.checked_add(delta)?;
        if index != 3 && index != 4 {
            // idle and iowait
            active = active.checked_add(delta)?;
        }
    }
    // Each exported field is quantized in USER_HZ. Bound the possible
    // active CPU upward (six fields) and host capacity downward (eight).
    let capacity = total.checked_sub(8)? as f64;
    let active_upper = active.checked_add(6)? as f64;
    let owned_ticks = owned_usec as f64 * ticks_per_second as f64 / 1e6;
    if capacity == 0.0 || owned_ticks > active_upper {
        return None;
    }
    let fraction = ((active_upper - owned_ticks) / capacity).min(1.0);
    Some((fraction, owned_usec))
}

#[cfg(any(target_os = "windows", test))]
fn windows_foreign_load(
    host_frac: f64,
    logical_cpus: usize,
    dt_max: Duration,
    prev_owned_after: u64,
    cur_owned_before: u64,
) -> Option<(f64, u64)> {
    if !host_frac.is_finite() || !(0.0..=1.05).contains(&host_frac) || logical_cpus == 0 {
        return None;
    }
    let dt_max_usec = u64::try_from(dt_max.as_micros()).ok()?;
    if dt_max_usec == 0 {
        return None;
    }
    // Conservative lower bound on owned CPU strictly inside [prev_t_after, cur_t_before],
    // divided by upper bound on interval CPU capacity (logical_cpus * dt_max).
    // Because owned_min <= actual_owned and dt_max >= actual_dt, this can never
    // under-report foreign load.
    let owned_usec = cur_owned_before.checked_sub(prev_owned_after)?;
    let capacity_usec = logical_cpus as f64 * dt_max_usec as f64;
    let owned_frac_lower = owned_usec as f64 / capacity_usec;
    if owned_frac_lower > host_frac + 0.05 {
        return None;
    }
    let foreign = (host_frac - owned_frac_lower).clamp(0.0, 1.0);
    Some((foreign, owned_usec))
}

impl Sample {
    pub(super) fn load_since(&self, previous: &Self) -> Option<(f64, u64)> {
        #[cfg(target_os = "linux")]
        {
            linux_foreign_load(
                previous.counters,
                self.counters,
                previous.owned_after,
                self.owned_before,
                clock_ticks(),
            )
        }
        #[cfg(target_os = "windows")]
        {
            let dt_max = self.t_after.checked_duration_since(previous.t_before)?;
            windows_foreign_load(
                self.host_frac,
                self.logical_cpus,
                dt_max,
                previous.owned_after,
                self.owned_before,
            )
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = previous;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_current_scope_and_rejects_unusable_membership() {
        assert_eq!(
            current_parent("0::/user.slice/bench.scope\n").unwrap(),
            Path::new("/sys/fs/cgroup/user.slice/bench.scope")
        );
        assert_eq!(
            current_parent("0::/\n").unwrap(),
            Path::new("/sys/fs/cgroup")
        );
        assert!(current_parent("1:cpu:/legacy\n").is_err());
        assert!(current_parent("0::/../../external\n").is_err());
    }

    #[test]
    fn accounts_for_reaped_work_and_keeps_foreign_load() {
        let start_counters = [100; 8];
        let end_counters = [140, 100, 100, 1060, 100, 100, 100, 100];
        let (foreign, owned) =
            linux_foreign_load(start_counters, end_counters, 100, 400_101, 100).unwrap();
        assert_eq!(owned, 400_000);
        assert!(foreign < 0.05);
        let busy_counters = [220, 100, 100, 980, 100, 100, 100, 100];
        assert!(
            linux_foreign_load(start_counters, busy_counters, 100, 400_101, 100)
                .unwrap()
                .0
                > 0.05
        );
        assert!(linux_foreign_load(start_counters, busy_counters, 100, 0, 100).is_none());
        assert!(host_cpu("cpu 1 2 3 4 5").is_none());
        assert_eq!(
            host_cpu("cpu 1 2 3 4 5 6 7 8 9 10"),
            Some([1, 2, 3, 4, 5, 6, 7, 8])
        );
        assert_eq!(field("usage_usec 42\n", "usage_usec"), Some(42));
    }

    #[test]
    fn windows_job_accounting_math_is_conservative_and_fails_closed() {
        // 8 logical CPUs over 250ms = 2,000,000 usec capacity.
        // Owned job accrued 800,000 usec (40% of host); host reports 41% -> 1% foreign (clean).
        let (foreign, owned) =
            windows_foreign_load(0.41, 8, Duration::from_millis(250), 10_000, 810_000).unwrap();
        assert_eq!(owned, 800_000);
        assert!(foreign < 0.02, "expected clean foreign load, got {foreign}");

        // Competing foreign worker adds 15% host load (host reports 55%) -> 15% foreign (rejected).
        let (busy_foreign, _) =
            windows_foreign_load(0.55, 8, Duration::from_millis(250), 10_000, 810_000).unwrap();
        assert!(
            busy_foreign > 0.10,
            "expected foreign load > 10%, got {busy_foreign}"
        );

        // Counter reset / backwards -> fails closed (None).
        assert!(
            windows_foreign_load(0.41, 8, Duration::from_millis(250), 810_000, 10_000).is_none()
        );
        // Zero interval or NaN host -> fails closed (None).
        assert!(windows_foreign_load(0.41, 8, Duration::ZERO, 0, 100).is_none());
        assert!(windows_foreign_load(f64::NAN, 8, Duration::from_millis(250), 0, 100).is_none());
    }

    #[test]
    fn small_hosts_get_enough_cpu_ticks_to_admit_quiet_work() {
        let two_cpu = minimum_window(2, 100).unwrap();
        assert_eq!(two_cpu, Duration::from_millis(1500));
        assert!(two_cpu <= Duration::from_millis(1600));
        let end = [100, 100, 100, 400, 100, 100, 100, 100];
        let (foreign, owned) = linux_foreign_load([100; 8], end, 0, 1, 100).unwrap();
        assert_eq!(owned, 0);
        assert!(foreign < 0.05);
        assert_eq!(
            minimum_window(16, 100),
            Some(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL)
        );
        assert_eq!(minimum_window(1, 100), Some(Duration::from_millis(1600)));
        assert_eq!(minimum_window(0, 100), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_job_accounts_for_short_lived_descendants() {
        assert!(validate_parent(Path::new("/sys/fs/cgroup")).is_err());
        let parent = validate_parent(Path::new("auto")).unwrap();
        let scope = Scope::create(&parent).unwrap();
        let start = scope.sample().unwrap();

        let dir = std::env::temp_dir().join(format!("zb-win-job-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut reservation = crate::coordination::Reservation::at(
            dir.clone(),
            "win-job-test",
            Duration::from_secs(5),
            false,
        )
        .unwrap();
        // Spawn a cmd.exe leader that spawns and reaps several short-lived child processes.
        let mut cmd = scope.command(Path::new("cmd.exe")).unwrap();
        cmd.args(["/C", "for /L %i in (1,1,12) do @cmd.exe /C ver >nul"]);
        let mut pid = None;
        let outcome = crate::support::supervisor::run_with_observer(
            cmd,
            Duration::from_secs(15),
            &mut reservation,
            None,
            &[],
            crate::support::supervisor::ChildObservation {
                process_id: &mut pid,
                poll: &mut |_| Ok(()),
                lifecycle: None,
                job: Some(scope.windows_job()),
            },
        )
        .unwrap();
        assert!(outcome.status.success());
        scope.verify_empty().unwrap();

        scope.wait_for_sample(&start);
        let end = scope.sample().unwrap();
        let (foreign, owned_usec) = end.load_since(&start).expect("valid Windows Job delta");
        assert!(
            owned_usec > 0,
            "expected positive owned CPU across short-lived children, got {owned_usec}"
        );
        assert!(foreign.is_finite() && (0.0..=1.0).contains(&foreign));
        drop(reservation);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
