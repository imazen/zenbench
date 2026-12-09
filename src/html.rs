//! HTML report generation with inline SVG charts and expandable details.
//!
//! Produces a self-contained HTML file — no external dependencies,
//! no JavaScript required. SVG bar charts render natively in all browsers.
//! Each benchmark has a nested `<details>` section with full statistics.

use crate::format::format_ns;
use crate::results::{ComparisonResult, SuiteResult};

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Generate a baseline comparison HTML section.
#[allow(dead_code)]
pub fn baseline_comparison_html(comparison: &crate::baseline::BaselineComparison) -> String {
    let mut html = String::new();
    html.push_str("<details open><summary><h2>Baseline Comparison</h2></summary>\n");

    if !comparison.warnings.is_empty() {
        for w in &comparison.warnings {
            html.push_str(&format!(
                "<p><span class=\"pill pill-yellow\">⚠</span> {w}</p>\n"
            ));
        }
    }

    html.push_str("<table><tr><th>benchmark</th><th>baseline</th><th>current</th><th>change</th><th>status</th></tr>\n");

    for delta in &comparison.benchmarks {
        let color = if delta.regressed {
            "var(--red)"
        } else if delta.improved {
            "var(--green)"
        } else {
            "inherit"
        };
        let status = if delta.regressed {
            "<span class=\"pill pill-red\">▲ REGRESSION</span>"
        } else if delta.improved {
            "<span class=\"pill pill-green\">▼ improved</span>"
        } else {
            "<span class=\"pill pill-dim\">unchanged</span>"
        };
        html.push_str(&format!(
            "<tr style=\"color:{color}\"><td>{}::{}</td><td>{}</td><td>{}</td><td>{:+.2}%</td><td>{status}</td></tr>\n",
            delta.group, delta.name,
            format_ns(delta.baseline_mean),
            format_ns(delta.new_mean),
            delta.pct_change,
        ));
    }
    html.push_str("</table>\n");

    // Summary
    let total = comparison.regressions + comparison.improvements + comparison.unchanged;
    html.push_str(&format!(
        "<p><strong>{}</strong> benchmarks: \
         <span class=\"pill pill-red\">{} regressions</span> \
         <span class=\"pill pill-green\">{} improvements</span> \
         <span class=\"pill pill-dim\">{} unchanged</span></p>\n",
        total, comparison.regressions, comparison.improvements, comparison.unchanged,
    ));

    if !comparison.new_benchmarks.is_empty() {
        html.push_str(&format!(
            "<p>New (not in baseline): {}</p>\n",
            comparison.new_benchmarks.join(", ")
        ));
    }
    if !comparison.missing_benchmarks.is_empty() {
        html.push_str(&format!(
            "<p>Missing (in baseline): {}</p>\n",
            comparison.missing_benchmarks.join(", ")
        ));
    }

    html.push_str("</details>\n");
    html
}

/// Generate a complete HTML report as a string.
pub fn to_html(result: &SuiteResult) -> String {
    let mut html = String::with_capacity(32_000);

    html.push_str(HTML_HEAD);
    html.push_str(&format!(
        "<p class=\"cpu-placement\">{}</p>\n",
        html_escape(&result.cpu_evidence(None))
    ));
    html.push_str(&format!(
        "<h1>zenbench <small>{}</small></h1>\n",
        result.run_id
    ));

    // Header metadata
    html.push_str("<div class=\"header-meta\">");
    if let Some(hash) = &result.git_hash {
        html.push_str(&format!("<span>git: <code>{hash}</code></span>"));
    }
    if let Some(ci) = &result.ci_environment {
        html.push_str(&format!("<span>ci: {ci}</span>"));
    }
    html.push_str(&format!(
        "<span>total: {:.1}s</span>",
        result.total_time.as_secs_f64()
    ));
    if result.gate_waits > 0 {
        html.push_str(&format!("<span>{} noisy rounds</span>", result.gate_waits));
    }
    html.push_str(&format!(
        "<span>timer: {}ns</span>",
        result.timer_resolution_ns
    ));
    html.push_str(&format!(
        "<span>overhead: {:.2}ns/iter</span>",
        result.loop_overhead_ns
    ));
    if let Some(tb) = &result.testbed {
        html.push_str(&format!(
            "<span>{} ({}/{})</span>",
            tb.cpu_model, tb.arch, tb.os
        ));
    }
    if let Some(cal) = &result.calibration {
        html.push_str(&format!(
            "<span>cal: int={:.2}ns mem_bw={:.1}GiB/s lat={:.1}ns</span>",
            cal.integer_ns, cal.memory_bw_gibps, cal.memory_lat_ns
        ));
    }
    html.push_str("</div>\n");

    for comp in &result.comparisons {
        html.push_str(&format!(
            "<p class=\"cpu-placement\">{}</p>\n",
            html_escape(&result.cpu_evidence(Some(comp)))
        ));
        html.push_str(&render_group(comp));
    }

    html.push_str("<footer style=\"margin-top:2rem;padding:1rem 0;border-top:1px solid var(--border);color:var(--dim);font-size:0.85rem;text-align:center\">\
        Generated by <a href=\"https://github.com/imazen/zenbench\" style=\"color:var(--accent)\">zenbench</a> · \
        <a href=\"https://imazen.github.io/zenbench\" style=\"color:var(--accent)\">Documentation</a>\
        </footer>\n");
    if !result.process_comparisons.is_empty() {
        html.push_str(&format!(
            "<pre>{}</pre>",
            html_escape(&result.process_report())
        ));
    }
    html.push_str("</div></body></html>\n");
    html
}

