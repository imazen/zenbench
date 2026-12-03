#![doc = include_str!("../docs/cpu-pinning.md")]
#![doc = include_str!("../docs/process-affinity.md")]

use std::sync::{Mutex, PoisonError};
use std::time::Instant;
use sysinfo::System;

mod affinity;
#[cfg(any(target_os = "macos", test))]
mod cpu_counters;
mod placement;
mod probe;
#[cfg(target_os = "windows")]
mod windows_job;
#[cfg(any(all(target_os = "windows", target_arch = "aarch64"), test))]
mod windows_topology;
pub use affinity::{AffinityError, AffinityGuard, current_thread_affinity, pin_current_thread};
pub(crate) use affinity::{GroupAffinityGuard, benchmark_affinity, configured_affinity};
pub use affinity::{
    QosGuard, ThreadQos, ThreadQosState, current_thread_qos, set_current_thread_qos,
};
pub use placement::{
    CoreClass, CpuPlacement, CpuPolicy, CpuTopology, PlacementStatus, TopologyKind,
    check_cpu_placement, detect_cpu_topology,
};
pub(crate) use placement::{CpuSession, ObserverSelection};
#[cfg(target_os = "macos")]
pub(crate) use probe::warmup_cpu_for;
pub use probe::{
    CpuProbeConfig, CpuProbeReport, CpuProbeSample, CpuProbeSpread, CpuProbeThread,
    probe_cpu_thread,
};

/// Cross-platform system state snapshot.
#[derive(Debug, Clone)]
pub struct SystemState {
    /// CPU utilization as fraction [0.0, 1.0].
    pub cpu_load: f64,
    /// Available RAM in bytes.
    pub available_ram_bytes: u64,
    /// Total RAM in bytes.
    pub total_ram_bytes: u64,
    /// CPU temperature in Celsius (if available).
    pub cpu_temp_c: Option<f64>,
    /// Number of "heavy" processes (>10% CPU) besides us.
    pub heavy_process_count: usize,
}

/// Shared system info handle. sysinfo::System is not Sync, so we wrap in Mutex.
pub struct SystemMonitor {
    sys: Mutex<System>,
    /// When the CPU counters were last refreshed. CPU usage is a DELTA between
    /// two refreshes; reading it too soon after the previous one yields 0.0.
    last_cpu_refresh: Mutex<Instant>,
    exclude_benchmark_owner: bool,
    #[cfg(not(target_os = "windows"))]
    components: Mutex<Option<sysinfo::Components>>,
    #[cfg(target_os = "windows")]
    has_cpu_temp: std::sync::atomic::AtomicBool,
    #[cfg(target_os = "macos")]
    cpu_counters: Mutex<cpu_counters::CpuCounters>,
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SystemMonitor>();
};

fn is_cpu_temp_label(label: &str) -> bool {
    let label = label.to_ascii_lowercase();
    label.contains("cpu")
        || label.contains("core")
        || label.contains("package")
        || label.contains("tctl")
}

fn read_cpu_temp(components: &sysinfo::Components) -> Option<f64> {
    components
        .iter()
        .filter(|c| is_cpu_temp_label(c.label()))
        .filter_map(|c| c.temperature())
        .map(f64::from)
        .reduce(f64::max)
}

impl SystemMonitor {
    fn process_refresh_kind() -> sysinfo::ProcessRefreshKind {
        // CPU usage + accumulated CPU time + basic process metadata (pid, parent,
        // name, start_time) without enumerating Linux userland tasks or reading
        // cmdline/environ/exe/cwd/root/disk/memory across every process on the host.
        sysinfo::ProcessRefreshKind::nothing().with_cpu()
    }

    fn refresh_kind() -> sysinfo::RefreshKind {
        sysinfo::RefreshKind::nothing()
            .with_cpu(sysinfo::CpuRefreshKind::nothing().with_cpu_usage())
            .with_memory(sysinfo::MemoryRefreshKind::nothing().with_ram())
            .with_processes(Self::process_refresh_kind())
    }

