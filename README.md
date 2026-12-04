# <img src="https://raw.githubusercontent.com/imazen/zenbench/main/assets/icon.svg" width="32" height="32" align="absmiddle" alt=""> zenbench

<!-- crates.io:skip-start -->
[![CI](https://img.shields.io/github/actions/workflow/status/imazen/zenbench/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/imazen/zenbench/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/zenbench?style=flat-square)](https://crates.io/crates/zenbench)
[![docs.rs](https://img.shields.io/docsrs/zenbench/latest?style=flat-square)](https://docs.rs/zenbench/latest/zenbench/)
[![MSRV](https://img.shields.io/badge/MSRV-1.85-52525b?style=flat-square)](https://github.com/imazen/zenbench/blob/main/Cargo.toml)
[![codecov](https://img.shields.io/codecov/c/github/imazen/zenbench/main?style=flat-square)](https://codecov.io/gh/imazen/zenbench)
[![crates.io dependents](https://img.shields.io/crates/dependents/zenbench?style=flat-square)](https://crates.io/crates/zenbench/reverse_dependencies)
[![crates.io downloads](https://img.shields.io/crates/d/zenbench?style=flat-square)](https://crates.io/crates/zenbench)
<!-- crates.io:skip-end -->

<a href="#license--support">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://www.imazen.io/badges/zenbench-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://www.imazen.io/badges/zenbench-light.svg">
    <img alt="Imazen-Supported zenbench spec plate" src="https://www.imazen.io/badges/zenbench.svg">
  </picture>
</a>

Interleaved microbenchmarking for Rust. Start with an ordinary Cargo benchmark;
add comparisons and confirmation as your question becomes more specific.

## Your first benchmark

Add this to `Cargo.toml`:

```toml
[[bench]]
name = "my_bench"
harness = false

[dev-dependencies]
zenbench = "0.1.12"
```

Create `benches/my_bench.rs`:

```rust,no_run
use zenbench::prelude::*;

fn bench_sort(suite: &mut Suite) {
    suite.bench_fn("sort", || {
        let mut values: Vec<i32> = (0..1000).rev().collect();
        values.sort_unstable();
        values
    });
}

zenbench::main!(bench_sort);
```

Run it:

```sh
cargo bench --bench my_bench
```

This measures creating, sorting, and dropping a 1,000-element vector. The return
value passes through `black_box` to keep the work observable. The default run is
exploratory: it helps you investigate performance while editing.

If placement is unverified, the default run still measures and warns that CPU
classes can affect timings. See the
[CPU placement guide](https://docs.rs/zenbench/latest/zenbench/platform/index.html#verified-cpu-placement).
Rust 1.85 or newer is required.

## Compare implementations

Put alternatives in one group. Zenbench runs every arm in shuffled order each
round and reports paired comparisons. Here the timing boundary excludes vector
creation and returned-output destruction, so the comparison measures sorting:

```rust,no_run
use zenbench::prelude::*;

fn bench_sort(suite: &mut Suite) {
    suite.group("sort", |g| {
        g.throughput(Throughput::Elements(1000));
        g.bench("sort", |b| {
            b.with_input(|| (0..1000).rev().collect::<Vec<i32>>())
                .run(|mut values| { values.sort(); values })
        });
        g.bench("sort_unstable", |b| {
            b.with_input(|| (0..1000).rev().collect::<Vec<i32>>())
                .run(|mut values| { values.sort_unstable(); values })
        });
    });
}

zenbench::main!(bench_sort);
```

Lower latency is faster. Negative percent changes mean the candidate is faster
than the baseline; an interval crossing zero leaves the direction unresolved.
Interleaving keeps comparisons close in time, but cannot guarantee matching
clocks, caches, or scheduling.

The [benchmarking guide](https://docs.rs/zenbench/latest/zenbench/struct.Suite.html#writing-benchmarks)
covers timing boundaries, throughput, thread scaling, output formats, and
configuration. It is included in the crate's docs.rs documentation.

## Confirm a change

Use the default exploratory run while editing. Before accepting a performance
change, freeze the candidate and workload, then use a fixed confirmation plan:

```sh
cargo bench --bench my_bench -- --mode=confirm --workload-id=sort-v1 --dry-run
```

[Confirmation and CI](https://github.com/imazen/zenbench/blob/main/docs/benchmark-modes.md)
explains fresh processes, saved baselines, practical margins, and acceptance
exits. Within-process comparisons alone cannot authorize baseline promotion.

## Read further when you need it

- [CPU pinning and worker pools](https://docs.rs/zenbench/latest/zenbench/platform/index.html#thread-pinning), then
  [verified process placement](https://docs.rs/zenbench/latest/zenbench/platform/index.html#verified-cpu-placement).
- [Retain results and export a small summary](https://github.com/imazen/zenbench/blob/main/docs/result-storage.md).
- [Migrate Criterion benchmarks](https://github.com/imazen/zenbench/blob/main/MIGRATION.md).
- [Install the optional CLI](https://github.com/imazen/zenbench/blob/main/docs/installation.md) to
  compare [external programs](https://github.com/imazen/zenbench/blob/main/docs/external-process.md),
  [profile heap use](https://github.com/imazen/zenbench/blob/main/docs/heap-profiling.md), or
  deploy [multi-machine studies](https://github.com/imazen/zenbench/blob/main/docs/fleet.md).
- [Measurement methods and limits](https://github.com/imazen/zenbench/blob/main/METHODOLOGY.md).

[Step-by-step tutorials](https://imazen.github.io/zenbench/getting-started/) ·
[API reference](https://docs.rs/zenbench) ·
[Example HTML report](https://imazen.github.io/zenbench/example-report.html)

## Security and trust model

`zenbench` is a local developer and CI benchmarking tool, **not a sandbox**:

- **Arbitrary command execution:** `zenbench pair`, `zenbench fleet-run`,
  `zenbench nice`, and the optional `zenbench-mcp` server execute commands with
  the caller's full OS privileges. Treat JSON plans, fleet bundles, and MCP
  clients as trusted code — never run untrusted plans or expose `zenbench-mcp`
  to untrusted callers.
- **No privilege escalation:** `zenbench` never elevates privileges (`sudo`,
  UAC, setuid) and does not isolate benchmarked code. Run unprivileged whenever
  possible; running as `root` or Administrator runs every benchmark, checker
  script, and plan command with elevated privileges.
- **Coordination and lock directories are local trust boundaries:** By default,
  admission and lock files live in a private per-user directory (`0700` on
  Unix, falling back to a user-scoped temp directory when `HOME` is unset or
  read-only). For multi-account coordination via `ZENBENCH_COORDINATION_DIR`,
  use an admin-created group-only local directory (`0770`) — never a
  world-writable `/tmp` directory or network filesystem.
- **Secrets and diagnostics:** `zenbench pair` retains explicit `env`
  overrides, `record_env`, stdout/stderr, and declared artifacts — keep secrets
  out of plans and scrub logs before publishing. Opt-in
  `ZENBENCH_GATE_DIAGNOSTICS=1` records foreign process PIDs, start times,
  sanitized basenames, and Linux allowed CPU sets (never args, env, or paths);
  review saved archives before sharing from multi-user machines.

## License & Support

Licensed under **MIT OR Apache-2.0**, at your option ([LICENSE-MIT](https://github.com/imazen/zenbench/blob/main/LICENSE-MIT) / [LICENSE-APACHE](https://github.com/imazen/zenbench/blob/main/LICENSE-APACHE)).

**Imazen-Supported:** Tier 1 — Core Production · **API (Semver):** Evolving

**Engineering & QA:** Safe-first Rust (scoped `unsafe` only in opt-in timing/alloc & macOS/Windows-ARM64 topology) · Linux x64/ARM64, macOS ARM64, Windows x64/ARM64, armv7/i686 & wasm32 CI · Codecov (75%) · CodeQL · Semver & public-API checks

Sustainably maintained by [Imazen](https://www.imazen.io). Our business, for the last 15 years, has been entirely focused on providing reliable OSS libraries, tools, and imaging servers to developers. Need our dual-licensed `zen*` codecs or imaging servers in closed-source or SaaS projects? One [All Products Pack](https://www.imazen.io/pricing) commercial-permissive license covers all of them (starting at $1 for qualifying startups/OSS).

### Production Supply Chain

Non-dev (`[dependencies]`) graph: **53 crates** on Linux default features (**40** with `--no-default-features`, **0** duplicates on Unix; **100%** permissive licenses, **0** RustSec advisories):

- **Core data & integrity:** `serde` + `serde_json` (results/manifests), `sha2` (RustCrypto hardware-accelerated SHA-256 for content-addressed evidence/bundle integrity), `flate2` (`miniz_oxide` pure-Rust gzip for archived evidence; kept for Rust 1.85 MSRV until `zenflate` MSRV aligns).
- **OS & hardware inspection:** `sysinfo` (`system` + `component` only), `fs4` (advisory file locks; excluded on `wasm32`), `terminal_size`, `libc` (Unix), `affinity` (Linux/Windows CPU masks), `win32job` (Windows Job Objects), `raw-cpuid` (x86 topology).
- **Optional CLI (`cli`, default) & extras:** `clap` (trimmed features), `process-wrap` (process-group / Windows Job supervision), `regex-lite` (`#![forbid(unsafe_code)]`), `rustix` (Linux cgroup/clock checks); opt-in `tokio` (`async`), `charts-rs` (`charts`), `wasmtime` + `wasmtime-wasi` (`wasm`), `cpu-time` (`cpu-time`).

## Part of the Imazen Ecosystem

| | |
|:--|:--|
| **Codecs** ¹ | [zenjpeg] · [zenpng] · [zenwebp] · [zengif] · [zenavif] · [zenjxl] · [zenjxl-decoder] · [jxl-encoder] · [zenbitmaps] · [zentiff] |
| Internals & compression | [rav1d-safe] · [zenavif-parse] · [zenavif-serialize] · [zenav1-svt] · [zenflate] · [zenzstd] · [zenhash] |
| Processing & color | [zenresize] · [zenquant] · [zenblend] · [zenfilters] · [zensally] · [zentone] · [zenpixels] · [zenpixels-convert] · [linear-srgb] · [garb] · [zenyuv] · [lcms] |
| Pipeline, metrics & ML | [zenpipe] · [zencodec] · [zencodecs] · [zenlayout] · [zennode] · [zenwasm] · [zensim] · [zensim-regress] · [fast-ssim2] · [butteraugli] · [zenanalyze] · [zenpredict] · [zenpicker] · [zenanalyze-api] · [imazen-26] |
| Rust foundations | [archmage] · [magetypes] · [magemath] · [enough] · [how-far] · [how-far-really] · [whereat] · **zenbench** · [winarm-cpufeatures] · [cargo-copter] · [cargo-read] |
| Products & catalog | [Imageflow] ([.NET][imageflow-dotnet] · [Node][imageflow-node] · [Go][imageflow-go]) · [Imageflow Server] · [ImageResizer] (C#) · [All 80+ crates & support tiers](https://www.imazen.io/open-source) · [All Products Pack](https://www.imazen.io/pricing) |

<sub>¹ 100% safe, pure-Rust codecs</sub>

[Imazen Open Source](https://www.imazen.io/open-source) · [All Products Pack ($1+)](https://www.imazen.io/pricing) · [@imazen](https://github.com/imazen) · [@lilith](https://github.com/lilith) · [lib.rs/~lilith](https://lib.rs/~lilith)

[zenjpeg]: https://github.com/imazen/zenjpeg
[zenpng]: https://github.com/imazen/zenpng
[zenwebp]: https://github.com/imazen/zenwebp
[zengif]: https://github.com/imazen/zengif
[zenavif]: https://github.com/imazen/zenavif
[zenjxl]: https://github.com/imazen/zenjxl
[zenjxl-decoder]: https://github.com/imazen/zenjxl-decoder
[jxl-encoder]: https://github.com/imazen/jxl-encoder
[zenbitmaps]: https://github.com/imazen/zenbitmaps
[zentiff]: https://github.com/imazen/zenextras
[rav1d-safe]: https://github.com/imazen/rav1d-safe
[zenavif-parse]: https://github.com/imazen/zenavif
[zenavif-serialize]: https://github.com/imazen/zenavif
[zenav1-svt]: https://github.com/imazen/zenav1-svt
[zenflate]: https://github.com/imazen/zenflate
[zenzstd]: https://github.com/imazen/zenzstd
[zenhash]: https://github.com/imazen/zenhash
[zenresize]: https://github.com/imazen/zenresize
[zenquant]: https://github.com/imazen/zenquant
[zenblend]: https://github.com/imazen/zenblend
[zenfilters]: https://github.com/imazen/zenpipe
[zensally]: https://github.com/imazen/zensally
[zentone]: https://github.com/imazen/zentone
[zenpixels]: https://github.com/imazen/zenpixels
[zenpixels-convert]: https://github.com/imazen/zenpixels
[linear-srgb]: https://github.com/imazen/linear-srgb
[garb]: https://github.com/imazen/garb
[zenyuv]: https://github.com/imazen/zenjpeg
[lcms]: https://github.com/imazen/lcms
[zenpipe]: https://github.com/imazen/zenpipe
[zencodec]: https://github.com/imazen/zencodec
[zencodecs]: https://github.com/imazen/zenpipe
[zenlayout]: https://github.com/imazen/zenpipe
[zennode]: https://github.com/imazen/zennode
[zenwasm]: https://github.com/imazen/zenwasm
[zensim]: https://github.com/imazen/zensim
[zensim-regress]: https://github.com/imazen/zensim
[fast-ssim2]: https://github.com/imazen/fast-ssim2
[butteraugli]: https://github.com/imazen/butteraugli
[zenanalyze]: https://github.com/imazen/zenanalyze
[zenpredict]: https://github.com/imazen/zenanalyze
[zenpicker]: https://github.com/imazen/zenanalyze
[zenanalyze-api]: https://github.com/imazen/zenanalyze
[imazen-26]: https://github.com/imazen/imazen-26
[archmage]: https://github.com/imazen/archmage
[magetypes]: https://github.com/imazen/archmage
[magemath]: https://github.com/imazen/archmage
[enough]: https://github.com/imazen/enough
[how-far]: https://github.com/imazen/how-far
[how-far-really]: https://github.com/imazen/how-far
[whereat]: https://github.com/lilith/whereat
[winarm-cpufeatures]: https://github.com/imazen/winarm-cpufeatures
[cargo-copter]: https://github.com/imazen/cargo-copter
[cargo-read]: https://github.com/imazen/cargo-read
[Imageflow]: https://github.com/imazen/imageflow
[Imageflow Server]: https://github.com/imazen/imageflow-dotnet-server
[ImageResizer]: https://github.com/imazen/resizer
[imageflow-dotnet]: https://github.com/imazen/imageflow-dotnet
[imageflow-node]: https://github.com/imazen/imageflow-node
[imageflow-go]: https://github.com/imazen/imageflow-go
