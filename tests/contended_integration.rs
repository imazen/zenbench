//! Contended-host, restricted-permission, and nested-environment integration tests.
//!
//! Covers:
//! 1. Unwritable/file `HOME` fallback (like non-root containers with `HOME=/` or
//!    read-only rootfs): both native benchmarks and `zenbench nice` fall back to
//!    a user-scoped private temp directory and succeed cleanly.
//! 2. Uncooperative CPU contention: `GateConfig::informative()` finishes promptly
//!    without stalling while honestly flagging `unreliable=true`.
//! 3. Concurrent `zenbench nice` CLI processes run simultaneously via shared
//!    reservations and leave zero orphan tickets behind.
//! 4. Windows nested Job Objects: `zenbench nice` and `zenbench pair --accounting-scope`
//!    work cleanly when invoked inside an outer parent Job Object.

use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn contended_helper() {
    if std::env::var_os("ZENBENCH_CONTENDED_HOG").is_some() {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut acc = 1u64;
        while Instant::now() < deadline {
            for i in 0..200_000u64 {
                acc = acc.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(i);
            }
            std::hint::black_box(acc);
        }
        return;
    }

    if let Some(save_path) = std::env::var_os("ZENBENCH_CONTENDED_INFORMATIVE_SAVE") {
        let cfg = zenbench::GateConfig::informative().max_heavy_processes(0);
        let result = zenbench::run_gated(cfg, |suite| {
            suite.group("contended_info", |g| {
                g.config().max_rounds(8).min_rounds(4).expect_sub_ns(false);
                g.bench("work", |b| {
                    b.iter(|| {
                        std::thread::sleep(Duration::from_millis(50));
                        1u64
                    });
                });
            });
        });
        result.save(save_path).expect("save informative result");
        return;
    }

    if let Some(marker) = std::env::var_os("ZENBENCH_CONTENDED_EXCLUSIVE_MARKER") {
        let cfg = zenbench::GateConfig::disabled();
        let _result = zenbench::run_gated(cfg, move |suite| {
            suite.group("excl_fifo", move |g| {
                g.config().max_rounds(3).min_rounds(2).expect_sub_ns(false);
                g.bench("work", move |b| {
                    b.iter(|| {
                        let _ = std::fs::write(&marker, b"ran");
                        1u64
                    });
                });
            });
        });
        return;
    }

    if let Some(marker) = std::env::var_os("ZENBENCH_CONTENDED_BARRIER_WRITE") {
        std::fs::write(&marker, b"ready").expect("write barrier marker");
        if let Some(peer) = std::env::var_os("ZENBENCH_CONTENDED_BARRIER_WAIT") {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !std::path::Path::new(&peer).exists() {
                assert!(
                    Instant::now() < deadline,
                    "barrier peer/release file never appeared"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn wrapped_command(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    if let Some(runner) = std::env::var_os("ZENBENCH_AFFINITY_TEST_RUNNER") {
        let mut c = Command::new(runner);
        c.arg(exe);
        c
    } else {
        Command::new(exe)
    }
}

#[cfg(feature = "cli")]
fn append_target_exe(cmd: &mut Command, exe: impl AsRef<std::ffi::OsStr>) {
    if let Some(runner) = std::env::var_os("ZENBENCH_AFFINITY_TEST_RUNNER") {
        cmd.arg(runner);
    }
    cmd.arg(exe);
}

fn fresh_temp_dir(prefix: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn unwritable_home_falls_back_cleanly_for_native_and_cli() {
    let dir = fresh_temp_dir("zb-ro-home");
    // Using a regular file as HOME makes `$HOME/.cache/zenbench` unwritable on
    // every OS and even as root (cannot create a directory under a regular file).
    let fake_home_file = dir.join("not-a-dir");
    std::fs::write(&fake_home_file, b"file").unwrap();
    let save_path = dir.join("result.json");
    let exe = std::env::current_exe().unwrap();

    let out = wrapped_command(&exe)
        .args(["--exact", "contended_helper", "--nocapture"])
        .env("ZENBENCH_CONTENDED_INFORMATIVE_SAVE", &save_path)
        .env("HOME", &fake_home_file)
        .env_remove("XDG_CACHE_HOME")
        .env_remove("LOCALAPPDATA")
        .env_remove("ZENBENCH_COORDINATION_DIR")
        .env_remove("ZENBENCH_COORDINATION_LEASE")
        .env("ZENBENCH_CPU_POLICY", "unrestricted")
        .env("ZENBENCH_NO_SAVE", "1")
        .output()
        .expect("run native benchmark with unwritable HOME");
    assert!(
        out.status.success(),
        "native run failed under unwritable HOME:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(save_path.is_file());

    #[cfg(feature = "cli")]
    {
        let marker = dir.join("nice-ok.txt");
        let zb = env!("CARGO_BIN_EXE_zenbench");
        let mut cmd = wrapped_command(zb);
        cmd.args(["nice", "--wait", "15", "--"]);
        append_target_exe(&mut cmd, &exe);
        cmd.args(["--exact", "contended_helper", "--nocapture"])
            .env("ZENBENCH_CONTENDED_BARRIER_WRITE", &marker)
            .env("HOME", &fake_home_file)
            .env_remove("XDG_CACHE_HOME")
            .env_remove("LOCALAPPDATA")
            .env_remove("ZENBENCH_COORDINATION_DIR")
            .env_remove("ZENBENCH_COORDINATION_LEASE")
            // Also strip XDG_RUNTIME_DIR on Linux to exercise non-systemd container fallback.
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
        let out = cmd
            .output()
            .expect("run zenbench nice with unwritable HOME");
        assert!(
            out.status.success(),
            "zenbench nice failed under unwritable HOME / non-systemd:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(marker.is_file());
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn informative_gate_completes_under_contention_and_flags_unreliable() {
    let dir = fresh_temp_dir("zb-contended-info");
    std::fs::create_dir_all(dir.join("queue")).unwrap();
    let save_path = dir.join("result.json");
    let exe = std::env::current_exe().unwrap();

    let mut hog = wrapped_command(&exe)
        .args(["--exact", "contended_helper", "--nocapture"])
        .env("ZENBENCH_CONTENDED_HOG", "1")
        .spawn()
        .expect("spawn hog");
    std::thread::sleep(Duration::from_millis(350));

    let started = Instant::now();
    let out = wrapped_command(&exe)
        .args(["--exact", "contended_helper", "--nocapture"])
        .env("ZENBENCH_CONTENDED_INFORMATIVE_SAVE", &save_path)
        .env("ZENBENCH_COORDINATION_DIR", dir.join("queue"))
        .env_remove("ZENBENCH_COORDINATION_LEASE")
        .env("ZENBENCH_CPU_POLICY", "unrestricted")
        .env("ZENBENCH_NO_SAVE", "1")
        .output()
        .expect("run informative suite under contention");
    let elapsed = started.elapsed();

    let _ = hog.kill();
    let _ = hog.wait();

    assert!(
        out.status.success(),
        "informative suite failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        elapsed < Duration::from_secs(12),
        "informative mode stalled under contention ({elapsed:?})"
    );
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&save_path).unwrap()).unwrap();
    assert_eq!(saved["unreliable"], true);
    let samples = saved["comparisons"][0]["samples"].as_array().unwrap();
    assert!(
        samples
            .iter()
            .any(|s| s["gate_clean"] == serde_json::json!(false)),
        "expected at least one flagged round under contention: {samples:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "cli")]
#[test]
fn concurrent_nice_cli_jobs_overlap_and_yield_fifo_to_exclusive_bench() {
    let dir = fresh_temp_dir("zb-nice-overlap");
    let queue = dir.join("queue");
    std::fs::create_dir_all(&queue).unwrap();
    let m1 = dir.join("m1");
    let m2 = dir.join("m2");
    let release = dir.join("release");
    let bench_ran = dir.join("bench_ran");
    let exe = std::env::current_exe().unwrap();
    let zb = env!("CARGO_BIN_EXE_zenbench");

    let spawn_nice = |write_m: &std::path::Path| {
        let mut cmd = wrapped_command(zb);
        cmd.args(["nice", "--wait", "20", "--"]);
        append_target_exe(&mut cmd, &exe);
        cmd.args(["--exact", "contended_helper", "--nocapture"])
            .env("ZENBENCH_COORDINATION_DIR", &queue)
            .env_remove("ZENBENCH_COORDINATION_LEASE")
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env("ZENBENCH_CONTENDED_BARRIER_WRITE", write_m)
            .env("ZENBENCH_CONTENDED_BARRIER_WAIT", &release)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn zenbench nice")
    };

    let c1 = spawn_nice(&m1);
    let c2 = spawn_nice(&m2);

    // Both shared `nice` jobs must reach their start markers concurrently while
    // neither has been released yet.
    let deadline = Instant::now() + Duration::from_secs(15);
    while !(m1.exists() && m2.exists()) {
        assert!(
            Instant::now() < deadline,
            "shared `zenbench nice` jobs did not overlap concurrently (m1={}, m2={})",
            m1.exists(),
            m2.exists()
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    // Launch an exclusive native benchmark against the same queue while both
    // shared `nice` jobs are still active: it must wait until they finish.
    let bench = wrapped_command(&exe)
        .args(["--exact", "contended_helper", "--nocapture"])
        .env("ZENBENCH_CONTENDED_EXCLUSIVE_MARKER", &bench_ran)
        .env("ZENBENCH_COORDINATION_DIR", &queue)
        .env_remove("ZENBENCH_COORDINATION_LEASE")
        .env("ZENBENCH_CPU_POLICY", "unrestricted")
        .env("ZENBENCH_NO_SAVE", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn exclusive benchmark");

    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !bench_ran.exists(),
        "exclusive benchmark bypassed active shared `zenbench nice` reservations"
    );

    // Release both shared jobs; the queued exclusive benchmark should now run.
    std::fs::write(&release, b"go").unwrap();

    let o1 = c1.wait_with_output().unwrap();
    let o2 = c2.wait_with_output().unwrap();
    let ob = bench.wait_with_output().unwrap();
    assert!(
        o1.status.success(),
        "nice 1 failed: {}",
        String::from_utf8_lossy(&o1.stderr)
    );
    assert!(
        o2.status.success(),
        "nice 2 failed: {}",
        String::from_utf8_lossy(&o2.stderr)
    );
    assert!(
        ob.status.success(),
        "exclusive bench failed: {}",
        String::from_utf8_lossy(&ob.stderr)
    );
    assert!(
        bench_ran.exists(),
        "exclusive bench did not execute after shared jobs released"
    );

    let leftover: Vec<_> = std::fs::read_dir(&queue)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    assert!(leftover.is_empty(), "orphaned queue tickets: {leftover:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(all(windows, feature = "cli"))]
#[test]
fn windows_nested_job_supports_pair_accounting_and_nice() {
    let dir = fresh_temp_dir("zb-win-nested-job");
    let queue = dir.join("queue");
    std::fs::create_dir_all(&queue).unwrap();

    // Place this test process inside an outer Job Object (mirroring CI runners /
    // Task Scheduler / sandboxes) to verify nested Job creation works cleanly.
    let outer_job = win32job::Job::create().expect("create outer Job");
    outer_job
        .assign_current_process()
        .expect("assign outer Job");

    let zb = env!("CARGO_BIN_EXE_zenbench");
    let nice_out = Command::new(zb)
        .args(["nice", "--wait", "15", "--", "cmd.exe", "/C", "echo ok"])
        .env("ZENBENCH_COORDINATION_DIR", &queue)
        .env_remove("ZENBENCH_COORDINATION_LEASE")
        .output()
        .expect("run zenbench nice inside outer Job");
    assert!(
        nice_out.status.success(),
        "nested Job zenbench nice failed: {}",
        String::from_utf8_lossy(&nice_out.stderr)
    );

    let plan = serde_json::json!({
        "schema": 1,
        "baseline": {
            "id": "base",
            "program": "C:\\Windows\\System32\\cmd.exe",
            "args": ["/C", "echo elapsed_ms=10.0"],
            "revision": "nested-job",
            "timeout_seconds": 15
        },
        "candidates": [{
            "id": "cand",
            "program": "C:\\Windows\\System32\\cmd.exe",
            "args": ["/C", "echo elapsed_ms=10.0"],
            "revision": "nested-job",
            "timeout_seconds": 15
        }],
        "cases": [{"id": "c0"}],
        "metric": {
            "extract": {"kind": "prefix", "prefix": "elapsed_ms="},
            "unit": "ms",
            "expected": 1,
            "divide_by": 1,
            "resolution": 0.01
        },
        "check": {"kind": "files", "paths": ["out.txt"]},
        "warmup": "dry-run only",
        "blocks": 5,
        "aa": true,
        "deadline_seconds": 60,
        "confirmation": {
            "margin_pct": 5.0,
            "control_margin_pct": 5.0,
            "family_confidence": 0.95,
            "scope": "nested-job-v1",
            "accept": "equivalence"
        }
    });
    let plan_path = dir.join("plan.json");
    std::fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
    let pair_out = Command::new(zb)
        .args([
            "pair",
            plan_path.to_str().unwrap(),
            "--mode=confirm",
            "--accounting-scope",
            "--dry-run",
        ])
        .env("ZENBENCH_COORDINATION_DIR", &queue)
        .env_remove("ZENBENCH_COORDINATION_LEASE")
        .env("ZENBENCH_CPU_POLICY", "unrestricted")
        .output()
        .expect("run zenbench pair --accounting-scope inside outer Job");
    assert!(
        pair_out.status.success(),
        "nested Job pair --accounting-scope failed: {}",
        String::from_utf8_lossy(&pair_out.stderr)
    );
    let preview: serde_json::Value = serde_json::from_slice(&pair_out.stdout).unwrap();
    assert_eq!(
        preview["resource_accounting"],
        "windows-job-object-accounting"
    );

    drop(outer_job);
    let _ = std::fs::remove_dir_all(&dir);
}
