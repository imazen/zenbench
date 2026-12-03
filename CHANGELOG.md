# Changelog

[![commits since latest release](https://img.shields.io/github/commits-since/imazen/zenbench/latest?style=flat-square)](https://github.com/imazen/zenbench/releases)

## [Unreleased]

### QUEUED BREAKING CHANGES

## [0.1.12] - 2026-12-03

### Changed

- Trim the default Linux dependency tree from 74 to 53 crates (-28%, zero duplicates on Unix) by replacing `statrs` with a pure safe Rust Student-t quantile (`src/student_t.rs`, SciPy-verified to `< 1e-12` relative error), switching CLI pair regex extraction from `regex` to `regex-lite`, trimming `clap`, `sysinfo`, and `sha2` features, and scoping `process-wrap` `job-object`/`tracing` to Windows.
- Refresh dependencies across `Cargo.toml`, `Cargo.lock`, and `apidoc/Cargo.lock`: `clap` 4.6.10, `serde_json` 1.0.154, `flate2` 1.1.11, `fs4` 1.1.1, `win32job` 2.1.0, `libc` 0.2.191, `rustix` 1.1.6, `tokio` 1.54.1, `zenutils-apidoc` 0.1.1, optional `charts-rs` 2.5.0 (Rust 1.88+), and optional `wasmtime` / `wasmtime-wasi` 51.0.0 (Rust 1.97+); `sha2` 0.11.0, `sysinfo` 0.36.1, and `process-wrap` 8.2.2 stay pinned to preserve the Rust 1.85 MSRV.
- Pass `CROSS_CONTAINER_OPTS: --security-opt seccomp=unconfined` in the Linux cross CI job and configure Dependabot updates.
- Exclude non-build repository files (`benchmarks/`, `examples/`, `tools/`, `apidoc/`, and standalone root guides) from published `.crate` tarballs while retaining `README.crates.md` and the three docs.rs guides.
- Document `## Security and trust model`, crate icon, Viridian spec plate, and ecosystem footer in `README.md` / `README.crates.md`.
- Fall back gracefully to a private user-scoped temp directory (`0700` on Unix) when `HOME`/`XDG_CACHE_HOME` is unset or read-only (e.g., non-root containers), and allow `zenbench nice` to run without a hard memory ceiling in non-systemd Linux containers/root shells unless `--memory-mib` is explicitly requested.

### Added

- Add `GateConfig::informative()` (observe-and-warn with `max_wait = Duration::ZERO`, no blocking on rival benchmarks or busy host) and surface inline `noisy_rounds`, `unreliable=true`, and `gate=unobserved` keys in `--format=llm` plus human-readable unreliability warnings in Markdown and terminal footers.
- Use `--smoke` to exercise a bench target with one iteration and skip measurement setup; `cargo test --all-targets` / `cargo test --benches` now auto-enters smoke mode when invoking `harness = false` bench targets without `--bench` (including `--list` and standard libtest flags) so tests pass on asymmetric CPUs.
- Register an output witness with `BenchGroup::bench_with_witness` and use
  `--once` to report one-iteration timing and witness JSON.
- Use `zenbench data pair-fit` for descriptive intercept/slope analysis of a retained numeric case grid.
- Set `ZENBENCH_GATE_DIAGNOSTICS=1` to retain bounded process evidence (phase, impact, CPU thresholds, PID, start time, sanitized basename, and Linux identity-verified CPU affinity overlap) for rejected native gate observations.
- Scoped external Confirm (`--accounting-scope` / `--accounting-cgroup`) accounts for reaped descendants on both Linux (cgroup v2, automatically re-execing via `systemd-run --user --scope -p Delegate=yes` when the current cgroup is not yet delegated) and Windows (native Job Object `JobObjectBasicAndIoAccountingInformation` with zero setup). Saved packets record the accounting method (`linux-cgroup-v2-cpu-stat` or `windows-job-object-accounting`).
- Scoped Confirm discovers the current delegated cgroup without a path, reports rejected admission windows, and uses longer CPU counter windows on small hosts.
- Add starvation-free FIFO shared/exclusive cooperative admission so `zenbench nice` background builds run concurrently with each other while yielding FIFO to exclusive benchmarks.

### Fixed

- Recover benchmark monitor and coordination mutexes cleanly after a panic/unwind instead of leaving poisoned locks across subsequent runs (`0081c26f`).
- Catch transient mid-round interlopers and post-final-round interlopers in `ResourceGate`, reuse one background `Monitor` across groups with lazy fallback `SystemMonitor` and minimal cross-platform `sysinfo` refresh specifics (cutting 20-group informative-mode overhead from per-group startup to one shared sampler).
- Preserve the first captured `process_evidence` payload on a rejected round instead of letting trailing noisy ticks within the same round burn diagnostic cap slots or overwrite it with a truncation marker.
- Cache own process `start_time` outside `coordination::Reservation`'s `queue.lock` and lengthen `Drop` cleanup timeout so concurrent test threads never time out and leave orphaned admission tickets behind.
- Default CPU placement allows measurements on asymmetric or unknown topology when uniform placement cannot be verified. It warns and records `UNVERIFIED_AUTO` in result rows. Explicit class and CPU-set requests and confirmation verdicts still require verification.
- Derive macOS process CPU rates from monotonic cumulative counters tied to PID/start time, preserving foreign-load checks and conservative missing-owner behavior without gate or public API changes (`01ace309`).
- `pair --mode confirm` no longer counts a reaped worker leader's final counter window as foreign CPU. Only windows completing at or after the supervisor's owned exit observation are exit transitions; transitions waive only the whole-host CPU magnitude, and missing lifecycle evidence invalidates (`a0145288`, `50e2bb9f`).
- On Linux, the resource sampler no longer inherits a narrow measurement pin. On Linux/Windows, when placement is verified `uniform_hardware` or `enforced_uniform` with a real OS boundary (cpuset/job/process mask) and a group/suite/environment pin leaves spare CPUs inside `boundary ∩ coordinator pre-group mask`, the sampler thread is confined to CPUs outside the coordinator/measurement mask before group affinity is entered — never wider than a taskset-narrowed launch mask. It reports its effective mask back through startup; a refused mask joins the worker and aborts the run instead of falling back unpinned. Selection is outside the coordinator mask, not guaranteed dedicated isolation — external pools may already run there. No pin, no spare CPU, or an unverified boundary keeps the pre-group inherited mask (the trace labels the reason). CPU arithmetic, thresholds, and gate behavior are unchanged (`bf2982db`, `f5f490c5`, `0673d448`, `c05557e4`).

## [0.1.11] - 2026-10-12

### Changed

- Start the README with a Cargo benchmark; include separate benchmarking and CPU-pinning guides in docs.rs without adding public API (88008f29, bf7805c6).
- Group primary CLI help into `data`, `fleet`, and `jobs` workflows while retaining flat command spellings. Accept separated benchmark option values consistently. Recommend Confirm plus scope for study cells while retaining Evidence compatibility.
- Align offline guides and methodology with native Windows ARM64 topology, implemented heap/fleet backends and exploratory two-program comparisons.

- Restore published `BaselineComparison` construction and `ResourceGate` unwind traits; use `baseline::assess_baseline` for separate confirmation decisions.

- Add exploratory `zenbench pair` for prebuilt executable/environment A/B, clustered internal timings, A/A controls, correctness contracts, retained evidence and checked resume.

- Add FIFO cooperative admission before benchmark warmup, inherited experiment reservations, and `zenbench nice` for background commands with bounded admission, priority and Linux memory scopes.

- Deduplicate foreign Linux user-thread entries in heavy-process counts while retaining their global CPU contribution.
- Add opt-in `ZENBENCH_GATE_TRACE` diagnostics for round verdicts and foreign heavy-process identities (462d7c4b).

- Resource admission accounts for explicitly registered launcher/worker CPU ownership; foreign work and global RAM/temperature gates remain visible. A private development example reuses engine paired statistics for external-worker rounds (ad089e22e69f).

### Behavior changes
- Local default becomes exploratory Iterate (30 rounds, 100 ms warmup per arm); baseline CLI promotion requires explicit fixed-process confirmation and rejects unknown flags, incomplete cases and inconclusive evidence (c60b7b62, ec0246cb).
- Default CPU admission now refuses asymmetric or unknown topology without verified uniform process placement. Explicit `unrestricted` policy permits unverified runs and labels every result row (d151aac6).

### Fixed
- Windows ARM64 now discovers OS performance ranks and last-level cache sizes using a scoped native query with safe parsing; independent native CI verifies discovery and enforced class selection (19ef599f, ebe12665).
- Serialize completed reservation cleanup with admission scans to prevent Windows file-deletion races.
- Measurement schedules now receive independent seeds across groups and fresh processes; recorded round orders preserve the realized schedule (b40ac4a3).
- Strict Windows CPU placement now holds an inherited affinity-limited Job Object, preventing process-mask widening by benchmark code; actual-mask controls cover preexisting Rayon/ordinary threads and child processes (585b0f8d, 95e4042c).

### Added
- Saved native suite evidence can export HTML and standalone/themed SVG charts through `zenbench data read`, including gzip packets and evidence references.
- External `pair --mode confirm`: fixed-block log-ratio intervals with family correction, declared timing error, A/A equivalence, acceptance rules and strict sampled resource evidence. Iterate gains per-arm and paired-ratio min/median/MAD summaries; raw attempts remain separate from small exports.
- Explicit supervised-worker resource snapshots without environment mutation (b6f5828e).
- Opt-in `heap-profiling` system allocator records coherent process-wide requested live peaks and resettable phase watermarks, including existing Rayon pools and cross-thread frees; dedicated memory runs preserve allocation/reallocation failures.
- Native Windows resident/private-commit and macOS resident high-water counters for fleet memory observations, with separate quantity labels and unavailable reasons.
- Fresh fleet observations retain machine/domain/replicate/attempt identity, correctness checks, heartbeat/cancel receipts and separate Linux heaptrack/OS-resident evidence.
- CLI capability JSON identifies the installed runner and placement verdict; explicit portable bundles retain and verify executable/input hashes before deployment.
- Make the audited paper canonical at `METHODOLOGY.md`, retain the earlier entry point/references, and specify the issue 29 external-process runner, busy-system behavior and acceptance gates.
- Audited measurement protocol with exact process inference, timing boundaries, shared-machine tradeoffs, an external-process A/B design review, and revision-scoped wall-time/storage evidence (8c2606ab). `zenbench guide --topic methodology` surfaces the assumptions and busy-machine workflow offline.
- Surface general and SIMD guide commands on benchmark startup, once before configuration validation; bare CLI invocation and benchmark help also show the entry points.
- `zenbench guide --topic simd` and a source-linked archmage/magetypes optimization workflow drawn from zenav1-svt probes: dispatch boundaries, differential correctness, assembly inspection and application confirmation.
- Offline `zenbench guide`, workflow-oriented command help, and benchmark `--help` before registration; source-revision, retained-binary, provenance and profiling guidance.
- Iterate/Confirm/Evidence plans, dry-run inspection, fixed-process paired/Welch inference, separate versioned reanalysis, and retained experiment/attempt manifests. CLI/environment override suite defaults. Independent SciPy controls and fail-closed promotion tests cover the decision contract (dfc72892, c60b7b62, 0acfd44a).
- Background owner-aware resource observations remove per-round CPU-refresh sleeps; threaded groups retain checks and rounds record observation age.
- Ignored durable gzip evidence, compact JSON saves, hash-verified references, and explicit `snapshot`/`archive` CLI commands for small version-control exports.
- Multi-run results retain complete replicates; descriptive aggregates clear stale paired analyses and sum elapsed/resource accounting.
- Reproducible defaults runtime/storage audit, aggregation counterexample, and proposed evidence/diff contract (98100750, e8921074).
- Native Windows execution of the existing first-snapshot/load-gate regression, with retained resource and status evidence (32636ed2).
- Native Windows fresh-process repeatability controls for integer/cache/Rayon workloads, identical work, known work increments, independent QPC batches, and resource-limit readback (fc757037).
- Native Windows process-mask oracle with preexisting managed thread/pool negative controls, verified worker/process restoration, and separate real hybrid P/E observations.
- Repeatable SSH transport for the native Windows topology oracle using existing credentials, optional relay/jump hosts, and trusted host pins.
- Read-only PowerShell native Windows core/cache/group topology oracle, executed by Windows x64/ARM CI; it does not change affinity or supply the Rust backend's topology. Native ARM64 discovery was added subsequently (19ef599f).
- Scoped macOS pthread QoS requests/readbacks and worker probe QoS records; separate 100 ms CPU warmup before probe samples and macOS startup calibration. Warmup and QoS do not certify core class or maximum frequency (cd44614f).
- Observational CPU warmup probes callable on actual Rayon workers, fixed integer/cache batches and per-worker timing spread (7d15cacf); `cpu-info --probe` diagnoses new workers without certifying CPU placement (914111a9).
- CPU topology/placement records, `Suite::cpu_policy`, `Suite::cpu_set`, and suite affinity defaults; per-row CPU evidence and incompatible-placement checks for aggregation/baselines (d151aac6).
- `zenbench cpu-info` and `zenbench exec` verified launch control; Linux cpuset and supported Windows process-mask enforcement cover external pools. macOS class binding and multiple processor groups fail closed; Windows ARM64 discovery was added subsequently (8e2d6334, 19ef599f).
- Scoped CPU affinity: `platform::pin_current_thread` / `AffinityGuard`, mask queries on Linux/Windows, `BenchGroup::affinity`, and cached `ZENBENCH_PIN` CPU lists/ranges. Group settings cover warmup, estimation, rounds, and zenbench-owned workers. macOS saves/restores an advisory Mach cache-sharing tag rather than binding CPU IDs; rejected hints return errors (ce74f0dc).

### Changed
- **Nothing goes to the temp dir any more.** Auto-saved results move from `/tmp/zenbench/` to `<target>/zenbench/results/`, `--best-of-processes` exchange files to `<target>/zenbench/proc/`, and `self-compare`'s git worktree and builds to `<target>/zenbench/self-compare/`; the engine lock (`zenbench.lock`) and `exclusive::Lock::default_path()` move to the per-user cache dir (`~/.cache/zenbench/`, `%LOCALAPPDATA%\zenbench\`), so the rendezvous no longer follows `TMPDIR`. Versions up to 0.1.10 still lock in the temp dir, so mixed old/new runs on one box don't wait for each other until both sides upgrade (7edf44e).
- `self-compare` prunes stale git worktree registrations before creating its worktree, so a `cargo clean` can't make `worktree add` refuse the path (7edf44e).
- Lockfiles refreshed within requirements: `arbitrary` 1.5.0, `either` 1.19.0. `sysinfo` 0.39 needs Rust 1.95 (0.37+ needs 1.88) and stays at 0.36 under the 1.85 MSRV (0fe236f).
- README: throughput is per group; a second `throughput()` call replaces the first (7235611).

## [0.1.10] - 2026-10-06

### Fixed
- Preserve global CPU-load checks when no worker PID inventory is supplied.

- Exclude explicitly registered workers’ Linux tasks from rival counts without double-subtracting CPU usage.

- Propagate strict resource-gate failures into streamed and saved `SuiteResult::unreliable`; the engine previously always left that field false. Retained rounds now record `gate_clean` as checked-clean, flagged, or disabled/unknown. A forced insufficient-RAM regression fails before the correction and passes afterward. Multi-run aggregation preserves any input unreliability. Strictness permits a configured number of noisy checks, so the suite flag alone is not proof that every round was clean (4cc8ce8).
- Exclude the current process's Linux task IDs from the concurrent-benchmark scan. The exclusive-lock heartbeat's thread name matched the benchmark filter, making the harness wait for itself for 30 seconds per round. A live named-thread regression reproduced 29 waits before the fix and zero afterward; other processes and their tasks remain eligible (3c89aee).
- **`ResourceGate`'s CPU-load check never fired — `max_cpu_load` was dead config for the life of the gate.** `sysinfo` computes `cpu_usage()` as a delta between two refreshes, so a refresh landing inside `MINIMUM_CPU_UPDATE_INTERVAL` (200 ms) of the previous one reports **0.0% on every core regardless of actual load**. `ResourceGate::new(cfg).check()` constructs a `SystemMonitor` and snapshots immediately, so `cpu_load` was always exactly 0.0 and the threshold could never trip. Measured on a box at loadavg 2.65: first snapshot 0.000, second 0.059. Caught when a five-box zensysbench comparison gated **0 of 205 cells** while the dev box sat at load 17 — a gate that certifies a contaminated box as clean is worse than no gate. `SystemMonitor::snapshot()` now tracks the last CPU refresh and sleeps the remainder of the minimum interval before re-reading; the ≤200 ms cost is confined to gate checks (`gate.rs` holds the only `snapshot()` callers). Regression test `tests/gate_sees_load.rs` saturates every core and asserts both that the first snapshot sees it and that the gate refuses the box. RAM and heavy-process checks were unaffected and did work (42e6149).
- Flaky-test fix: `overhead_compensation_produces_lower_times` compared the noop mean against 2× the loop overhead sampled at startup, which failed on contended macOS CI runners when VM speed drifted between the two (2026-09-14 macOS Intel; both macOS ARM64 attempts for the 0.1.10 release commit). It now checks compensation exactly from the retained rounds: compensated = max(raw − overhead × iterations, 1), strictly below raw, with the reported mean built from the compensated values. A mutant engine without the subtraction fails it (52501c5).

### Added
- `--no-busy-gate` / `ZENBENCH_NO_BUSY_GATE=1` disables the resource gate and rival-benchmark wait, overriding any harness `GateConfig` — for benchmarks whose own worker threads trip the gate (cc0d98f, 5c644c0).
- Retain completed interleaved rounds in `ComparisonResult::samples`, including actual iteration counts, randomized execution order, and raw/overhead-compensated durations. `RoundSample` lets the Zensim speed benchmark audit individual-call latency from its existing JSON export. Historical results deserialize with empty samples; multi-run aggregation clears samples because its arms no longer represent one paired execution (32323cd).
- Export `ResourceGate` and `GateReason` at the crate root alongside `GateConfig`, so external harnesses (first consumer: zensysbench) can run the busyness gate around their own child-process measurements. The methods were already annotated "Public API for external gate users"; this makes them reachable. Additive, no behavior change (5ca2f29).

### Changed
- Regenerated API snapshots for round retention; this also records the already exported `ResourceGate` / `GateReason` surface that was missing from the prior snapshot (32323cd, 4cc8ce8).
- Refreshed `Cargo.lock` within the existing requirements (`cargo update`). Entirely third-party: zenbench's lock contains no zen-family crate, so nothing here touches the in-flight ecosystem requirement work. Notable movers `cc` 1.2.64 → 1.4.4, `regex` 1.12.4 → 1.13.1, `tokio` 1.52.3 → 1.53.1, `wasm-bindgen` 0.2.123 → 0.2.127, `serde` 1.0.228 → 1.0.229, `libc` 0.2.186 → 0.2.189 (9a78393).
- Bumped `charts-rs` 0.3.28 → 1.0.0 (optional `charts` feature). The `BarChart`/`HorizontalBarChart`/`Series`/`Align` surface `src/charts.rs` uses is unchanged across the major, so no code change was needed (6564303).
- Bumped `wasmtime`/`wasmtime-wasi` 48 → 49.0.2 (optional `wasm` feature); no source change needed. Added `tests/wasm_smoke.rs`, the first runtime test of `zenbench::wasm`: WAT compile, plain and WASI p1 instances, simd128 lanes, and the unresolved-import error path. It passes on x86_64 and on i686 via `cross`, where wasmtime has no Cranelift backend and uses the Pulley interpreter (462b4d5).
- Bumped `charts-rs` 1.3 → 2.0.0 (optional `charts` feature). `src/charts.rs` moves six fields to 2.0's grouped option structs (`title_text` → `title.text`, …). Output is byte-identical: 36 charts rendered at charts-rs 1.3.0 and 2.0.0 (3 fixtures × 2 orientations × 3 themes × labels on/off) match byte for byte (92987a0).
- Raised requirement floors to the lock-tested versions: `serde` 1.0.229, `serde_json` 1.0.151, `clap` 4.6.7, `tokio` 1.53.2. The lock already resolved to these, and all four build on Rust 1.85 (91d66e9).
- CI: `actions/checkout` → v7, `codecov/codecov-action` → v7, `actions/upload-pages-artifact` → v5, `actions/deploy-pages` → v5 (e5a8284). The MSRV job now also checks `--all-targets --features async,cpu-time,criterion-compat` on 1.85; `--all-features` cannot resolve on 1.85 because `charts` needs 1.88 and `wasm` 1.96 (1c6ca6a).

### Documentation
- README: new Cargo features table with each feature's default state and measured build MSRV (e50592d). Moved the "Auditable latency samples" section above the crosslink footer, and regenerated `README.crates.md`, which had drifted and lacked both `--no-busy-gate` and that section (4d17faf).

### Compatibility
- **`wasm` feature users: the re-exported `wasmtime` moves from major 43 (0.1.9) to 49.** Code that names wasmtime types through `zenbench::wasm::wasmtime`, `WasmBench`/`WasmInstance` signatures, or `WasmInstance::store` and mixes them with its own `wasmtime = "43"` dependency must move to wasmtime 49. Shipped as a patch release by owner decision (2026-10-06): 43 sits under the wasmtime advisories listed in Security, and the change is confined to the optional, non-default feature. `cargo semver-checks` passes (196 checks) because it does not track re-exported crate majors.
- `wasm` feature: the wasmtime/wasmtime-wasi 43 → 44 → 48 → 49 bumps change the re-exported `wasmtime` major (`pub use wasmtime` at `zenbench::wasm::wasmtime`, plus the wasmtime types in `WasmBench`/`WasmInstance` signatures and the public `WasmInstance::store` field) and raise the `wasm`-feature build MSRV to Rust 1.96. The crate's default-build MSRV is unchanged (1.85), since wasmtime is only pulled in by the optional `wasm` feature (70dfcdf, baeeb05, 462b4d5).
- `charts` feature: `charts-rs` 0.3 → 1.0 → 2.0 raises the `charts`-feature build MSRV to Rust 1.88. `charts_rs` types are not re-exported, so this is a build-requirement change only, not an API break. Default-build MSRV unchanged (6564303, 92987a0).

### Deferred
- `sysinfo` stays at 0.36.1 (latest 0.39.6). Every 0.37+ release declares a `rust-version` above zenbench's 1.85 — 0.37.x and 0.38.x want 1.88, 0.39.x wants 1.95 — and `sysinfo` is a default, non-optional dependency that the MSRV (1.85) CI job compiles, so taking it would break that job. Owner decision (2026-10-06): keep MSRV 1.85 for 0.1.10.
- `criterion` resolves to 0.7.0 (latest 0.8.2) with no manifest change needed: the dev-dependency requirement is already `>=0.7.0, <0.9.0`, and the MSRV-aware resolver holds 0.7.0 because 0.8.x declares `rust-version` 1.86 > 1.85. It moves on its own once the declared MSRV rises.

### Security
- Moved `wasmtime`/`wasmtime-wasi` off 48.0.1, which the 2026-09-24 and 2026-10-02 wasmtime advisory batches cover, among them GHSA-32h6-97mm-8q3c (critical: unvalidated async-lifted callback result count in the component model). A lock refresh took 48.0.5 (f7b6059), then the requirement moved to 49.0.2 (462b4d5); both carry the fixes. Only the optional `wasm` feature pulls wasmtime. zenbench runs trusted benchmark modules, not untrusted guests, and uses core modules rather than components, so practical exposure was low.
- Bumped `wasmtime`/`wasmtime-wasi` 43.0.2 → 44.0.3, clearing the `wasmtime-wasi` advisory (WASI `path_open(TRUNCATE)` bypassed the host `FilePerms::WRITE` restriction; dependabot high). Only the optional `wasm` feature pulls wasmtime, and zenbench runs trusted benchmark wasm rather than sandboxing untrusted guests, so there was no practical exposure — the bump keeps the dependency current regardless (70dfcdf).

## [0.1.9] - 2026-07-14

### Added
- Versioned public-API surface snapshots under `docs/public-api/` (`zenbench.txt` full surface, `zenbench.features.txt`, `zenbench.internal.txt`), produced by a self-contained `apidoc/` package (`zenbench-apidoc`, depending on `zenutils-apidoc` 0.1.0). The package carries its own empty `[workspace]`, so plain `cargo test` and every CI job never compile it or invoke rustdoc; regenerate with `just api-doc` and verify the committed snapshots with `just api-doc-check` (`ZEN_API_DOC=check`) (ebf85cc, d15efb8, 215db4a).

### Changed
- Extended `exclude` in `Cargo.toml` to drop `.gitignore`, `benches/`, `tests/`, `docs/`, `site/`, and `CHART-GALLERY.md` from the published tarball; declarations and local builds are unaffected (1f857fb).
- Refreshed the dependency lockfile via `cargo update` (d7e501b).

### Fixed
- Resource gate no longer flags its own launcher chain as a concurrent benchmark. `cargo bench --bench <name>_zenbench` carries the harness name in its command line, so the gate matched its own parent `cargo` process and stalled `max_wait` on every round — leaving ~4 surviving rounds per group, deterministically, on every machine. The concurrent-benchmark scan now excludes the entire ancestor PID chain (ancestors are blocked waiting on the harness, so they cannot be concurrently *running* benchmarks); genuine sibling benchmarks under the same shell are still detected (162bbc8).
- Resource gate matches the harness patterns against a process's NAME and argv[0] basename only, never its full joined command line. The old full-cmdline scan false-positived on any unrelated process that merely *named* a benchmark directory in its arguments — most painfully a periodic backup `rsync --exclude=criterion/ --exclude=cargo-timing-*.html …`, which a non-ancestor so `collect_ancestors` couldn't exclude, stalling the gate the full 30 s every round. A real concurrent bench binary carries the pattern in its own invoked path (`…/deps/foo_zenbench-<hash>`), so this preserves genuine sibling detection (555e76e).
- MSRV fix: the `collect_ancestors` test used a `let`-chain (`if let … && let …`, stabilized in Rust 1.88) that failed to compile on the declared MSRV of 1.85; rewritten as nested `if let` (555e76e).
- Flaky-test fix: `exclusive::tests::heartbeat_advances` asserted the heartbeat advanced after a single fixed 1.2 s sleep, which failed intermittently on loaded ARM64 CI when the heartbeat thread was starved past that window. It now polls (up to a 10 s timeout) for the timestamp to advance — same guarantee, no timing flake (e689f8b).
- `run_calibration()` now honors its ~50 ms contract on slow/emulated hardware. The fixed 10M-iter / 1M-step workloads took >5 s under qemu (armv7 cross CI) and failed `calibration_is_fast`; each workload now probes per-iter cost and scales its rep count to a ~25 ms budget, capped at the previous constants. Native hardware runs the identical counts; slow/emulated targets get proportionally fewer iterations (dc22767).
- Fixed the non-compiling `sort_by_speed` README example (`g.sort_by_speed()` → `g.config().sort_by_speed(true)`; the no-arg form is criterion-compat only), and documented the significance rule (95% CI excludes zero **and** exceeds the timer-resolution floor), the regression gate's significance-gating (`--max-regression=N` fails only on a `>N%` slowdown that is also t-test significant), DCE/`black_box` guidance (returning the value defeats DCE), and throughput per-call semantics — gaps found by an external-developer usability test (82ff1d6).

### Documentation
- README overhaul + crates.io README split: standardized the badge row (CI `&label=CI`, MSRV 1.85, `#license` anchor), documented the `--format=html` self-contained SVG report and `charts`/`quickchart` output modes, moved License above the crosslink footer and refreshed it to repo links, and generated `README.crates.md` (`readme = "README.crates.md"`) so crates.io shows a trimmed CI-badge-only page while docs.rs keeps the full README (693a02c, 170c2d1).

## [0.1.8] - 2026-04-29

### Added
- `zenbench::exclusive::Lock` — public cross-process bench mutex with heartbeat sentinel file. Acquiring writes a small text record (`pid`, `hostname`, `project`, `binary`, `benchmark`, `start`, `heartbeat`, `eta`) to a sibling `.info` file; a background thread refreshes the heartbeat every 5 s. Other processes waiting on the lock read it via `Lock::peek()` and print accurate "waiting on …, ETA in 4 m" messages every 15 s. Cross-platform (Linux/macOS/Windows); compiles to no-op stubs on `wasm32` (3a993a8, ab081ba).
- `tests/crash_stale_lock.rs` integration test — verifies that the kernel releases the fs4 advisory lock the instant the holder process dies (SIGKILL on Unix, `TerminateProcess` on Windows), confirming the load-bearing assumption that no stale-lock recovery code is needed (9c79ea0).

### Changed
- Engine now uses `exclusive::Lock` for cross-process coordination, automatically populating the holder file with the project name (`CARGO_PKG_NAME`), bench binary (`CARGO_BIN_NAME`), current bench group, and an extrapolated suite-completion ETA refined after each group (3a993a8).
- Migrated `fs4` 0.13.1 → 1.1.0 internally (`lock_exclusive` → `lock`, `try_lock_exclusive` returns `Result<(), TryLockError>`). No public API change (9c79ea0).
- `cargo update` across 26 transitive deps (9c79ea0).

### Fixed
- Module-level doc comment containing `<project>/<bench>` was parsed as unclosed HTML tags by rustdoc under `-D warnings`; backticked the placeholder (3ea3af0).
- Windows `LockFileEx` mandatory locking made the lock file unreadable to peekers; split into a fs4-locked file and a sibling `.info` file replaced via atomic temp + rename. Verified across all five test platforms (ab081ba).

## [0.1.7] - 2026-04-12

### Changed
- `zenbench-driver` binary replaced by self-trampolining: the bench binary re-execs itself for multi-process aggregation, eliminating the separate driver dependency (02cef53).
- Renamed `run_processes` → `run_passes` to reflect that the function actually controls in-process pass count, not OS process count (55919e0).
- Dropped never-published deprecated aliases left over from internal refactors (d4a0df6).

### Documentation
- Added multi-process / multi-pass section to README; updated framework comparison table (06babcd).

[Unreleased]: https://github.com/imazen/zenbench/compare/v0.1.12...HEAD
[0.1.12]: https://github.com/imazen/zenbench/compare/v0.1.11...v0.1.12
[0.1.11]: https://github.com/imazen/zenbench/compare/v0.1.10...v0.1.11
[0.1.10]: https://github.com/imazen/zenbench/compare/v0.1.9...v0.1.10
[0.1.9]: https://github.com/imazen/zenbench/compare/v0.1.8...v0.1.9
[0.1.8]: https://github.com/imazen/zenbench/compare/v0.1.7...v0.1.8
[0.1.7]: https://github.com/imazen/zenbench/compare/v0.1.6...v0.1.7