    pub fn new() -> Self {
        let sys = System::new_with_specifics(Self::refresh_kind()); // establishes the first CPU sample
        let initial_components = sysinfo::Components::new_with_refreshed_list();
        let has_sensor = read_cpu_temp(&initial_components).is_some();
        #[cfg(target_os = "macos")]
        let cpu_counters = cpu_counters::CpuCounters::new(
            Instant::now(),
            sys.processes()
                .values()
                .map(|p| (p.pid(), p.start_time(), p.accumulated_cpu_time())),
        );
        Self {
            #[cfg(target_os = "macos")]
            cpu_counters: Mutex::new(cpu_counters),
            #[cfg(not(target_os = "windows"))]
            components: Mutex::new(has_sensor.then_some(initial_components)),
            #[cfg(target_os = "windows")]
            has_cpu_temp: std::sync::atomic::AtomicBool::new(has_sensor),
            sys: Mutex::new(sys),
            last_cpu_refresh: Mutex::new(Instant::now()),
            exclude_benchmark_owner: false,
        }
    }

    pub(crate) fn for_benchmark() -> Self {
        Self {
            exclude_benchmark_owner: true,
            ..Self::new()
        }
    }

    /// Refresh and snapshot current system state.
    ///
    /// Blocks for up to `sysinfo::MINIMUM_CPU_UPDATE_INTERVAL` (200 ms) when
    /// called sooner than that after the previous refresh. That wait is
    /// load-bearing, not politeness: `cpu_usage()` is computed from the delta
    /// between two refreshes, so a refresh that lands inside the minimum
    /// interval reports **0.0% on every core regardless of actual load**.
    ///
    /// This silently disabled the CPU half of `ResourceGate` for its whole
    /// life — `ResourceGate::new(cfg).check()` constructs a monitor and reads
    /// one snapshot immediately, so `cpu_load` was always 0.0 and
    /// `max_cpu_load` never tripped. Caught 2026-08-03 when a five-box
    /// zensysbench comparison gated 0 of 205 cells while the dev box sat at
    /// load 17 (measured: first snapshot 0.000, second 0.059, loadavg 2.65).
    /// A gate that cannot see the busiest box on the LAN is worse than no
    /// gate — it certifies contaminated numbers as clean.
    pub fn snapshot(&self) -> SystemState {
        self.snapshot_excluding_processes(&[])
    }

    /// Snapshot foreign resource activity while supervising external workers.
    ///
    /// Excludes the listed process leaders, their live descendants and this
    /// supervisor from CPU/heavy-process admission. RAM and temperature remain
    /// global. Linux task entries are never subtracted twice. Missing/exited
    /// workers cannot be subtracted, so their remaining interval CPU is treated
    /// conservatively as foreign load. An empty list preserves [`Self::snapshot`].
    pub fn snapshot_excluding_processes(&self, workers: &[u32]) -> SystemState {
        self.snapshot_inner(workers, false).0
    }

    pub(crate) fn time_until_next_cpu_refresh(&self) -> std::time::Duration {
        let last = *self
            .last_cpu_refresh
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.saturating_sub(last.elapsed())
    }

    pub(crate) fn snapshot_with_process_evidence(&self) -> (SystemState, Option<ProcessEvidence>) {
        self.snapshot_inner(&[], std::env::var_os("ZENBENCH_GATE_DIAGNOSTICS").is_some())
    }

