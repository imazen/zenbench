//! Cooperative FIFO admission. The directory is a local-machine trust boundary.
//! Running reservations left by a crashed owner fail closed: its children may live.
#![cfg(not(target_arch = "wasm32"))]

use fs4::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LEASE: &str = "ZENBENCH_COORDINATION_LEASE";

#[derive(Serialize, Deserialize)]
struct Ticket {
    sequence: u64,
    pid: u32,
    start: u64,
    activity: String,
    running: bool,
    #[serde(default)]
    shared: bool,
}

pub(crate) struct Reservation {
    root: PathBuf,
    sequence: u64,
    guard: Option<File>,
    retain: bool,
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

pub(crate) fn directory() -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os("ZENBENCH_COORDINATION_DIR") {
        let path = PathBuf::from(value);
        if !path.is_absolute() || !path.is_dir() {
            return Err(io::Error::other(
                "ZENBENCH_COORDINATION_DIR must name an existing absolute local directory shared by all participants",
            ));
        }
        Ok(path)
    } else {
        let root = crate::paths::user_cache_dir().join("admission-v1");
        fs::create_dir_all(&root)?;
        Ok(root)
    }
}

fn process_table() -> sysinfo::System {
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        false,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    system
}

fn own_start_time() -> io::Result<u64> {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if let Some(&start) = START.get() {
        return Ok(start);
    }
    let our_pid = sysinfo::Pid::from_u32(std::process::id());
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[our_pid]),
        false,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    let start = system
        .process(our_pid)
        .ok_or_else(|| io::Error::other("cannot identify admission owner"))?
        .start_time();
    let _ = START.set(start);
    Ok(start)
}

impl Reservation {
    pub(crate) fn acquire(activity: &str, timeout: Duration) -> io::Result<Self> {
        Self::at_mode(directory()?, activity, timeout, true, false)
    }

    #[allow(dead_code)] // Used by the CLI binary (nice)
    pub(crate) fn acquire_shared(activity: &str, timeout: Duration) -> io::Result<Self> {
        Self::at_mode(directory()?, activity, timeout, true, true)
    }

    #[allow(dead_code)] // The CLI compiles this shared module independently.
    pub(crate) fn acquire_controlled(
        activity: &str,
        timeout: Duration,
        poll: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        Self::at_controlled(directory()?, activity, timeout, true, false, poll)
    }

    #[cfg(test)]
    pub(crate) fn at(
        root: PathBuf,
        activity: &str,
        timeout: Duration,
        inherit: bool,
    ) -> io::Result<Self> {
        Self::at_mode(root, activity, timeout, inherit, false)
    }

    pub(crate) fn at_mode(
        root: PathBuf,
        activity: &str,
        timeout: Duration,
        inherit: bool,
        shared: bool,
    ) -> io::Result<Self> {
        Self::at_controlled(root, activity, timeout, inherit, shared, &mut || Ok(()))
    }