fn render_group(comp: &ComparisonResult) -> String {
    let mut html = String::new();
    let tp_unit = comp.throughput_unit.as_deref();
    let has_throughput = comp.throughput.is_some();

    // Group header
    let mut meta_parts = vec![format!("{} rounds", comp.completed_rounds)];
    if comp.iterations_per_sample > 0 {
        meta_parts.push(format!("{} calls/sample", comp.iterations_per_sample));
    }
    if comp.cache_firewall {
        meta_parts.push("cache firewall".to_string());
    }
    if comp.cold_start {
        meta_parts.push("cold start".to_string());
    }
    html.push_str(&format!(
        "<details open><summary><h2>{}</h2>\
         <span class=\"meta\">{}</span></summary>\n",
        comp.group_name,
        meta_parts.join(" · "),
    ));

    // Methodology explanation
    html.push_str("<p class=\"methodology\">");
    html.push_str(&format!(
        "Each <strong>round</strong>, all {} benchmarks run in shuffled order. \
         Each benchmark runs <strong>{} calls</strong> (iterations) per round to produce one sample. \
         After <strong>{} rounds</strong>, paired statistics compare the round-by-round differences.",
        comp.benchmarks.len(),
        comp.iterations_per_sample,
        comp.completed_rounds,
    ));
    if comp.cold_start {
        html.push_str(" <strong>Cold-start mode</strong>: 1 call per sample with cache eviction between benchmarks.");
    }
    html.push_str("</p>\n");

    // Baseline lookup
    let baseline_name = comp
        .analyses
        .first()
        .map(|(base, _, _)| base.as_str())
        .unwrap_or_else(|| {
            comp.benchmarks
                .first()
                .map(|b| b.name.as_str())
                .unwrap_or("")
        });
    let baseline_analyses: std::collections::HashMap<&str, &crate::stats::PairedAnalysis> = comp
        .analyses
        .iter()
        .filter(|(base, _, _)| base == baseline_name)
        .map(|(_, cand, a)| (cand.as_str(), a))
        .collect();
    let fastest_mean = comp
        .benchmarks
        .iter()
        .map(|b| b.summary.mean)
        .fold(f64::INFINITY, f64::min);

    // Main table — real columns for alignment
    html.push_str("<table><tr class=\"header-row\"><th>benchmark</th><th>min</th><th>mean</th><th>±mad</th><th>95% CI</th>");
    if has_throughput {
        html.push_str("<th>throughput</th>");
    }
    html.push_str("</tr>\n");

    let mut current_subgroup: Option<&str> = None;

    for bench in &comp.benchmarks {
        // Subgroup header row
        if bench.subgroup.as_deref() != current_subgroup {
            current_subgroup = bench.subgroup.as_deref();
            if let Some(sg) = current_subgroup {
                let ncols = if has_throughput { 6 } else { 5 };
                html.push_str(&format!(
                    "<tr class=\"subgroup\"><td colspan=\"{ncols}\">{sg}</td></tr>\n"
                ));
            }
        }

        let is_fastest =
            (bench.summary.mean - fastest_mean).abs() < f64::EPSILON && comp.benchmarks.len() > 1;
        let cls = if is_fastest { " class=\"fastest\"" } else { "" };

        // CI column
        let ci_str = if bench.name == baseline_name {
            if let Some(ci) = &bench.mean_ci {
                format!("[{}–{}]", format_ns(ci.lower), format_ns(ci.upper))
            } else {
                "—".to_string()
            }
        } else if let Some(a) = baseline_analyses.get(bench.name.as_str()) {
            let bm = a.baseline.mean;
            if bm.abs() > f64::EPSILON {
                let lo = a.ci_lower / bm * 100.0;
                let hi = a.ci_upper / bm * 100.0;
                let color = if hi < 0.0 {
                    "color:#9ece6a"
                } else if lo > 0.0 {
                    "color:#f7768e"
                } else {
                    ""
                };
                format!("<span style=\"{color}\">[{lo:+.1}%–{hi:+.1}%]</span>")
            } else {
                "—".to_string()
            }
        } else {
            "—".to_string()
        };

        // Throughput cell
        let tp = if has_throughput {
            comp.throughput
                .as_ref()
                .map(|tp| {
                    let (val, unit) = tp.compute(bench.summary.mean, tp_unit);
                    format!("<td>{val:.2} {unit}</td>")
                })
                .unwrap_or_else(|| "<td></td>".to_string())
        } else {
            String::new()
        };

        let analysis = baseline_analyses.get(bench.name.as_str()).copied();
        let ncols = if has_throughput { 6 } else { 5 };
        let bench_id = format!(
            "b-{}-{}",
            comp.group_name.replace(' ', "_"),
            bench.name.replace(' ', "_")
        );

        // Data row — real table cells for column alignment
        html.push_str(&format!(
            "<tr{cls}>\
             <td><input type=\"checkbox\" id=\"{bench_id}\" class=\"detail-toggle\" hidden>\
             <label class=\"bench-toggle\" for=\"{bench_id}\">{}</label></td>\
             <td>{}</td><td>{}</td><td>±{}</td><td>{ci_str}</td>{tp}</tr>\n",
            bench.name,
            format_ns(bench.summary.min),
            format_ns(bench.summary.mean),
            format_ns(bench.summary.mad),
        ));
        // Detail row — hidden by default, shown when checkbox checked
        html.push_str(&format!(
            "<tr class=\"detail-row\"><td colspan=\"{ncols}\">\n"
        ));
        html.push_str(&render_bench_detail_content(bench, analysis));
        html.push_str("</td></tr>\n");
    }
    html.push_str("</table>\n");

    // SVG bar chart — matrix layout when benchmarks have variant/param names
    html.push_str(&render_chart(comp));

    html.push_str("</details>\n");
    html
}

