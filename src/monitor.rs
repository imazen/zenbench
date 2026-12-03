//! Resource observations collected independently of benchmark-round scheduling.
use crate::platform::{ProcessEvidence, SystemMonitor, SystemState};
use std::collections::VecDeque;
use std::sync::{
    Arc, Condvar, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(crate) struct SequencedObservation {
    pub(crate) seq: u64,
    pub(crate) observed_at: Instant,
    pub(crate) state: SystemState,
    pub(crate) processes: Option<Arc<ProcessEvidence>>,
}

const MAX_HISTORY: usize = 256;

struct MonitorState {
    next_seq: u64,
    latest: Option<SequencedObservation>,
    history: VecDeque<SequencedObservation>,
}

impl MonitorState {
    fn new() -> Self {
        Self {
            next_seq: 1,
            latest: None,
            history: VecDeque::new(),
        }
    }

    fn push(
        &mut self,
        observed_at: Instant,
        state: SystemState,
        processes: Option<Arc<ProcessEvidence>>,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let obs = SequencedObservation {
            seq,
            observed_at,
            state,
            processes,
        };
        if self.history.len() >= MAX_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(obs.clone());
        self.latest = Some(obs);
        seq
    }
}

pub(crate) struct Monitor {
    state: Arc<(Mutex<MonitorState>, Condvar)>,
    stop: Arc<AtomicBool>,
    // Mutex supplies an unwind boundary for the opaque JoinHandle. No monitor
    // mutation exposes partially updated state: observations use their own Mutex,
    // shutdown uses an atomic, and this handle is consumed only under &mut self.
    worker: Mutex<Option<JoinHandle<()>>>,
    /// The sampler thread's effective mask, reported back through the startup
    /// channel after the requested pin (or inherited mask) took effect.
    /// `None` only if the affinity read itself failed.
    pub(crate) observer_effective_cpus: Option<Vec<usize>>,
}

impl Monitor {
    /// `observer_cpus` pins the sampler thread to CPUs inside the already
    /// verified process boundary but outside the coordinator/measurement
    /// mask (see [`CpuPlacement::select_observer`](crate::platform::CpuPlacement)).
    /// Selection outside the coordinator mask is not guaranteed dedicated
    /// isolation — external pools may already run there. `None` keeps the
    /// coordinator's pre-group inherited mask. The pin is applied before
    /// `SystemMonitor::for_benchmark()`, so the first CPU-delta interval and
    /// every refresh run on the observer CPUs. A refused mask reports through
    /// the startup channel, the worker is joined, and startup aborts — never
    /// a silent fallback onto the measured CPUs.
    pub(crate) fn start(observer_cpus: Option<Vec<usize>>) -> Self {
        let state = Arc::new((Mutex::new(MonitorState::new()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let target = state.clone();
        let done = stop.clone();
        let (ready, receive) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("resource-sampler".into())
            .spawn(move || {
                let _pin = match &observer_cpus {
                    Some(cpus) => match crate::platform::pin_current_thread(cpus) {
                        Ok(guard) => Some(guard),
                        Err(error) => {
                            let _ = ready.try_send(Err(format!(
                                "resource sampler affinity {cpus:?} refused: {error}"
                            )));
                            return;
                        }
                    },
                    None => None,
                };
                #[cfg(target_os = "macos")]
                let _qos = crate::platform::set_current_thread_qos(
                    crate::platform::ThreadQos::Background,
                )
                .ok();
                let effective = crate::platform::current_thread_affinity().ok();
                if std::env::var_os("ZENBENCH_GATE_TRACE").is_some() {
                    match &observer_cpus {
                        Some(cpus) => eprintln!(
                            "[zenbench gate] sampler affinity requested={cpus:?} effective={effective:?}"
                        ),
                        None => eprintln!(
                            "[zenbench gate] sampler affinity inherited effective={effective:?}"
                        ),
                    }
                    #[cfg(target_os = "macos")]
                    eprintln!(
                        "[zenbench gate] sampler qos={:?}",
                        crate::platform::current_thread_qos().ok()
                    );
                }
                let monitor = SystemMonitor::for_benchmark();
                while !done.load(Ordering::Acquire) {
                    let wait = monitor.time_until_next_cpu_refresh();
                    if !wait.is_zero() {
                        let (lock, cvar) = &*target;
                        let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        drop(
                            cvar.wait_timeout_while(guard, wait, |_| !done.load(Ordering::Acquire))
                                .unwrap_or_else(PoisonError::into_inner),
                        );
                        if done.load(Ordering::Acquire) {
                            break;
                        }
                    }
                    let (snapshot, processes) = monitor.snapshot_with_process_evidence();
                    {
                        let (lock, cvar) = &*target;
                        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        guard.push(Instant::now(), snapshot, processes.map(Arc::new));
                        cvar.notify_all();
                    }
                    let _ = ready.try_send(Ok(effective.clone()));
                }
            })
            .expect("cannot start resource sampler");
        // The first CPU delta must span a real observation interval. This one
        // startup wait precedes warmup, never occurs between measured rounds.
        let observer_effective_cpus = match receive
            .recv()
            .expect("resource sampler failed before its initial observation")
        {
            Ok(effective) => effective,
            Err(error) => {
                let _ = worker.join();
                panic!("{error}");
            }
        };
        Self {
            state,
            stop,
            worker: Mutex::new(Some(worker)),
            observer_effective_cpus,
        }
    }

    #[cfg(test)]
    pub(crate) fn synthetic(initial: SystemState) -> Self {
        let mut inner = MonitorState::new();
        inner.push(Instant::now(), initial, None);
        Self {
            state: Arc::new((Mutex::new(inner), Condvar::new())),
            stop: Arc::new(AtomicBool::new(false)),
            worker: Mutex::new(None),
            observer_effective_cpus: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn push_synthetic(&self, observed_at: Instant, snapshot: SystemState) -> u64 {
        self.push_synthetic_with_evidence(observed_at, snapshot, None)
    }

    #[cfg(test)]
    pub(crate) fn push_synthetic_with_evidence(
        &self,
        observed_at: Instant,
        snapshot: SystemState,
        processes: Option<Arc<ProcessEvidence>>,
    ) -> u64 {
        let (lock, cvar) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let seq = guard.push(observed_at, snapshot, processes);
        cvar.notify_all();
        seq
    }

    #[allow(dead_code)] // Used by unit tests
    pub(crate) fn latest(&self) -> Option<(Duration, SystemState, Option<Arc<ProcessEvidence>>)> {
        self.latest_with_seq()
            .map(|(obs, age)| (age, obs.state, obs.processes))
    }

    pub(crate) fn latest_with_seq(&self) -> Option<(SequencedObservation, Duration)> {
        let guard = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        let obs = guard.latest.as_ref()?;
        let age = obs.observed_at.elapsed();
        (age <= Duration::from_secs(1)).then(|| (obs.clone(), age))
    }

    /// Return all retained observations completed strictly after `after_seq`.
    pub(crate) fn observations_since(&self, after_seq: u64) -> Vec<SequencedObservation> {
        let guard = self.state.0.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .history
            .iter()
            .filter(|obs| obs.seq > after_seq)
            .cloned()
            .collect()
    }

    /// Wait until an observation completes at or after `after_time` (or `timeout` elapses).
    ///
    /// Used once after the final measurement round so an interloper that began
    /// during the final round is observed across the closing CPU-delta interval.
    pub(crate) fn wait_for_observation_after(
        &self,
        after_time: Instant,
        timeout: Duration,
    ) -> Option<SequencedObservation> {
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(obs) = guard.latest.as_ref() {
                if obs.observed_at >= after_time {
                    return Some(obs.clone());
                }
            }
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (new_guard, wait_res) = cvar
                .wait_timeout(guard, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            guard = new_guard;
            if wait_res.timed_out() {
                return guard
                    .latest
                    .as_ref()
                    .filter(|obs| obs.observed_at >= after_time)
                    .cloned();
            }
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.state.1.notify_all();
        if let Some(worker) = self
            .worker
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_reads_do_not_advance_or_wait_for_cpu_refresh() {
        let monitor = Monitor::start(None);
        let first = monitor
            .state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .latest
            .as_ref()
            .unwrap()
            .observed_at;
        for _ in 0..100 {
            assert!(monitor.latest().is_some());
        }
        // Directly control the cached observation instead of a timing threshold.
        monitor.stop.store(true, Ordering::Release);
        let mut monitor = monitor;
        monitor
            .worker
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap()
            .join()
            .unwrap();
        monitor
            .state
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .latest
            .as_mut()
            .unwrap()
            .observed_at = first - Duration::from_secs(2);
        assert!(
            monitor.latest().is_none(),
            "stale observations must be unknown"
        );
    }

    #[test]
    fn poisoned_observation_lock_preserves_history() {
        let state = SystemState {
            cpu_load: 0.0,
            available_ram_bytes: 4096,
            total_ram_bytes: 8192,
            cpu_temp_c: None,
            heavy_process_count: 0,
        };
        let monitor = Monitor::synthetic(state.clone());
        let last = monitor.observations_since(0)[0].clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = monitor
                .state
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            panic!("interrupt an observation reader");
        }));
        assert!(result.is_err());
        assert!(monitor.state.0.is_poisoned());

        assert_eq!(monitor.observations_since(0)[0].seq, last.seq);
        let next = monitor.push_synthetic(last.observed_at, state);
        assert_eq!(next, last.seq + 1);
        let waited = monitor
            .wait_for_observation_after(last.observed_at, Duration::ZERO)
            .unwrap();
        assert_eq!(waited.seq, next);
    }

    #[test]
    fn observations_since_retains_intermediate_snapshots() {
        let clean = SystemState {
            cpu_load: 0.01,
            available_ram_bytes: 8 * 1024 * 1024 * 1024,
            total_ram_bytes: 16 * 1024 * 1024 * 1024,
            cpu_temp_c: None,
            heavy_process_count: 0,
        };
        let noisy = SystemState {
            cpu_load: 0.85,
            heavy_process_count: 2,
            ..clean.clone()
        };
        let monitor = Monitor::synthetic(clean.clone());
        let (obs0, _) = monitor.latest_with_seq().unwrap();
        assert!(monitor.observations_since(obs0.seq).is_empty());

        let t1 = Instant::now();
        monitor.push_synthetic(t1, noisy);
        let t2 = Instant::now();
        monitor.push_synthetic(t2, clean);

        let mid = monitor.observations_since(obs0.seq);
        assert_eq!(mid.len(), 2);
        assert!(mid[0].state.cpu_load > 0.80);
        assert!(mid[1].state.cpu_load < 0.05);
    }

    #[test]
    fn wait_for_observation_after_wakes_on_fresh_sample() {
        let monitor = Monitor::start(None);
        let marker = Instant::now();
        let obs = monitor
            .wait_for_observation_after(marker, Duration::from_secs(2))
            .expect("sampler must publish a post-marker observation");
        assert!(obs.observed_at >= marker);
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn pinned_sampler_reports_its_mask_and_survives_the_group_pin() {
        let original = crate::platform::current_thread_affinity().unwrap();
        if original.len() >= 2 {
            let observer = vec![original[1]];
            let monitor = Monitor::start(Some(observer.clone()));
            // The startup result carries the worker's live mask, exactly the
            // requested CPUs — read back after the pin, never assumed.
            assert_eq!(
                monitor.observer_effective_cpus.as_deref(),
                Some(observer.as_slice()),
                "sampler must run on the requested observer mask"
            );
            assert_eq!(
                crate::platform::current_thread_affinity().unwrap(),
                original,
                "starting the sampler must not change the coordinator mask"
            );
            // After the coordinator enters the narrowed group mask the
            // sampler's reported mask stays on the observer CPUs — it did
            // not inherit the group pin (it spawned before it).
            let _group = crate::platform::GroupAffinityGuard::enter(Some(&[original[0]]))
                .expect("test host must allow group pinning");
            assert_eq!(
                monitor.observer_effective_cpus.as_deref(),
                Some(observer.as_slice()),
                "sampler mask must not follow the group pin"
            );
        } else {
            // Single-CPU host: the engine selects the inherited fallback, so
            // `None` must leave the sampler on the coordinator's mask.
            let monitor = Monitor::start(None);
            assert_eq!(
                monitor.observer_effective_cpus.as_deref(),
                Some(original.as_slice()),
                "unpinned sampler must inherit the coordinator's mask"
            );
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn unpinned_sampler_reports_the_inherited_pregroup_mask() {
        let original = crate::platform::current_thread_affinity().unwrap();
        let monitor = Monitor::start(None);
        assert_eq!(
            monitor.observer_effective_cpus.as_deref(),
            Some(original.as_slice()),
            "fallback must be the coordinator's pre-group mask, not a narrowed one"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn refused_observer_mask_aborts_and_joins_the_worker() {
        let before = crate::platform::current_thread_affinity().unwrap();
        let result = std::panic::catch_unwind(|| Monitor::start(Some(vec![usize::MAX])));
        let panic = result.err().expect("an impossible CPU must be refused");
        let message = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        assert!(
            message.contains("refused"),
            "panic must carry the pin refusal: {message}"
        );
        // Joined before propagating: a second start succeeds and observes.
        let monitor = Monitor::start(None);
        assert!(monitor.latest().is_some());
        assert_eq!(
            crate::platform::current_thread_affinity().unwrap(),
            before,
            "failed startup must not change the coordinator mask"
        );
    }
}
