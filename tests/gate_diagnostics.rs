//! Acceptance test for #42: an intentionally competing child process invalidates
//! a native run, and the saved result retains bounded process evidence identifying
//! the exact offending child PID + start time + thresholds after the child exits.

use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn competing_child_diagnostics_helper() {
    if std::env::var_os("ZENBENCH_TEST_COMPETING_HOG").is_some() {
        // Burn 100% of one core until signaled or 15s safety ceiling elapses.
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

    if let Some(save_path) = std::env::var_os("ZENBENCH_TEST_DIAG_SAVE") {
        let cfg = zenbench::GateConfig::strict()
            .max_heavy_processes(0)
            .max_wait(Duration::ZERO);
        let result = zenbench::run_gated(cfg, |suite| {
            suite.group("diag_fixture", |g| {
                g.config().max_rounds(8).min_rounds(4).expect_sub_ns(false);
                g.bench("work", |b| {
                    b.iter(|| {
                        std::thread::sleep(Duration::from_millis(60));
                        1u64
                    });
                });
            });
        });
        result.save(save_path).expect("save suite result");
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

#[test]
fn competing_child_is_retained_in_archive_after_child_exits() {
    let exe = std::env::current_exe().unwrap();
    let dir = std::env::temp_dir().join(format!(
        "zb-gate-diag-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(dir.join("queue")).unwrap();
    let save_path = dir.join("result.json");

    // 1. Spawn a real competing child process (not a descendant of the benchmark
    //    runner process, so the benchmark runner treats it as foreign load).
    let mut hog = wrapped_command(&exe)
        .args([
            "--exact",
            "competing_child_diagnostics_helper",
            "--nocapture",
        ])
        .env("ZENBENCH_TEST_COMPETING_HOG", "1")
        .env("ZENBENCH_SECRET_ENV_MARKER", "must-never-leak-into-archive")
        .spawn()
        .expect("spawn competing child");
    let hog_pid = hog.id();

    // Give the competing child a brief moment to build up measurable CPU %.
    std::thread::sleep(Duration::from_millis(350));

    // 2. Run a separate native zenbench process with ZENBENCH_GATE_DIAGNOSTICS=1
    //    and a dedicated coordination dir so tests don't collide.
    let runner_out = wrapped_command(&exe)
        .args([
            "--exact",
            "competing_child_diagnostics_helper",
            "--nocapture",
        ])
        .env("ZENBENCH_TEST_DIAG_SAVE", &save_path)
        .env("ZENBENCH_GATE_DIAGNOSTICS", "1")
        .env("ZENBENCH_CPU_POLICY", "unrestricted")
        .env("ZENBENCH_NO_SAVE", "1")
        .env("ZENBENCH_COORDINATION_DIR", dir.join("queue"))
        .env_remove("ZENBENCH_COORDINATION_LEASE")
        .output()
        .expect("run native diagnostic fixture");

    // 3. Terminate and reap the competing child BEFORE inspecting the archive,
    //    proving the archive explains the rejection without a second run or live lookup.
    let _ = hog.kill();
    let _ = hog.wait();

    assert!(
        runner_out.status.success(),
        "runner failed: status={:?}\nstdout={}\nstderr={}",
        runner_out.status,
        String::from_utf8_lossy(&runner_out.stdout),
        String::from_utf8_lossy(&runner_out.stderr)
    );

    let saved = std::fs::read_to_string(&save_path).expect("read saved archive");
    assert!(
        !saved.contains("must-never-leak-into-archive"),
        "environment payload leaked into saved diagnostics"
    );
    assert!(
        !saved.contains("--exact"),
        "command arguments leaked into saved diagnostics"
    );

    let result: serde_json::Value = serde_json::from_str(&saved).expect("parse saved JSON");
    assert_eq!(
        result["unreliable"], true,
        "noisy run must be flagged unreliable"
    );
    let rounds = result["comparisons"][0]["samples"]
        .as_array()
        .expect("retained rounds");
    assert!(!rounds.is_empty());

    let mut full_windows = 0usize;
    let mut saw_hog = false;
    for round in rounds {
        if round["gate_clean"] != serde_json::json!(false) {
            continue;
        }
        let obs = round["gate_observation"]
            .as_str()
            .expect("rejected round must retain gate_observation");
        if let Some((_, json_part)) = obs.split_once("process_evidence=") {
            full_windows += 1;
            let ev: serde_json::Value =
                serde_json::from_str(json_part).expect("valid process_evidence JSON");
            assert!(
                matches!(
                    ev["phase"].as_str(),
                    Some("round_start" | "mid_round" | "post_group")
                ),
                "unexpected phase: {ev}"
            );
            assert_eq!(ev["impact"], "round_invalidated");
            assert_eq!(ev["heavy_process_cpu_percent"], 10.0);
            let procs = ev["window"]["processes"].as_array().unwrap();
            assert!(procs.len() <= 8, "offender list must be bounded to <= 8");
            for p in procs {
                if p["pid"].as_u64() == Some(u64::from(hog_pid)) {
                    saw_hog = true;
                    assert!(
                        p["start_unix_seconds"].as_u64().unwrap_or(0) > 0,
                        "missing start_unix_seconds for competing child: {p}"
                    );
                    let name = p["name"].as_str().unwrap();
                    assert!(!name.is_empty() && name.len() <= 48 && !name.contains('/'));
                    #[cfg(target_os = "linux")]
                    {
                        assert!(
                            p["cpus_allowed"].as_array().is_some_and(|a| !a.is_empty()),
                            "expected Linux cpus_allowed for competing child: {p}"
                        );
                        assert_eq!(
                            p["affinity_overlap"],
                            serde_json::json!(true),
                            "expected affinity_overlap=true on unrestricted Linux: {p}"
                        );
                    }
                }
            }
        }
    }
    assert!(full_windows > 0 && full_windows <= 16);
    assert!(
        saw_hog,
        "saved archive did not identify exited competing child pid={hog_pid}; rounds={rounds:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