    fn at_controlled(
        root: PathBuf,
        activity: &str,
        timeout: Duration,
        inherit: bool,
        shared: bool,
        poll: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        poll()?;
        let started = Instant::now();
        if inherit {
            if let Some(value) = std::env::var_os(LEASE) {
                let sequence = value
                    .to_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or_else(|| io::Error::other("invalid inherited admission reservation"))?;
                let record: Ticket =
                    serde_json::from_slice(&fs::read(root.join(format!("{sequence}.json")))?)?;
                let guard = open(&root.join(format!("{sequence}.guard")))?;
                if !matches!(
                    FileExt::try_lock(&guard),
                    Err(fs4::TryLockError::WouldBlock)
                ) || !record.running
                {
                    return Err(io::Error::other(
                        "inherited admission reservation is not held",
                    ));
                }
                let system = process_table();
                let mut cursor = sysinfo::Pid::from_u32(std::process::id());
                let mut ancestor = false;
                for _ in 0..256 {
                    let Some(process) = system.process(cursor) else {
                        break;
                    };
                    if cursor.as_u32() == record.pid && process.start_time() == record.start {
                        ancestor = true;
                        break;
                    }
                    let Some(parent) = process.parent() else {
                        break;
                    };
                    cursor = parent;
                }
                if !ancestor {
                    return Err(io::Error::other("admission owner is not a live ancestor"));
                }
                return Ok(Self {
                    root,
                    sequence,
                    guard: None,
                    retain: false,
                });
            }
        }
        // Resolve process identity before taking queue.lock so the filesystem
        // mutex is only ever held for fast metadata transactions.
        let start = own_start_time()?;
        // Declare the reservation before the control handle: on an early
        // return, the control lock must close before reservation cleanup tries
        // to take it. Normal completion and queue scans share that mutex.
        let mut reservation = Self {
            root: root.clone(),
            sequence: 0,
            guard: None,
            retain: false,
        };
        let control = open(&root.join("queue.lock"))?;
        // The control mutex only protects small filesystem transactions. Its
        // acquisition is bounded too, including an abandoned/stalled client.
        lock_controlled(&control, started, timeout, poll)?;
        let counter = root.join("sequence");
        let previous = match fs::read_to_string(&counter) {
            Ok(s) => s.parse::<u64>().map_err(io::Error::other)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        let sequence = previous
            .checked_add(1)
            .ok_or_else(|| io::Error::other("admission sequence exhausted"))?;
        fs::write(&counter, sequence.to_string())?;
        let guard = open(&root.join(format!("{sequence}.guard")))?;
        FileExt::lock(&guard)?;
        let mut record = Ticket {
            sequence,
            pid: std::process::id(),
            start,
            activity: activity.into(),
            running: false,
            shared,
        };
        let record_path = root.join(format!("{sequence}.json"));
        fs::write(&record_path, serde_json::to_vec(&record)?)?;
        reservation.sequence = sequence;
        reservation.guard = Some(guard);
        FileExt::unlock(&control)?;
        let mut announced = false;
        loop {
            lock_controlled(&control, started, timeout, poll)?;
            let mut blocked = None;
            for entry in fs::read_dir(&reservation.root)? {
                let path = entry?.path();
                if path.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                let bytes = match fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e),
                };
                let ticket: Ticket = serde_json::from_slice(&bytes)?;
                if ticket.sequence >= sequence {
                    continue;
                }
                let owner_guard =
                    open(&reservation.root.join(format!("{}.guard", ticket.sequence)))?;
                match FileExt::try_lock(&owner_guard) {
                    Ok(()) if !ticket.running => {
                        fs::remove_file(path)?;
                    }
                    Ok(()) => {
                        if !path.exists() {
                            continue;
                        } // owner completed during scan
                        return Err(io::Error::other(format!(
                            "orphaned running reservation {} ({}); verify all its work has stopped before removing {}",
                            ticket.sequence,
                            ticket.activity,
                            path.display()
                        )));
                    }
                    Err(fs4::TryLockError::WouldBlock) => {
                        // FIFO reader/writer admission:
                        // - Exclusive reservations wait on any earlier live ticket.
                        // - Shared reservations (e.g. `zenbench nice` builds) run
                        //   concurrently with other shared tickets, but yield FIFO
                        //   to any earlier exclusive benchmark ticket.
                        if !shared || !ticket.shared {
                            blocked = Some(ticket);
                        }
                    }
                    Err(fs4::TryLockError::Error(e)) => return Err(e),
                }
            }
            if blocked.is_none() {
                record.running = true;
                fs::write(&record_path, serde_json::to_vec(&record)?)?;
                FileExt::unlock(&control)?;
                // Once admitted, a crash must leave a running record. Normal
                // drop cleans it; launchers explicitly retain until reaped.
                reservation.retain = false;
                return Ok(reservation);
            }
            FileExt::unlock(&control)?;
            if !announced {
                let owner = blocked.unwrap();
                eprintln!(
                    "[zenbench] admission queued behind #{} {} (pid {}); directory={}",
                    owner.sequence,
                    owner.activity,
                    owner.pid,
                    reservation.root.display()
                );
                announced = true;
            }
            if started.elapsed() >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "admission deadline expired; task not started",
                ));
            }
            std::thread::sleep(
                Duration::from_millis(50).min(timeout.saturating_sub(started.elapsed())),
            );
        }
    }

    pub(crate) fn command(&self, command: &mut std::process::Command) {
        command
            .env("ZENBENCH_COORDINATION_DIR", &self.root)
            .env(LEASE, self.sequence.to_string());
    }

    pub(crate) fn retain_until_reaped(&mut self) {
        self.retain = true;
    }
    pub(crate) fn reaped(&mut self) {
        self.retain = false;
    }
}