fn render_bench_detail_content(
    bench: &crate::results::BenchmarkResult,
    analysis: Option<&crate::stats::PairedAnalysis>,
) -> String {
    let mut html = String::new();
    html.push_str("<div class=\"detail-grid\">\n");

    // Summary stats
    let s = &bench.summary;
    html.push_str("<div class=\"detail-section\"><h4>Summary</h4><table class=\"detail-table\">");
    html.push_str(&format!("<tr><td>n</td><td>{}</td></tr>", s.n));
    html.push_str(&format!(
        "<tr><td>min</td><td>{}</td></tr>",
        format_ns(s.min)
    ));
    html.push_str(&format!(
        "<tr><td>mean</td><td>{}</td></tr>",
        format_ns(s.mean)
    ));
    html.push_str(&format!(
        "<tr><td>median</td><td>{}</td></tr>",
        format_ns(s.median)
    ));
    html.push_str(&format!(
        "<tr><td>max</td><td>{}</td></tr>",
        format_ns(s.max)
    ));
    html.push_str(&format!(
        "<tr><td>MAD</td><td>{}</td></tr>",
        format_ns(s.mad)
    ));
    html.push_str(&format!(
        "<tr><td>std dev</td><td>{}</td></tr>",
        format_ns(s.std_dev())
    ));
    let cv = s.cv() * 100.0;
    let cv_label = if cv < 5.0 {
        "excellent"
    } else if cv < 15.0 {
        "good"
    } else if cv < 30.0 {
        "noisy"
    } else {
        "very noisy — try a quieter system"
    };
    let cv_pill = if cv < 5.0 {
        "pill-green"
    } else if cv < 15.0 {
        "pill-dim"
    } else if cv < 30.0 {
        "pill-yellow"
    } else {
        "pill-red"
    };
    html.push_str(&format!(
        "<tr><td>CV</td><td>{cv:.1}% <span class=\"pill {cv_pill}\">{cv_label}</span></td></tr>",
    ));
    if bench.cold_start_ns > 0.0 {
        html.push_str(&format!(
            "<tr><td>cold start</td><td>{}</td></tr>",
            format_ns(bench.cold_start_ns)
        ));
    }
    if let Some(ci) = &bench.mean_ci {
        html.push_str(&format!(
            "<tr><td>mean CI</td><td>[{} – {}]</td></tr>",
            format_ns(ci.lower),
            format_ns(ci.upper)
        ));
    }
    if bench.timer_ticks_per_sample < 50.0 {
        html.push_str(&format!(
            "<tr><td>timer ticks/sample</td><td>{:.0} <span class=\"pill pill-yellow\">resolution-limited</span></td></tr>",
            bench.timer_ticks_per_sample,
        ));
    }
    if let Some(slope) = bench.slope_ns {
        html.push_str(&format!(
            "<tr><td>slope (OLS)</td><td>{}</td></tr>",
            format_ns(slope)
        ));
    }
    html.push_str("</table></div>\n");

    // Paired analysis (if vs baseline)
    if let Some(a) = analysis {
        html.push_str(
            "<div class=\"detail-section\"><h4>vs Baseline</h4><table class=\"detail-table\">",
        );
        html.push_str(&format!(
            "<tr><td>change</td><td>{:+.2}%</td></tr>",
            a.pct_change
        ));
        let sig_pill = if a.resolution_limited {
            "<span class=\"pill pill-yellow\">below timer resolution</span>"
        } else if a.significant {
            "<span class=\"pill pill-green\">yes — real difference</span>"
        } else {
            "<span class=\"pill pill-dim\">no — within noise</span>"
        };
        html.push_str(&format!("<tr><td>significant</td><td>{sig_pill}</td></tr>",));
        let d = a.cohens_d.abs();
        let d_label = if d < 0.2 {
            "negligible"
        } else if d < 0.5 {
            "small"
        } else if d < 0.8 {
            "medium"
        } else {
            "large"
        };
        html.push_str(&format!(
            "<tr><td>effect size</td><td>d={:.2} <span class=\"pill pill-dim\">{d_label}</span></td></tr>",
            a.cohens_d,
        ));
        html.push_str(&format!(
            "<tr><td>Wilcoxon p</td><td>{:.4}</td></tr>",
            a.wilcoxon_p
        ));
        html.push_str(&format!(
            "<tr><td>CI</td><td>[{} – {}]</td></tr>",
            format_ns(a.ci_lower),
            format_ns(a.ci_upper)
        ));
        let drift = a.drift_correlation;
        let drift_label = if drift.abs() < 0.3 {
            "stable — no systematic trend"
        } else if drift > 0.0 {
            "later rounds slower — possible thermal throttling"
        } else {
            "later rounds faster — cache/branch predictor warming up"
        };
        let drift_pill = if drift.abs() < 0.3 {
            "pill-green"
        } else if drift.abs() < 0.6 {
            "pill-yellow"
        } else {
            "pill-red"
        };
        html.push_str(&format!(
            "<tr><td>drift</td><td>r={drift:.2} <span class=\"{drift_pill} pill\">{drift_label}</span></td></tr>",
        ));
        html.push_str(&format!(
            "<tr><td>samples</td><td>{}</td></tr>",
            a.n_samples
        ));
        html.push_str(&format!(
            "<tr><td>outliers removed</td><td>{}</td></tr>",
            a.n_outliers
        ));
        html.push_str("</table></div>\n");
    }

    // Alloc stats
    #[cfg(feature = "alloc-profiling")]
    if let Some(alloc) = &bench.alloc_stats {
        html.push_str(
            "<div class=\"detail-section\"><h4>Allocations</h4><table class=\"detail-table\">",
        );
        html.push_str(&format!(
            "<tr><td>allocs/iter</td><td>{:.1}</td></tr>",
            alloc.allocs_per_iter
        ));
        html.push_str(&format!(
            "<tr><td>deallocs/iter</td><td>{:.1}</td></tr>",
            alloc.deallocs_per_iter
        ));
        html.push_str(&format!(
            "<tr><td>reallocs/iter</td><td>{:.1}</td></tr>",
            alloc.reallocs_per_iter
        ));
        html.push_str(&format!(
            "<tr><td>bytes/iter</td><td>{:.0}</td></tr>",
            alloc.bytes_per_iter
        ));
        html.push_str("</table></div>\n");
    }

    // Tags
    if !bench.tags.is_empty() {
        html.push_str("<div class=\"detail-section\"><h4>Tags</h4><table class=\"detail-table\">");
        for (k, v) in &bench.tags {
            html.push_str(&format!("<tr><td>{k}</td><td>{v}</td></tr>"));
        }
        html.push_str("</table></div>\n");
    }

    html.push_str("</div>\n");
    html
}

// ---- Matrix chart support ----

/// Colors for grouped bar charts. Visually distinct on dark (#1a1b26) background.
const PALETTE: &[&str] = &[
    "#7aa2f7", // blue (Tokyo Night accent)
    "#9ece6a", // green
    "#e0af68", // amber
    "#f7768e", // pink
    "#bb9af7", // purple
    "#73daca", // teal
    "#ff9e64", // orange
    "#2ac3de", // cyan
];

/// Parsed matrix structure: benchmarks with `variant/param` names.
pub(crate) struct MatrixChart {
    /// Parameter values in order of first appearance (e.g., "256x256", "512x512").
    pub(crate) params: Vec<String>,
    /// Variant names sorted alphabetically for deterministic color assignment.
    pub(crate) variants: Vec<String>,
    /// (variant_idx, param_idx) → benchmark index in the ComparisonResult.
    pub(crate) cells: std::collections::HashMap<(usize, usize), usize>,
}