    fn snapshot_inner(
        &self,
        workers: &[u32],
        retain_processes: bool,
    ) -> (SystemState, Option<ProcessEvidence>) {
        let mut previous_refresh = *self
            .last_cpu_refresh
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut since_last_refresh = previous_refresh.elapsed();
        if since_last_refresh < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL - since_last_refresh);
        }
        let mut refresh_started = Instant::now();
        #[cfg(target_os = "macos")]
        let mut restarted = false;
        let mut sys = match self.sys.lock() {
            Ok(sys) => sys,
            Err(poisoned) => {
                // A refresh may have advanced only some CPU counters. Start a
                // new interval before using the counters for admission.
                let mut sys = poisoned.into_inner();
                *sys = System::new_with_specifics(Self::refresh_kind());
                previous_refresh = Instant::now();
                std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
                since_last_refresh = previous_refresh.elapsed();
                refresh_started = Instant::now();
                #[cfg(target_os = "macos")]
                {
                    restarted = true;
                }
                self.sys.clear_poison();
                sys
            }
        };
        sys.refresh_cpu_usage();
        let cpu_refresh_elapsed = refresh_started.elapsed();
        let global_agg_before_procs = f64::from(sys.global_cpu_usage());
        let memory_started = Instant::now();
        sys.refresh_memory_specifics(sysinfo::MemoryRefreshKind::nothing().with_ram());
        let memory_refresh_elapsed = memory_started.elapsed();
        let procs_started = Instant::now();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            Self::process_refresh_kind(),
        );
        #[cfg(target_os = "macos")]
        let process_sample_at = Instant::now();
        let procs_refresh_elapsed = procs_started.elapsed();
        let refresh_finished = Instant::now();
        *self
            .last_cpu_refresh
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = refresh_finished;
        let system_refresh_elapsed = refresh_started.elapsed();
        let global_agg_after_procs = f64::from(sys.global_cpu_usage());

        let cpus = sys.cpus();
        let cpu_load = if cpus.is_empty() {
            0.0
        } else {
            cpus.iter().map(|c| c.cpu_usage() as f64).sum::<f64>() / cpus.len() as f64 / 100.0
        };

        let available_ram_bytes = sys.available_memory();
        let total_ram_bytes = sys.total_memory();

        // CPU temperature: reuse discovered sensor handles when present; skip
        // repeated IOKit/sysfs discovery when the platform exposes no CPU temp
        // sensor (e.g. Apple Silicon M-series returning None after ~40ms IOHID scan).
        let components_started = Instant::now();
        #[cfg(not(target_os = "windows"))]
        let cpu_temp_c = {
            let mut guard = match self.components.lock() {
                Ok(components) => components,
                Err(poisoned) => {
                    let mut guard = poisoned.into_inner();
                    let components = sysinfo::Components::new_with_refreshed_list();
                    *guard = read_cpu_temp(&components).is_some().then_some(components);
                    self.components.clear_poison();
                    guard
                }
            };
            if let Some(components) = guard.as_mut() {
                for component in components.list_mut() {
                    if is_cpu_temp_label(component.label()) {
                        component.refresh();
                    }
                }
                read_cpu_temp(components)
            } else {
                None
            }
        };
        #[cfg(target_os = "windows")]
        let cpu_temp_c = if self.has_cpu_temp.load(std::sync::atomic::Ordering::Relaxed) {
            read_cpu_temp(&sysinfo::Components::new_with_refreshed_list())
        } else {
            None
        };
        let components_elapsed = components_started.elapsed();

        // Registered launcher/worker PIDs are part of this benchmark's work.
        // Their CPU counters use the same refresh interval as global CPU use.
        // Keep temperature/RAM checks global and every unregistered process visible.
        let mut owned = std::env::var("ZENBENCH_LAUNCHER_PIDS")
            .map(|s| crate::gate::parse_launcher_pids(&s))
            .unwrap_or_default();
        // A standalone monitor retains its global-load contract. Only a
        // launcher that explicitly registers workers admits its own CPU work.
        owned.extend(workers.iter().copied().map(sysinfo::Pid::from_u32));
        if !workers.is_empty() {
            loop {
                let children: Vec<_> = sys
                    .processes()
                    .values()
                    .filter(|p| p.thread_kind() != Some(sysinfo::ThreadKind::Userland))
                    .filter(|p| p.parent().is_some_and(|id| owned.contains(&id)))
                    .map(|p| p.pid())
                    .filter(|id| !owned.contains(id))
                    .collect();
                if children.is_empty() {
                    break;
                }
                owned.extend(children);
            }
        }
        if self.exclude_benchmark_owner || !owned.is_empty() {
            if let Ok(pid) = sysinfo::get_current_pid() {
                owned.push(pid);
            }
        }
        // Linux exposes user threads as additional process entries. Leaders
        // already aggregate their CPU use: count each process once, including
        // foreign processes, and retain foreign thread CPU in global load.
        let user_tasks = process_task_pids(&sys);
        #[cfg(target_os = "macos")]
        let process_rates = {
            let mut counters = self
                .cpu_counters
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let observations = sys
                .processes()
                .values()
                .map(|p| (p.pid(), p.start_time(), p.accumulated_cpu_time()));
            if restarted {
                *counters = cpu_counters::CpuCounters::new(process_sample_at, observations);
                Default::default()
            } else {
                counters.refresh(process_sample_at, observations)
            }
        };
        let global_cpu_fraction = cpu_load;
        let process_percent = |p: &sysinfo::Process| {
            #[cfg(target_os = "macos")]
            let percent = cpu_counters::conservative_percent(
                f64::from(p.cpu_usage()),
                process_rates.get(&p.pid()).copied(),
                owned.contains(&p.pid()),
            );
            #[cfg(not(target_os = "macos"))]
            let percent = f64::from(p.cpu_usage());
            percent
        };
        let (cpu_load, heavy_process_count) = foreign_activity(
            cpu_load,
            cpus.len(),
            sys.processes()
                .values()
                .map(|p| (p.pid(), process_percent(p))),
            &owned,
            &user_tasks,
        );
        if std::env::var_os("ZENBENCH_GATE_TRACE").is_some() {
            let owned_cpu_pct: f64 = sys
                .processes()
                .values()
                .filter(|p| owned.contains(&p.pid()))
                .map(|p| f64::from(p.cpu_usage()))
                .sum();
            let visible_foreign_cpu_pct: f64 = sys
                .processes()
                .values()
                .filter(|p| !owned.contains(&p.pid()) && !user_tasks.contains(&p.pid()))
                .map(|p| f64::from(p.cpu_usage()))
                .sum();
            let unattributed_cpu_frac = if cpus.is_empty() {
                0.0
            } else {
                (cpu_load - visible_foreign_cpu_pct / cpus.len() as f64 / 100.0).max(0.0)
            };
            eprintln!(
                "[zenbench gate] sampler raw: since_last_refresh={since_last_refresh:?} \
                 cpu_refresh={cpu_refresh_elapsed:?} mem_refresh={memory_refresh_elapsed:?} \
                 procs_refresh={procs_refresh_elapsed:?} system_refresh={system_refresh_elapsed:?} \
                 components_refresh={components_elapsed:?} logical_cores={} \
                 per_core_avg_frac={global_cpu_fraction} \
                 global_agg_frac_before_procs={} global_agg_frac_after_procs={} \
                 owned_cpu_pct={owned_cpu_pct} visible_foreign_cpu_pct={visible_foreign_cpu_pct} \
                 unattributed_cpu_frac={unattributed_cpu_frac} foreign_cpu_frac={cpu_load} \
                 heavy_processes={heavy_process_count}",
                cpus.len(),
                global_agg_before_procs / 100.0,
                global_agg_after_procs / 100.0
            );
            for process in sys
                .processes()
                .values()
                .filter(|p| owned.contains(&p.pid()))
            {
                eprintln!(
                    "[zenbench gate] owned pid={} name={:?} cpu_pct={} thread_kind={:?}",
                    process.pid(),
                    process.name(),
                    process.cpu_usage(),
                    process.thread_kind()
                );
            }
            let mut foreign: Vec<_> = sys
                .processes()
                .values()
                .filter(|p| {
                    !owned.contains(&p.pid())
                        && !user_tasks.contains(&p.pid())
                        && p.cpu_usage() > 0.0
                })
                .collect();
            foreign.sort_by(|a, b| b.cpu_usage().total_cmp(&a.cpu_usage()));
            for process in foreign.into_iter().take(8) {
                eprintln!(
                    "[zenbench gate] foreign pid={} name={:?} cpu_pct={} thread_kind={:?}",
                    process.pid(),
                    process.name(),
                    process.cpu_usage(),
                    process.thread_kind()
                );
            }
        }

        let evidence = retain_processes.then(|| {
            struct CapturedOffender {
                pid: u32,
                start_unix_seconds: u64,
                name: std::ffi::OsString,
                cpu_percent: f64,
                cpus_allowed: Option<Vec<usize>>,
            }
            let mut offenders: Vec<CapturedOffender> = sys
                .processes()
                .values()
                .filter_map(|p| {
                    let pct = process_percent(p);
                    (!owned.contains(&p.pid())
                        && !user_tasks.contains(&p.pid())
                        && pct.is_finite()
                        && pct > 0.0)
                        .then(|| CapturedOffender {
                            pid: p.pid().as_u32(),
                            start_unix_seconds: p.start_time(),
                            name: p.name().to_os_string(),
                            cpu_percent: pct,
                            cpus_allowed: None,
                        })
                })
                .collect();
            offenders.sort_unstable_by(|a, b| {
                b.cpu_percent
                    .total_cmp(&a.cpu_percent)
                    .then_with(|| a.pid.cmp(&b.pid))
            });
            let truncated = offenders.len() > 8;
            offenders.truncate(8);
            #[cfg(target_os = "linux")]
            {
                let mut candidate_masks: Vec<Option<Vec<usize>>> = offenders
                    .iter()
                    .map(|o| read_linux_cpus_allowed(o.pid))
                    .collect();
                let pids: Vec<sysinfo::Pid> = offenders
                    .iter()
                    .map(|o| sysinfo::Pid::from_u32(o.pid))
                    .collect();
                if !pids.is_empty() {
                    sys.refresh_processes_specifics(
                        sysinfo::ProcessesToUpdate::Some(&pids),
                        true,
                        sysinfo::ProcessRefreshKind::nothing(),
                    );
                    for (entry, mask) in offenders.iter_mut().zip(candidate_masks.drain(..)) {
                        let same_process = sys
                            .process(sysinfo::Pid::from_u32(entry.pid))
                            .is_some_and(|p| p.start_time() == entry.start_unix_seconds);
                        if same_process {
                            entry.cpus_allowed = mask;
                        }
                    }
                }
            }
            ProcessEvidence::from_sorted_bounded(
                refresh_finished.duration_since(previous_refresh),
                offenders.iter().map(|o| {
                    (
                        o.pid,
                        o.start_unix_seconds,
                        o.name.as_os_str(),
                        o.cpu_percent,
                        o.cpus_allowed.clone(),
                    )
                }),
                truncated,
            )
        });
        (
            SystemState {
                cpu_load,
                available_ram_bytes,
                total_ram_bytes,
                cpu_temp_c,
                heavy_process_count,
            },
            evidence,
        )
    }
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct ProcessEvidence {
    pub(crate) observed_unix_ns: u128,
    pub(crate) interval_ns: u128,
    pub(crate) processes: Vec<ObservedProcess>,
    pub(crate) truncated: bool,
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct ObservedProcess {
    pub(crate) pid: u32,
    pub(crate) start_unix_seconds: u64,
    pub(crate) name: String,
    pub(crate) cpu_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cpus_allowed: Option<Vec<usize>>,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_cpu_list(text: &str) -> Option<Vec<usize>> {
    let mut cpus = Vec::new();
    for part in text.trim().split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((lo, hi)) = part.split_once('-') {
            let lo: usize = lo.trim().parse().ok()?;
            let hi: usize = hi.trim().parse().ok()?;
            if lo > hi || hi - lo > 1024 {
                return None;
            }
            for cpu in lo..=hi {
                cpus.push(cpu);
                if cpus.len() > 1024 {
                    return None;
                }
            }
        } else {
            let cpu: usize = part.parse().ok()?;
            cpus.push(cpu);
            if cpus.len() > 1024 {
                return None;
            }
        }
    }
    cpus.sort_unstable();
    cpus.dedup();
    (!cpus.is_empty()).then_some(cpus)
}

#[cfg(target_os = "linux")]
fn read_linux_cpus_allowed(pid: u32) -> Option<Vec<usize>> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let list = text
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))?;
    parse_cpu_list(list)
}