fn lock_until(file: &File, start: Instant, timeout: Duration) -> io::Result<()> {
    lock_controlled(file, start, timeout, &mut || Ok(()))
}

fn lock_controlled(
    file: &File,
    start: Instant,
    timeout: Duration,
    poll: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<()> {
    loop {
        poll()?;
        match FileExt::try_lock(file) {
            Ok(()) => return Ok(()),
            Err(fs4::TryLockError::Error(e)) => return Err(e),
            Err(fs4::TryLockError::WouldBlock) => {}
        }
        if start.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "admission control deadline expired",
            ));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.guard.is_some() && !self.retain {
            let cleanup = (|| -> io::Result<()> {
                let control = open(&self.root.join("queue.lock"))?;
                lock_until(&control, Instant::now(), Duration::from_secs(60))?;
                // Windows rejects opening delete-pending files with AccessDenied.
                // Serialize deletion with admission's record/guard scan, rather
                // than interpreting that error as permission to start work.
                match fs::remove_file(self.root.join(format!("{}.json", self.sequence))) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                // A ticket number is never reused. Remove the record before
                // closing its guard so completion cannot look like an orphan.
                drop(self.guard.take());
                let _ = fs::remove_file(self.root.join(format!("{}.guard", self.sequence)));
                Ok(())
            })();
            if let Err(error) = cleanup {
                eprintln!(
                    "[zenbench] admission cleanup failed; reservation {} retained: {error}",
                    self.sequence
                );
            }
        }
    }
}