/// Try to detect matrix structure from benchmark names containing `/`.
pub(crate) fn detect_matrix(comp: &ComparisonResult) -> Option<MatrixChart> {
    let mut param_order: Vec<String> = Vec::new();
    let mut variant_set: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut entries: Vec<(String, String, usize)> = Vec::new(); // (variant, param, bench_idx)

    for (i, bench) in comp.benchmarks.iter().enumerate() {
        if let Some(slash) = bench.name.rfind('/') {
            let variant = bench.name[..slash].to_string();
            let param = bench.name[slash + 1..].to_string();
            if !param.is_empty() && !variant.is_empty() {
                if !param_order.contains(&param) {
                    param_order.push(param.clone());
                }
                variant_set.insert(variant.clone());
                entries.push((variant, param, i));
            }
        }
    }

    // Need at least 2 variants and 2 params to form a matrix
    if variant_set.len() < 2 || param_order.len() < 2 {
        return None;
    }
    // All benchmarks should have the `/` pattern (no mixed flat+matrix)
    if entries.len() != comp.benchmarks.len() {
        return None;
    }

    let mut variants: Vec<String> = variant_set.into_iter().collect();
    variants.sort();

    let variant_idx = |v: &str| variants.iter().position(|x| x == v).unwrap();
    let param_idx = |p: &str| param_order.iter().position(|x| x == p).unwrap();

    let mut cells = std::collections::HashMap::new();
    for (variant, param, bench_idx) in &entries {
        cells.insert((variant_idx(variant), param_idx(param)), *bench_idx);
    }

    Some(MatrixChart {
        params: param_order,
        variants,
        cells,
    })
}

/// Render a grouped bar chart SVG for matrix-structured benchmarks.
fn render_matrix_svg_bar_chart(comp: &ComparisonResult, matrix: &MatrixChart) -> String {
    let tp_unit = comp.throughput_unit.as_deref();
    let has_throughput = comp.throughput.is_some();

    let bar_h: usize = 22;
    let bar_gap: usize = 3;
    let section_gap: usize = 18;
    let header_h: usize = 20;
    let legend_h: usize = 30;
    let label_w: usize = 180;
    let chart_w: usize = 400;
    let value_w: usize = 130;
    let total_w = label_w + chart_w + value_w + 20;

    // Calculate total height
    let section_h = matrix.variants.len() * (bar_h + bar_gap) + header_h + section_gap;
    let total_h = legend_h + matrix.params.len() * section_h + 10;

    let mut svg = format!(
        "<svg width=\"100%\" viewBox=\"0 0 {total_w} {total_h}\" xmlns=\"http://www.w3.org/2000/svg\">\n\
         <style>\n\
           text {{ font-family: -apple-system, sans-serif; font-size: 12px; fill: #c0caf5; }}\n\
           .param {{ font-size: 13px; font-weight: 600; fill: #a9b1d6; }}\n\
           .value {{ font-size: 11px; fill: #737aa2; }}\n\
           .legend {{ font-size: 11px; fill: #a9b1d6; }}\n\
         </style>\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#1a1b26\" rx=\"6\"/>\n"
    );

    // Legend
    let mut lx = 12;
    for (vi, variant) in matrix.variants.iter().enumerate() {
        let color = PALETTE[vi % PALETTE.len()];
        svg.push_str(&format!(
            "<rect x=\"{lx}\" y=\"8\" width=\"12\" height=\"12\" rx=\"2\" fill=\"{color}\"/>\n\
             <text x=\"{}\" y=\"18\" class=\"legend\">{variant}</text>\n",
            lx + 16,
        ));
        lx += 16 + variant.len() * 7 + 14;
    }

    let mut y = legend_h;

    for (pi, param) in matrix.params.iter().enumerate() {
        // Section header
        svg.push_str(&format!(
            "<text x=\"{label_w}\" y=\"{}\" class=\"param\">{param}</text>\n",
            y + 14,
        ));
        y += header_h;

        // Per-section max for scaling
        let section_max = matrix
            .variants
            .iter()
            .enumerate()
            .filter_map(|(vi, _)| {
                matrix
                    .cells
                    .get(&(vi, pi))
                    .map(|&bi| comp.benchmarks[bi].summary.mean)
            })
            .fold(0.0_f64, f64::max);

        let section_min = matrix
            .variants
            .iter()
            .enumerate()
            .filter_map(|(vi, _)| {
                matrix
                    .cells
                    .get(&(vi, pi))
                    .map(|&bi| comp.benchmarks[bi].summary.mean)
            })
            .fold(f64::INFINITY, f64::min);

        for (vi, variant) in matrix.variants.iter().enumerate() {
            let color = PALETTE[vi % PALETTE.len()];

            if let Some(&bi) = matrix.cells.get(&(vi, pi)) {
                let bench = &comp.benchmarks[bi];
                let mean = bench.summary.mean;

                // Scale: slowest fills chart_w, fastest is proportionally shorter
                let frac = if has_throughput && section_min > 0.0 {
                    section_min / mean // throughput: faster = longer bar
                } else {
                    mean / section_max // time: slower = longer bar
                };
                let bar_w = (frac * chart_w as f64).max(3.0) as usize;

                let is_fastest =
                    (mean - section_min).abs() < f64::EPSILON && matrix.variants.len() > 1;
                let opacity = if is_fastest { "1.0" } else { "0.8" };

                let value = if has_throughput {
                    comp.throughput
                        .as_ref()
                        .map(|tp| tp.format(mean, tp_unit))
                        .unwrap_or_default()
                } else {
                    format_ns(mean)
                };

                // Truncate variant name for label
                let label = if variant.len() > 22 {
                    format!("{}...", &variant[..20])
                } else {
                    variant.clone()
                };

                let ty = y + bar_h / 2;
                let lx = label_w - 8;
                let vx = label_w + bar_w + 6;
                let bh = bar_h - 2;
                svg.push_str(&format!(
                    "<text x=\"{lx}\" y=\"{ty}\" text-anchor=\"end\" dominant-baseline=\"middle\">{label}</text>\n\
                     <rect x=\"{label_w}\" y=\"{y}\" width=\"{bar_w}\" height=\"{bh}\" rx=\"3\" fill=\"{color}\" opacity=\"{opacity}\"/>\n\
                     <text x=\"{vx}\" y=\"{ty}\" class=\"value\" dominant-baseline=\"middle\">{value}</text>\n",
                ));
            }

            y += bar_h + bar_gap;
        }

        y += section_gap;
    }

    svg.push_str("</svg>\n");
    svg
}

/// Dispatch to matrix or flat chart based on benchmark name structure.
///
/// Used internally by the HTML report. For standalone SVG export, use
/// [`render_chart_standalone`].
fn render_chart(comp: &ComparisonResult) -> String {
    if let Some(matrix) = detect_matrix(comp) {
        render_matrix_svg_bar_chart(comp, &matrix)
    } else {
        render_svg_bar_chart(comp)
    }
}