impl ProcessEvidence {
    fn from_sorted_bounded<'a>(
        interval: std::time::Duration,
        processes: impl Iterator<Item = (u32, u64, &'a std::ffi::OsStr, f64, Option<Vec<usize>>)>,
        truncated: bool,
    ) -> Self {
        Self {
            observed_unix_ns: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            interval_ns: interval.as_nanos(),
            truncated,
            processes: processes
                .take(8)
                .map(|(pid, start, name, cpu_percent, cpus_allowed)| {
                    let name = name.to_string_lossy();
                    let basename = name.rsplit(['/', '\\']).next().unwrap_or_default();
                    ObservedProcess {
                        pid,
                        start_unix_seconds: start,
                        name: basename
                            .chars()
                            .take(48)
                            .map(|c| {
                                if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                                    c
                                } else {
                                    '_'
                                }
                            })
                            .collect(),
                        cpu_percent,
                        cpus_allowed,
                    }
                })
                .collect(),
        }
    }

    #[cfg(test)]
    pub(crate) fn capture<'a>(
        interval: std::time::Duration,
        processes: impl Iterator<Item = (u32, u64, &'a std::ffi::OsStr, f64)>,
    ) -> Self {
        Self::capture_with_affinity(
            interval,
            processes.map(|(pid, start, name, pct)| (pid, start, name, pct, None)),
        )
    }

    #[cfg(test)]
    pub(crate) fn capture_with_affinity<'a>(
        interval: std::time::Duration,
        processes: impl Iterator<Item = (u32, u64, &'a std::ffi::OsStr, f64, Option<Vec<usize>>)>,
    ) -> Self {
        let mut processes: Vec<_> = processes.collect();
        processes.sort_unstable_by(|a, b| b.3.total_cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
        let truncated = processes.len() > 8;
        Self::from_sorted_bounded(interval, processes.into_iter(), truncated)
    }

    /// Render a JSON window including per-offender CPU affinity overlap when
    /// both `measurement_cpus` and an offender's `cpus_allowed` mask are known.
    pub(crate) fn to_json(&self, measurement_cpus: Option<&[usize]>) -> serde_json::Value {
        let processes: Vec<serde_json::Value> = self
            .processes
            .iter()
            .map(|p| {
                let affinity_overlap = match (measurement_cpus, p.cpus_allowed.as_deref()) {
                    (Some(m), Some(o)) if !m.is_empty() && !o.is_empty() => {
                        Some(o.iter().any(|cpu| m.contains(cpu)))
                    }
                    _ => None,
                };
                serde_json::json!({
                    "pid": p.pid,
                    "start_unix_seconds": p.start_unix_seconds,
                    "name": p.name,
                    "cpu_percent": p.cpu_percent,
                    "cpus_allowed": p.cpus_allowed,
                    "affinity_overlap": affinity_overlap,
                })
            })
            .collect();
        serde_json::json!({
            "observed_unix_ns": self.observed_unix_ns,
            "interval_ns": self.interval_ns,
            "processes": processes,
            "truncated": self.truncated,
        })
    }
}