/// Queued owners are idle by protocol. Exclude only their benchmark-name match;
/// never subtract their CPU consumption from resource observations.
pub(crate) fn queued_pids(system: &sysinfo::System) -> Vec<sysinfo::Pid> {
    let Ok(root) = directory() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            if entry.path().extension()?.to_str()? != "json" {
                return None;
            }
            let ticket: Ticket = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            if ticket.running {
                return None;
            }
            let pid = sysinfo::Pid::from_u32(ticket.pid);
            if system.process(pid)?.start_time() != ticket.start {
                return None;
            }
            let guard = open(&root.join(format!("{}.guard", ticket.sequence))).ok()?;
            matches!(
                FileExt::try_lock(&guard),
                Err(fs4::TryLockError::WouldBlock)
            )
            .then_some(pid)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root(name: &str) -> PathBuf {
        let path = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("admission-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }
    #[test]
    fn live_owner_blocks_then_releases() {
        let root = root("live");
        let first = Reservation::at(root.clone(), "first", Duration::ZERO, false).unwrap();
        assert!(Reservation::at(root.clone(), "second", Duration::ZERO, false).is_err());
        drop(first);
        drop(Reservation::at(root.clone(), "third", Duration::ZERO, false).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn completion_waits_for_the_admission_scan_mutex() {
        let root = root("completion-scan");
        let first = Reservation::at(root.clone(), "owner", Duration::ZERO, false).unwrap();
        let control = open(&root.join("queue.lock")).unwrap();
        FileExt::lock(&control).unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            drop(first);
            finished_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            finished_rx.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(root.join("1.json").exists());
        let guard = open(&root.join("1.guard")).unwrap();
        assert!(matches!(
            FileExt::try_lock(&guard),
            Err(fs4::TryLockError::WouldBlock)
        ));
        drop(guard);
        FileExt::unlock(&control).unwrap();
        finished_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        handle.join().unwrap();
        assert!(!root.join("1.json").exists());
        assert!(!root.join("1.guard").exists());
        drop(control);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn abandoned_running_owner_never_becomes_permission() {
        let root = root("orphan");
        let mut first =
            Reservation::at(root.clone(), "external child", Duration::ZERO, false).unwrap();
        first.retain_until_reaped();
        drop(first);
        let error = Reservation::at(root.clone(), "benchmark", Duration::ZERO, false)
            .err()
            .unwrap();
        assert!(error.to_string().contains("orphaned running"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn registered_waiters_are_admitted_in_fifo_order() {
        let root = root("fifo");
        let first = Reservation::at(root.clone(), "owner", Duration::ZERO, false).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut handles = Vec::new();
        for n in 0..2 {
            let dir = root.clone();
            let tx = tx.clone();
            handles.push(std::thread::spawn(move || {
                let _reservation =
                    Reservation::at(dir, "waiter", Duration::from_secs(10), false).unwrap();
                tx.send(n).unwrap();
            }));
            let start = Instant::now();
            while !root.join(format!("{}.json", n + 2)).exists() {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(rx.try_recv().is_err());
        drop(first);
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), 0);
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), 1);
        for handle in handles {
            handle.join().unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn abandoned_queue_entry_is_pruned() {
        let root = root("queued");
        fs::write(root.join("sequence"), "1").unwrap();
        fs::write(
            root.join("1.json"),
            serde_json::to_vec(&Ticket {
                sequence: 1,
                pid: 0,
                start: 0,
                activity: "dead waiter".into(),
                running: false,
                shared: false,
            })
            .unwrap(),
        )
        .unwrap();
        drop(Reservation::at(root.clone(), "benchmark", Duration::ZERO, false).unwrap());
        assert!(!root.join("1.json").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_reservations_run_concurrently_and_yield_fifo_to_exclusive() {
        let root = root("shared-rw");
        let build1 =
            Reservation::at_mode(root.clone(), "build1", Duration::ZERO, false, true).unwrap();
        let build2 =
            Reservation::at_mode(root.clone(), "build2", Duration::ZERO, false, true).unwrap();

        // Exclusive benchmark queues behind both running shared builds.
        let (bench_tx, bench_rx) = std::sync::mpsc::channel();
        let (bench_done_tx, bench_done_rx) = std::sync::mpsc::channel();
        let dir = root.clone();
        let bench_handle = std::thread::spawn(move || {
            let res = Reservation::at_mode(dir, "benchmark", Duration::from_secs(10), false, false)
                .unwrap();
            bench_tx.send(()).unwrap();
            bench_done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            drop(res);
        });
        let wait_start = Instant::now();
        while !root.join("3.json").exists() {
            assert!(wait_start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(bench_rx.try_recv().is_err());

        // A new shared build queued AFTER the exclusive benchmark yields FIFO.
        let (build3_tx, build3_rx) = std::sync::mpsc::channel();
        let dir2 = root.clone();
        let build3_handle = std::thread::spawn(move || {
            let _res =
                Reservation::at_mode(dir2, "build3", Duration::from_secs(10), false, true).unwrap();
            build3_tx.send(()).unwrap();
        });
        let wait_start = Instant::now();
        while !root.join("4.json").exists() {
            assert!(wait_start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(build3_rx.try_recv().is_err());

        // Dropping both initial builds admits the exclusive benchmark, NOT build3.
        drop(build1);
        drop(build2);
        bench_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            build3_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "shared waiter behind exclusive benchmark must wait"
        );

        // Releasing the exclusive benchmark admits build3.
        bench_done_tx.send(()).unwrap();
        build3_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        bench_handle.join().unwrap();
        build3_handle.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn high_concurrency_threads_never_orphan_reservations() {
        let root = root("stress");
        let handles: Vec<_> = (0..24)
            .map(|i| {
                let dir = root.clone();
                std::thread::spawn(move || {
                    let _res = Reservation::at(
                        dir,
                        &format!("worker-{i}"),
                        Duration::from_secs(15),
                        false,
                    )
                    .unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let leftover: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        assert!(leftover.is_empty(), "leftover tickets: {leftover:?}");
        fs::remove_dir_all(root).unwrap();
    }
}