/// Render a chart as a standalone SVG for README/docs embedding.
///
/// Uses `@media (prefers-color-scheme)` so one SVG works in both light and
/// dark contexts (e.g., GitHub). Includes ±MAD error indicators and
/// proper labeling with group name as title.
pub(crate) fn render_chart_standalone(comp: &ComparisonResult) -> String {
    if let Some(matrix) = detect_matrix(comp) {
        render_readme_matrix_svg(comp, &matrix)
    } else {
        render_readme_flat_svg(comp)
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Standalone dual-theme flat bar chart for README/docs embedding.
fn render_readme_flat_svg(comp: &ComparisonResult) -> String {
    if comp.benchmarks.len() < 2 {
        return String::new();
    }

    let tp_unit = comp.throughput_unit.as_deref();
    let has_throughput = comp.throughput.is_some();

    let mut sorted: Vec<&crate::results::BenchmarkResult> = comp.benchmarks.iter().collect();
    sorted.sort_by(|a, b| a.summary.mean.total_cmp(&b.summary.mean));

    let min_mean = sorted.first().map(|b| b.summary.mean).unwrap_or(1.0);
    let max_scale = sorted
        .iter()
        .map(|b| b.summary.mean + b.summary.mad)
        .fold(0.0_f64, f64::max)
        .max(1e-9);
    let fastest_mean = min_mean;

    let max_label_chars = sorted
        .iter()
        .map(|b| b.name.chars().count())
        .max()
        .unwrap_or(12)
        .min(34);
    let label_w: usize = (max_label_chars * 7 + 28).clamp(160, 270);
    let chart_w: usize = 360;
    let value_w: usize = 165;
    let total_w = label_w + chart_w + value_w + 18;

    let title_h: usize = 46;
    let bar_h: usize = 26;
    let gap: usize = 5;
    let total_h = title_h + sorted.len() * (bar_h + gap) + 12;

    let subtitle = if has_throughput {
        "throughput (higher is better)"
    } else {
        "mean time (lower is better)"
    };

    let mut svg = format!(
        "<svg width=\"100%\" viewBox=\"0 0 {total_w} {total_h}\" \
         xmlns=\"http://www.w3.org/2000/svg\">\n\
         <style>\n\
           text {{ font-family: -apple-system, 'Segoe UI', system-ui, sans-serif; }}\n\
           .bg {{ fill: #ffffff; }}\n\
           .title {{ font-size: 14px; font-weight: 600; fill: #24292f; }}\n\
           .subtitle {{ font-size: 11px; fill: #57606a; }}\n\
           .label {{ font-size: 11.5px; fill: #24292f; }}\n\
           .bar {{ fill: #0969da; }}\n\
           .bar-fastest {{ fill: #1a7f37; }}\n\
           .value {{ font-size: 11px; font-weight: 600; fill: #24292f; }}\n\
           .mad {{ font-size: 9.5px; fill: #57606a; }}\n\
           .whisker {{ stroke: #57606a; }}\n\
           @media (prefers-color-scheme: dark) {{\n\
             .bg {{ fill: #1a1b26; }}\n\
             .title {{ fill: #c0caf5; }}\n\
             .subtitle {{ fill: #737aa2; }}\n\
             .label {{ fill: #c0caf5; }}\n\
             .bar {{ fill: #7aa2f7; }}\n\
             .bar-fastest {{ fill: #9ece6a; }}\n\
             .value {{ fill: #c0caf5; }}\n\
             .mad {{ fill: #737aa2; }}\n\
             .whisker {{ stroke: #737aa2; }}\n\
           }}\n\
         </style>\n\
         <rect class=\"bg\" width=\"100%\" height=\"100%\" rx=\"6\"/>\n\
         <text x=\"16\" y=\"22\" class=\"title\">{}</text>\n\
         <text x=\"16\" y=\"37\" class=\"subtitle\">{subtitle}</text>\n",
        html_escape(&comp.group_name),
    );

    for (i, bench) in sorted.iter().enumerate() {
        let y = title_h + i * (bar_h + gap);
        let mean = bench.summary.mean;
        let mad = bench.summary.mad;
        let is_fastest = (mean - fastest_mean).abs() < f64::EPSILON;

        let frac = if has_throughput && min_mean > 0.0 && mean > 0.0 {
            (min_mean / mean).clamp(0.0, 1.0)
        } else {
            (mean / max_scale).clamp(0.0, 1.0)
        };
        let bar_w = (frac * chart_w as f64).max(3.0) as usize;
        let cls = if is_fastest { "bar-fastest" } else { "bar" };
        let label = html_escape(&truncate_chars(&bench.name, 34));
        let ty = y + bar_h / 2;
        let lx = label_w - 10;

        if has_throughput {
            let tp_str = comp
                .throughput
                .as_ref()
                .map(|tp| tp.format(mean, tp_unit))
                .unwrap_or_default();
            let detail = if mad > 0.0 {
                format!("{} \u{00b1}{}", format_ns(mean), format_ns(mad))
            } else {
                format_ns(mean)
            };
            let vx = label_w + bar_w + 8;
            svg.push_str(&format!(
                "  <text x=\"{lx}\" y=\"{ty}\" text-anchor=\"end\" dominant-baseline=\"middle\" class=\"label\">{label}</text>\n\
                   <rect class=\"{cls}\" x=\"{label_w}\" y=\"{y}\" width=\"{bar_w}\" height=\"{bar_h}\" rx=\"3\"/>\n\
                   <text x=\"{vx}\" y=\"{}\" dominant-baseline=\"middle\" class=\"value\">{}</text>\n\
                   <text x=\"{vx}\" y=\"{}\" dominant-baseline=\"middle\" class=\"mad\">{}</text>\n",
                ty - 5,
                html_escape(&tp_str),
                ty + 7,
                html_escape(&detail),
            ));
        } else {
            let whisker_w = if mad > 0.0 {
                ((mad / max_scale) * chart_w as f64)
                    .min((chart_w.saturating_sub(bar_w)) as f64)
                    .max(0.0) as usize
            } else {
                0
            };
            let whisker_end = label_w + bar_w + whisker_w;
            let vx = whisker_end + 8;
            svg.push_str(&format!(
                "  <text x=\"{lx}\" y=\"{ty}\" text-anchor=\"end\" dominant-baseline=\"middle\" class=\"label\">{label}</text>\n\
                   <rect class=\"{cls}\" x=\"{label_w}\" y=\"{y}\" width=\"{bar_w}\" height=\"{bar_h}\" rx=\"3\"/>\n",
            ));
            if whisker_w > 0 {
                let whisker_top = y + 6;
                let whisker_bot = y + bar_h - 6;
                svg.push_str(&format!(
                    "  <line x1=\"{}\" y1=\"{ty}\" x2=\"{whisker_end}\" y2=\"{ty}\" class=\"whisker\" stroke-width=\"1.5\"/>\n\
                       <line x1=\"{whisker_end}\" y1=\"{whisker_top}\" x2=\"{whisker_end}\" y2=\"{whisker_bot}\" class=\"whisker\" stroke-width=\"1\"/>\n",
                    label_w + bar_w,
                ));
            }
            if mad > 0.0 {
                svg.push_str(&format!(
                    "  <text x=\"{vx}\" y=\"{}\" dominant-baseline=\"middle\" class=\"value\">{}</text>\n\
                       <text x=\"{vx}\" y=\"{}\" dominant-baseline=\"middle\" class=\"mad\">\u{00b1}{}</text>\n",
                    ty - 5,
                    html_escape(&format_ns(mean)),
                    ty + 7,
                    html_escape(&format_ns(mad)),
                ));
            } else {
                svg.push_str(&format!(
                    "  <text x=\"{vx}\" y=\"{ty}\" dominant-baseline=\"middle\" class=\"value\">{}</text>\n",
                    html_escape(&format_ns(mean)),
                ));
            }
        }
    }

    svg.push_str("</svg>\n");
    svg
}

/// Standalone dual-theme matrix chart for README embedding.
fn render_readme_matrix_svg(comp: &ComparisonResult, matrix: &MatrixChart) -> String {
    let tp_unit = comp.throughput_unit.as_deref();
    let has_throughput = comp.throughput.is_some();

    let bar_h: usize = 24;
    let bar_gap: usize = 4;
    let section_gap: usize = 22;
    let header_h: usize = 24;
    let title_h: usize = 32;
    let legend_h: usize = 32;
    let label_w: usize = 160;
    let chart_w: usize = 420;
    let value_w: usize = 160; // wider for "123.4ms ±1.2"
    let total_w = label_w + chart_w + value_w + 20;

    let section_h = matrix.variants.len() * (bar_h + bar_gap) + header_h + section_gap;
    let total_h = title_h + legend_h + matrix.params.len() * section_h + 10;

    let mut svg = format!(
        "<svg width=\"100%\" viewBox=\"0 0 {total_w} {total_h}\" \
         xmlns=\"http://www.w3.org/2000/svg\">\n\
         <style>\n\
           text {{ font-family: -apple-system, 'Segoe UI', system-ui, sans-serif; }}\n\
           .title {{ font-size: 14px; font-weight: 600; }}\n\
           .param {{ font-size: 12px; font-weight: 600; }}\n\
           .label {{ font-size: 11px; }}\n\
           .value {{ font-size: 10.5px; }}\n\
           .mad {{ font-size: 9.5px; }}\n\
           .legend {{ font-size: 11px; }}\n\
           @media (prefers-color-scheme: dark) {{\n\
             .bg {{ fill: #1a1b26; }}\n\
             .title {{ fill: #c0caf5; }}\n\
             .param {{ fill: #a9b1d6; }}\n\
             .label {{ fill: #c0caf5; }}\n\
             .value {{ fill: #a9b1d6; }}\n\
             .mad {{ fill: #565f89; }}\n\
             .legend {{ fill: #a9b1d6; }}\n\
             .whisker {{ stroke: #565f89; }}\n\
           }}\n\
           @media (prefers-color-scheme: light) {{\n\
             .bg {{ fill: #ffffff; }}\n\
             .title {{ fill: #24292f; }}\n\
             .param {{ fill: #57606a; }}\n\
             .label {{ fill: #24292f; }}\n\
             .value {{ fill: #57606a; }}\n\
             .mad {{ fill: #8b949e; }}\n\
             .legend {{ fill: #57606a; }}\n\
             .whisker {{ stroke: #8b949e; }}\n\
           }}\n\
         </style>\n\
         <rect class=\"bg\" width=\"100%\" height=\"100%\" rx=\"6\"/>\n"
    );

    // Title
    svg.push_str(&format!(
        "<text x=\"{x}\" y=\"22\" class=\"title\">{}</text>\n",
        comp.group_name,
        x = label_w,
    ));

    // Legend
    let mut lx: usize = 12;
    let ly = title_h + 6;
    for (vi, variant) in matrix.variants.iter().enumerate() {
        let color = PALETTE[vi % PALETTE.len()];
        svg.push_str(&format!(
            "<rect x=\"{lx}\" y=\"{ly}\" width=\"12\" height=\"12\" rx=\"2\" fill=\"{color}\"/>\n\
             <text x=\"{}\" y=\"{}\" class=\"legend\">{variant}</text>\n",
            lx + 16,
            ly + 10,
        ));
        lx += 16 + variant.len() * 7 + 14;
    }

    let mut y = title_h + legend_h;

    for (pi, param) in matrix.params.iter().enumerate() {
        // Section header
        svg.push_str(&format!(
            "<text x=\"{label_w}\" y=\"{}\" class=\"param\">{param}</text>\n",
            y + 16,
        ));
        y += header_h;

        // Per-section max for scaling
        let section_max = matrix
            .variants
            .iter()
            .enumerate()
            .filter_map(|(vi, _)| {
                matrix.cells.get(&(vi, pi)).map(|&bi| {
                    let b = &comp.benchmarks[bi];
                    b.summary.mean + b.summary.mad // include MAD in scale
                })
            })
            .fold(0.0_f64, f64::max);

        let section_min = matrix
            .variants
            .iter()
            .enumerate()
            .filter_map(|(vi, _)| {
                matrix
                    .cells
                    .get(&(vi, pi))
                    .map(|&bi| comp.benchmarks[bi].summary.mean)
            })
            .fold(f64::INFINITY, f64::min);

        for (vi, variant) in matrix.variants.iter().enumerate() {
            let color = PALETTE[vi % PALETTE.len()];

            if let Some(&bi) = matrix.cells.get(&(vi, pi)) {
                let bench = &comp.benchmarks[bi];
                let mean = bench.summary.mean;
                let mad = bench.summary.mad;

                let frac = if has_throughput && section_min > 0.0 {
                    section_min / mean
                } else {
                    mean / section_max
                };
                let bar_w = (frac * chart_w as f64).max(3.0) as usize;

                let is_fastest =
                    (mean - section_min).abs() < f64::EPSILON && matrix.variants.len() > 1;
                let opacity = if is_fastest { "0.95" } else { "0.75" };

                let mean_str = if has_throughput {
                    comp.throughput
                        .as_ref()
                        .map(|tp| tp.format(mean, tp_unit))
                        .unwrap_or_default()
                } else {
                    format_ns(mean)
                };

                let mad_str = format_ns(mad);

                let label = if variant.len() > 20 {
                    format!("{}...", &variant[..18])
                } else {
                    variant.clone()
                };

                let ty = y + bar_h / 2;
                let lx = label_w - 8;
                let vx = label_w + bar_w + 8;
                let bh = bar_h - 2;

                // MAD whisker line
                let mad_frac = mad / section_max;
                let whisker_w = (mad_frac * chart_w as f64).clamp(1.0, 40.0) as usize;
                let whisker_x = label_w + bar_w;
                let whisker_top = y + 4;
                let whisker_bot = y + bh - 4;

                svg.push_str(&format!(
                    "<text x=\"{lx}\" y=\"{ty}\" text-anchor=\"end\" \
                     dominant-baseline=\"middle\" class=\"label\">{label}</text>\n\
                     <rect x=\"{label_w}\" y=\"{y}\" width=\"{bar_w}\" \
                     height=\"{bh}\" rx=\"3\" fill=\"{color}\" opacity=\"{opacity}\"/>\n\
                     <line x1=\"{whisker_x}\" y1=\"{ty}\" \
                     x2=\"{}\" y2=\"{ty}\" \
                     class=\"whisker\" stroke-width=\"1.5\"/>\n\
                     <line x1=\"{}\" y1=\"{whisker_top}\" \
                     x2=\"{}\" y2=\"{whisker_bot}\" \
                     class=\"whisker\" stroke-width=\"1\"/>\n\
                     <text x=\"{vx}\" y=\"{}\" \
                     dominant-baseline=\"middle\" class=\"value\">{mean_str}</text>\n\
                     <text x=\"{vx}\" y=\"{}\" \
                     dominant-baseline=\"middle\" class=\"mad\">\u{00b1}{mad_str}</text>\n",
                    whisker_x + whisker_w, // whisker horizontal end
                    whisker_x + whisker_w, // whisker cap x
                    whisker_x + whisker_w, // whisker cap x
                    ty - 5,                // value text (above center)
                    ty + 6,                // MAD text (below center)
                ));
            }

            y += bar_h + bar_gap;
        }

        y += section_gap;
    }

    svg.push_str("</svg>\n");
    svg
}

fn render_svg_bar_chart(comp: &ComparisonResult) -> String {
    if comp.benchmarks.len() < 2 {
        return String::new();
    }

    let tp_unit = comp.throughput_unit.as_deref();
    let has_throughput = comp.throughput.is_some();

    let mut sorted: Vec<&crate::results::BenchmarkResult> = comp.benchmarks.iter().collect();
    sorted.sort_by(|a, b| a.summary.mean.total_cmp(&b.summary.mean));

    let max_mean = sorted.last().map(|b| b.summary.mean).unwrap_or(1.0);
    let min_mean = sorted.first().map(|b| b.summary.mean).unwrap_or(1.0);
    let fastest_mean = sorted
        .first()
        .map(|b| b.summary.mean)
        .unwrap_or(f64::INFINITY);

    let bar_h = 24;
    let gap = 4;
    let label_w = 200;
    let chart_w = 400;
    let value_w = 140;
    let total_w = label_w + chart_w + value_w + 20;
    let total_h = sorted.len() * (bar_h + gap) + 10;

    let mut svg = format!(
        "<svg width=\"100%\" viewBox=\"0 0 {total_w} {total_h}\" xmlns=\"http://www.w3.org/2000/svg\">\n\
         <style>\n\
           text {{ font-family: -apple-system, sans-serif; font-size: 13px; fill: #c0caf5; }}\n\
           .bar {{ fill: #7aa2f7; }}\n\
           .bar-fastest {{ fill: #9ece6a; }}\n\
           .value {{ font-size: 12px; fill: #565f89; }}\n\
         </style>\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#1a1b26\" rx=\"6\"/>\n"
    );

    for (i, bench) in sorted.iter().enumerate() {
        let y = i * (bar_h + gap) + 5;
        let is_fastest = (bench.summary.mean - fastest_mean).abs() < f64::EPSILON;

        let frac = if has_throughput && min_mean > 0.0 {
            min_mean / bench.summary.mean
        } else {
            bench.summary.mean / max_mean
        };
        let bar_w = (frac * chart_w as f64).max(2.0) as usize;
        let cls = if is_fastest { "bar-fastest" } else { "bar" };

        let label = if bench.name.len() > 25 {
            format!("{}…", &bench.name[..24])
        } else {
            bench.name.clone()
        };

        let value = if has_throughput {
            comp.throughput
                .as_ref()
                .map(|tp| tp.format(bench.summary.mean, tp_unit))
                .unwrap_or_default()
        } else {
            format_ns(bench.summary.mean)
        };

        svg.push_str(&format!(
            "  <text x=\"5\" y=\"{ty}\" dominant-baseline=\"middle\">{label}</text>\n\
             <rect class=\"{cls}\" x=\"{label_w}\" y=\"{y}\" width=\"{bar_w}\" height=\"{bar_h}\" rx=\"3\"/>\n\
             <text class=\"value\" x=\"{vx}\" y=\"{ty}\" dominant-baseline=\"middle\">{value}</text>\n",
            ty = y + bar_h / 2,
            vx = label_w + bar_w + 8,
        ));
    }

    svg.push_str("</svg>\n");
    svg
}

const HTML_HEAD: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>zenbench results</title>
<style>
  :root { --bg: #1a1b26; --fg: #c0caf5; --accent: #7aa2f7; --dim: #737aa2; --green: #9ece6a; --red: #f7768e; --yellow: #e0af68; --surface: #24283b; --border: #2f3549; }
  body { font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif; background: var(--bg); color: var(--fg); margin: 0; padding: 0; font-size: 15px; line-height: 1.5; }
  .container { max-width: 1060px; margin: 0 auto; padding: 2rem; }
  h1 { color: #fff; margin-bottom: 0.5rem; font-size: 1.8rem; } h1 small { color: var(--dim); font-weight: normal; font-size: 0.4em; }
  h2 { color: var(--accent); font-size: 1.2rem; margin: 0; display: inline; }
  h4 { color: var(--accent); font-size: 0.95rem; margin: 0.6rem 0 0.3rem; }
  .meta { color: var(--dim); font-size: 0.9rem; margin-left: 1rem; }
  .header-meta { display: flex; gap: 1.5rem; flex-wrap: wrap; color: var(--dim); font-size: 0.9rem; margin-bottom: 1.2rem; padding: 0.6rem 0.8rem; background: var(--surface); border-radius: 6px; }
  summary { cursor: pointer; padding: 0.5rem 0; }
  summary:hover { opacity: 0.8; }
  details { margin: 0.8rem 0; border: 1px solid var(--border); border-radius: 8px; padding: 0.8rem 1.2rem; }
  table { border-collapse: collapse; width: 100%; margin: 0.5rem 0; }
  th, td { padding: 0.5rem 0.8rem; text-align: right; font-size: 1.05rem; border: none; }
  th { color: var(--dim); font-weight: 600; font-size: 0.85rem; border-bottom: 2px solid var(--border); }
  th:first-child, td:first-child { text-align: left; }
  td { font-variant-numeric: tabular-nums; }
  .header-row th { padding-bottom: 0.4rem; }
  tr:hover > td { background: rgba(255,255,255,0.03); }
  .fastest > td { color: var(--green); }
  .subgroup td { color: var(--dim); font-style: italic; font-size: 0.9rem; padding-top: 0.8rem; border-bottom: 1px solid var(--border); text-align: left; }
  .bench-toggle { cursor: pointer; white-space: nowrap; }
  .bench-toggle::before { content: '▸ '; color: var(--dim); }
  .detail-toggle:checked + .bench-toggle::before { content: '▾ '; }
  .bench-toggle:hover { opacity: 0.8; }
  .detail-row { display: none; }
  .detail-row td { padding: 0.2rem 0.8rem 0.6rem; border: none; }
  tr:has(.detail-toggle:checked) + .detail-row { display: table-row; }
  .detail-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(240px, 1fr)); gap: 0.6rem; padding: 0.6rem 0; }
  .detail-section { background: var(--surface); border-radius: 6px; padding: 0.6rem 0.9rem; }
  .detail-table { margin: 0; }
  .detail-table td { font-size: 0.9rem; padding: 0.2rem 0.5rem; border-bottom: 1px solid rgba(255,255,255,0.05); }
  .detail-table td:first-child { color: var(--dim); width: 45%; }
  .explain { font-size: 0.8rem; color: var(--dim); font-style: italic; margin-top: 0.15rem; }
  .methodology { font-size: 0.85rem; color: var(--dim); margin: 0.3rem 0 0.6rem; line-height: 1.6; }
  .methodology strong { color: var(--fg); font-weight: 500; }
  .pill { display: inline-block; font-size: 0.75rem; padding: 0.1em 0.5em; border-radius: 10px; font-weight: 600; }
  .pill-green { background: rgba(158,206,106,0.15); color: var(--green); }
  .pill-red { background: rgba(247,118,142,0.15); color: var(--red); }
  .pill-yellow { background: rgba(224,175,104,0.15); color: var(--yellow); }
  .pill-dim { background: rgba(115,122,162,0.15); color: var(--dim); }
  svg { margin: 0.8rem 0; display: block; max-width: 100%; }
  code { background: var(--surface); padding: 0.15em 0.4em; border-radius: 3px; font-size: 0.9em; }
</style>
</head>
<body><div class="container">
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::results::{BenchmarkResult, ComparisonResult};
    use crate::stats::Summary;

    fn make_bench(name: &str, mean: f64) -> BenchmarkResult {
        BenchmarkResult {
            name: name.to_string(),
            summary: Summary::from_slice(&[mean * 0.95, mean, mean * 1.05]),
            ..Default::default()
        }
    }

    fn make_comp(name: &str, benches: Vec<BenchmarkResult>) -> ComparisonResult {
        ComparisonResult {
            config: None,
            group_name: name.to_string(),
            benchmarks: benches,
            analyses: Vec::new(),
            samples: Vec::new(),
            completed_rounds: 30,
            throughput: None,
            cache_firewall: false,
            cache_firewall_bytes: 0,
            baseline_only: false,
            throughput_unit: None,
            sort_by_speed: false,
            expect_sub_ns: false,
            cold_start: false,
            iterations_per_sample: 100,
            cpu_placement: None,
        }
    }

    #[test]
    fn detect_matrix_valid() {
        let comp = make_comp(
            "decode",
            vec![
                make_bench("mozjpeg/256x256", 275.0),
                make_bench("zune/256x256", 255.0),
                make_bench("zenjpeg/256x256", 246.0),
                make_bench("mozjpeg/512x512", 1060.0),
                make_bench("zune/512x512", 1080.0),
                make_bench("zenjpeg/512x512", 1030.0),
            ],
        );
        let m = detect_matrix(&comp).expect("should detect matrix");
        assert_eq!(m.variants, ["mozjpeg", "zenjpeg", "zune"]);
        assert_eq!(m.params, ["256x256", "512x512"]);
        assert_eq!(m.cells.len(), 6);
    }

    #[test]
    fn detect_matrix_flat_names() {
        let comp = make_comp(
            "sort",
            vec![make_bench("std_sort", 100.0), make_bench("unstable", 80.0)],
        );
        assert!(detect_matrix(&comp).is_none());
    }

    #[test]
    fn detect_matrix_single_param() {
        let comp = make_comp(
            "decode",
            vec![
                make_bench("mozjpeg/256x256", 275.0),
                make_bench("zune/256x256", 255.0),
            ],
        );
        // Only one parameter — not a matrix
        assert!(detect_matrix(&comp).is_none());
    }

    #[test]
    fn detect_matrix_single_variant() {
        let comp = make_comp(
            "decode",
            vec![
                make_bench("zenjpeg/256x256", 246.0),
                make_bench("zenjpeg/512x512", 1030.0),
            ],
        );
        // Only one variant — not a matrix
        assert!(detect_matrix(&comp).is_none());
    }

    #[test]
    fn render_matrix_produces_svg() {
        let comp = make_comp(
            "decode",
            vec![
                make_bench("mozjpeg/256", 275.0),
                make_bench("zenjpeg/256", 200.0),
                make_bench("mozjpeg/512", 1060.0),
                make_bench("zenjpeg/512", 900.0),
            ],
        );
        let svg = render_chart(&comp);
        assert!(svg.contains("<svg"), "should produce SVG");
        assert!(svg.contains("256"), "should contain param labels");
        assert!(svg.contains("512"), "should contain param labels");
        assert!(svg.contains("mozjpeg"), "should contain variant in legend");
        assert!(svg.contains("zenjpeg"), "should contain variant in legend");
        assert!(svg.contains(PALETTE[0]), "should use palette colors");
    }

    #[test]
    fn flat_chart_for_non_matrix() {
        let comp = make_comp(
            "sort",
            vec![
                make_bench("std_sort", 100.0),
                make_bench("unstable", 80.0),
                make_bench("parallel", 50.0),
            ],
        );
        let svg = render_chart(&comp);
        assert!(svg.contains("<svg"), "should produce SVG");
        assert!(svg.contains("std_sort"), "should contain bench names");
        // Should NOT have matrix structure (no param sections)
        assert!(!svg.contains("class=\"param\""), "should be flat chart");
    }
}