// Process CPU percentages may exceed 100 for multithreaded work; global load
// is a fraction of all logical CPUs. Do not compare those units directly.
fn process_task_pids(sys: &System) -> Vec<sysinfo::Pid> {
    sys.processes()
        .values()
        .filter(|p| p.thread_kind() == Some(sysinfo::ThreadKind::Userland))
        .map(|p| p.pid())
        .collect()
}

pub(crate) const HEAVY_PROCESS_CPU_PERCENT: f64 = 10.0;

fn foreign_activity(
    global: f64,
    cores: usize,
    processes: impl IntoIterator<Item = (sysinfo::Pid, f64)>,
    owned: &[sysinfo::Pid],
    user_tasks: &[sysinfo::Pid],
) -> (f64, usize) {
    let mut own_pct = 0.0;
    let mut heavy = 0;
    for (pid, pct) in processes {
        if owned.contains(&pid) {
            own_pct += pct;
        } else if !user_tasks.contains(&pid) && pct > HEAVY_PROCESS_CPU_PERCENT {
            heavy += 1;
        }
    }
    let foreign = if cores == 0 {
        global
    } else {
        (global - own_pct / cores as f64 / 100.0).max(0.0)
    };
    (foreign, heavy)
}

#[cfg(test)]
mod owner_tests {
    use super::foreign_activity;
    #[cfg(target_os = "linux")]
    use super::process_task_pids;
    use sysinfo::Pid;

    #[test]
    fn process_diagnostics_bound_names_and_keep_original_identity() {
        let name = std::ffi::OsStr::new("/fixture/first\nline");
        let old = super::ProcessEvidence::capture(
            std::time::Duration::from_millis(200),
            (0..12).map(|i| (i, 100, name, f64::from(i))),
        );
        let new = super::ProcessEvidence::capture(
            std::time::Duration::from_millis(200),
            [(11, 200, std::ffi::OsStr::new("second"), 50.0)].into_iter(),
        );
        let old = serde_json::to_value(old).unwrap();
        let new = serde_json::to_value(new).unwrap();
        assert_eq!(old["truncated"], true);
        assert_eq!(old["processes"].as_array().unwrap().len(), 8);
        assert_eq!(old["processes"][0]["pid"], new["processes"][0]["pid"]);
        assert_eq!(old["processes"][0]["name"], "first_line");
        assert_eq!(old["processes"][0]["start_unix_seconds"], 100);
        assert_eq!(new["processes"][0]["start_unix_seconds"], 200);
    }

    #[test]
    fn parse_cpu_list_handles_ranges_and_rejects_malformed() {
        assert_eq!(
            super::parse_cpu_list("0-3,8,10-11\n"),
            Some(vec![0, 1, 2, 3, 8, 10, 11])
        );
        assert_eq!(super::parse_cpu_list("4-2"), None);
        assert_eq!(super::parse_cpu_list(""), None);
        assert_eq!(super::parse_cpu_list("abc"), None);
    }

    #[test]
    fn registered_mt_owner_does_not_hide_foreign_work() {
        let owner = Pid::from(11);
        let foreign = Pid::from(12);
        let (load, heavy) = foreign_activity(
            0.625,
            32,
            [(owner, 1600.0), (foreign, 400.0)],
            &[owner],
            &[],
        );
        assert_eq!(load, 0.125);
        assert_eq!(heavy, 1);
        let (load, heavy) =
            foreign_activity(0.625, 32, [(owner, 1600.0), (foreign, 400.0)], &[], &[]);
        assert_eq!(load, 0.625);
        assert_eq!(heavy, 2);
    }

    #[test]
    fn registered_tasks_are_not_double_subtracted_or_counted_as_rivals() {
        let owner = Pid::from(11);
        let task = Pid::from(13);
        let foreign = Pid::from(12);
        assert_eq!(
            foreign_activity(
                0.625,
                32,
                [(owner, 1600.0), (task, 800.0), (foreign, 400.0)],
                &[owner],
                &[task]
            ),
            (0.125, 1)
        );
        assert_eq!(
            foreign_activity(
                0.625,
                32,
                [(owner, 1600.0), (task, 800.0), (foreign, 400.0)],
                &[owner],
                &[]
            ),
            (0.125, 2)
        );
    }

    #[test]
    fn registering_an_absent_pid_cannot_reduce_foreign_load() {
        let absent = Pid::from(11);
        let foreign = Pid::from(12);
        assert_eq!(
            foreign_activity(0.5, 32, [(foreign, 1600.0)], &[absent], &[]),
            (0.5, 1)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn foreign_user_thread_is_not_a_second_process_owner() {
        let (release, stop) = std::sync::mpsc::channel::<()>();
        let (ready, started) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("zb-count-check".into())
            .spawn(move || {
                ready.send(()).unwrap();
                let _ = stop.recv();
            })
            .unwrap();
        started.recv().unwrap();
        let sys = sysinfo::System::new_all();
        let leader = sysinfo::get_current_pid().unwrap();
        let task = sys
            .process(leader)
            .unwrap()
            .tasks()
            .unwrap()
            .iter()
            .filter_map(|pid| sys.process(*pid))
            .find(|p| p.name() == "zb-count-check")
            .unwrap();
        assert_eq!(task.thread_kind(), Some(sysinfo::ThreadKind::Userland));
        // CPU percentages are fixtures; the real thread sleeps throughout.
        let tasks = process_task_pids(&sys);
        assert_eq!(
            foreign_activity(0.05, 32, [(leader, 20.0), (task.pid(), 20.0)], &[], &tasks),
            (0.05, 1)
        );
        drop(release);
        thread.join().unwrap();
    }

    #[test]
    fn two_foreign_process_owners_remain_two_after_task_deduplication() {
        let a = Pid::from(11);
        let at = Pid::from(12);
        let b = Pid::from(21);
        let bt = Pid::from(22);
        assert_eq!(
            foreign_activity(
                0.25,
                32,
                [(a, 400.0), (at, 400.0), (b, 400.0), (bt, 100.0)],
                &[],
                &[at, bt]
            ),
            (0.25, 2)
        );
        assert_eq!(
            foreign_activity(
                0.05,
                32,
                [(a, 20.0), (at, 20.0), (b, 20.0), (bt, 20.0)],
                &[],
                &[at, bt]
            ),
            (0.05, 2)
        );
    }
}

impl Default for SystemMonitor {
    fn default() -> Self {
        Self::new()
    }
}

/// Hardware fingerprint for testbed identification.
///
/// Stored in `SuiteResult` so baseline comparisons can detect when
/// the hardware has changed between runs.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[non_exhaustive]
pub struct Testbed {
    /// CPU model string (e.g., "AMD EPYC 7763 64-Core Processor").
    pub cpu_model: String,
    /// Target architecture (e.g., "x86_64", "aarch64").
    pub arch: String,
    /// Operating system (e.g., "linux", "windows", "macos").
    pub os: String,
    /// Logical (hyperthreaded) core count.
    pub logical_cores: usize,
    /// Physical core count.
    pub physical_cores: usize,
}

impl std::fmt::Display for Testbed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({}/{} cores, {}/{})",
            self.cpu_model, self.physical_cores, self.logical_cores, self.arch, self.os,
        )
    }
}

/// Detect the current hardware testbed.
pub fn detect_testbed() -> Testbed {
    let sys = System::new_all();
    let cpu_model = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let logical_cores = sys.cpus().len().max(1);
    let physical_cores = sysinfo::System::physical_core_count().unwrap_or(logical_cores);

    Testbed {
        cpu_model,
        arch: std::env::consts::ARCH.to_string(),
        os: std::env::consts::OS.to_string(),
        logical_cores,
        physical_cores,
    }
}

/// Detect if we're running in a CI environment.
/// Measure the timer resolution by finding the minimum non-zero delta
/// between consecutive `Instant::now()` calls.
///
/// Returns the resolution in nanoseconds. Typical values:
/// - Linux TSC: ~25ns
/// - macOS: ~40ns
/// - Windows QPC: ~300ns
pub fn timer_resolution_ns() -> u64 {
    let mut min_delta = u64::MAX;
    for _ in 0..1000 {
        let a = std::time::Instant::now();
        let b = std::time::Instant::now();
        let delta = b.duration_since(a).as_nanos() as u64;
        if delta > 0 && delta < min_delta {
            min_delta = delta;
        }
    }
    // Fallback: if all deltas were 0 (very fast timer), assume 1ns
    if min_delta == u64::MAX { 1 } else { min_delta }
}

pub fn detect_ci() -> Option<&'static str> {
    if std::env::var("GITHUB_ACTIONS").is_ok() {
        return Some("github-actions");
    }
    if std::env::var("GITLAB_CI").is_ok() {
        return Some("gitlab-ci");
    }
    if std::env::var("CIRCLECI").is_ok() {
        return Some("circleci");
    }
    if std::env::var("TRAVIS").is_ok() {
        return Some("travis-ci");
    }
    if std::env::var("JENKINS_URL").is_ok() {
        return Some("jenkins");
    }
    if std::env::var("BUILDKITE").is_ok() {
        return Some("buildkite");
    }
    if std::env::var("AZURE_PIPELINES").is_ok() || std::env::var("TF_BUILD").is_ok() {
        return Some("azure-pipelines");
    }
    if std::env::var("CI").is_ok() {
        return Some("unknown-ci");
    }
    None
}

/// Get the current git commit hash, if available.
pub fn git_commit_hash() -> Option<String> {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                String::from_utf8(o.stdout)
                    .ok()
                    .map(|s| s.trim().to_string())
            } else {
                None
            }
        })
}

/// Get the current git commit short hash.
pub fn git_short_hash() -> Option<String> {
    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                String::from_utf8(o.stdout)
                    .ok()
                    .map(|s| s.trim().to_string())
            } else {
                None
            }
        })
}
