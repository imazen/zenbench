//! Descriptive CSV import for rendering reports and charts from committed snapshots.
//!
//! CSV snapshots omit per-round paired distributions, execution contracts, and
//! replicate boundaries. They are strictly descriptive and can never satisfy
//! `SuiteResult::confirmation_issues()` or be used as `zenbench compare` inputs.

use crate::bench::Throughput;
use crate::results::{BenchmarkResult, ComparisonResult, RunId, SuiteResult};
use crate::stats::Summary;
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::Path;

// Cap CSV reads well below the 256 MiB evidence limit to prevent unbounded allocations.
const MAX_CSV_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThroughputKind {
    Bytes,
    Elements,
}

struct GroupAccumulator {
    group_name: String,
    benchmarks: Vec<BenchmarkResult>,
    max_rounds: usize,
    throughput_samples: Vec<(ThroughputKind, Option<String>, f64)>,
}

/// Load a descriptive `SuiteResult` from a CSV file (`to_csv`, `to_snapshot`,
/// or a tidy benchmark CSV with `mean_ns` / `median_ns` columns).
pub(crate) fn load_csv(path: &Path) -> io::Result<SuiteResult> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_CSV_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CSV_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "CSV input exceeds 64 MiB limit",
        ));
    }
    let text = String::from_utf8(bytes).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid UTF-8 CSV: {e}"),
        )
    })?;
    from_csv(&text)
}

/// Parse a descriptive `SuiteResult` from CSV text.
///
/// Accepts:
/// - `SuiteResult::to_csv()` output (`group,benchmark,...,mean_ns,mad_ns,...`)
/// - `SuiteResult::to_snapshot()` / `save_snapshot()` output (including leading `#` metadata lines)
/// - Compact summary CSVs with `group`/`case`, `benchmark`/`name`/`engine`, and `mean_ns`/`median_ns`
pub(crate) fn from_csv(input: &str) -> io::Result<SuiteResult> {
    let trimmed_input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut comment_lines = Vec::new();
    let mut csv_start = 0usize;
    let mut offset = 0usize;

    for line in trimmed_input.split_inclusive('\n') {
        let stripped = line.trim();
        if stripped.is_empty() || stripped.starts_with('#') {
            if let Some(comment) = stripped.strip_prefix('#') {
                comment_lines.push(comment.trim());
            }
            offset += line.len();
            csv_start = offset;
        } else {
            break;
        }
    }

    let records = parse_csv_records(&trimmed_input[csv_start..])?;
    let mut non_empty = records
        .into_iter()
        .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()));

    let header = non_empty
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "CSV has no header row"))?;

    let cols: HashMap<String, usize> = header
        .iter()
        .enumerate()
        .map(|(i, name)| (name.trim().to_ascii_lowercase(), i))
        .collect();

    let col_group = cols.get("group").or_else(|| cols.get("case")).copied();
    let col_bench = cols
        .get("benchmark")
        .or_else(|| cols.get("name"))
        .or_else(|| cols.get("engine"))
        .copied()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "CSV header must include a 'benchmark', 'name', or 'engine' column",
            )
        })?;
    let col_mean = cols.get("mean_ns").copied();
    let col_median = cols.get("median_ns").copied();
    if col_mean.is_none() && col_median.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "CSV header must include a 'mean_ns' or 'median_ns' column",
        ));
    }
    let col_mad = cols.get("mad_ns").copied();
    let col_std = cols.get("std_dev_ns").copied();
    let col_min = cols.get("min_ns").copied();
    let col_max = cols.get("max_ns").copied();
    let col_n = cols.get("n").copied();
    let col_rounds = cols.get("rounds").copied();
    let col_subgroup = cols.get("subgroup").copied();
    let col_cold = cols.get("cold_start_ns").copied();
    let col_unreliable = cols.get("unreliable").copied();
    let col_tp_val = cols
        .get("throughput_value")
        .or_else(|| cols.get("throughput_val"))
        .copied();
    let col_tp_unit = cols.get("throughput_unit").copied();
    let col_mp_s = cols.get("megapixels_s").copied();

    let mut groups: Vec<GroupAccumulator> = Vec::new();
    let mut group_indices: HashMap<String, usize> = HashMap::new();
    let mut unreliable = false;
    let mut row_count = 0usize;

    for (idx, row) in non_empty.enumerate() {
        let row_num = idx + 2;
        if row
            .first()
            .is_some_and(|first| first.trim_start().starts_with('#'))
        {
            continue;
        }
        let bench_name = cell(&row, col_bench).trim();
        if bench_name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("CSV row {row_num} has an empty benchmark name"),
            ));
        }

        let group_name = col_group
            .map(|c| cell(&row, c).trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("benchmarks")
            .to_string();

        let mean_opt = col_mean
            .map(|c| parse_opt_f64(cell(&row, c), "mean_ns", row_num))
            .transpose()?
            .flatten();
        let median_opt = col_median
            .map(|c| parse_opt_f64(cell(&row, c), "median_ns", row_num))
            .transpose()?
            .flatten();
        let mean = mean_opt.or(median_opt).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("CSV row {row_num} is missing a numeric timing value"),
            )
        })?;
        if !mean.is_finite() || mean < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("CSV row {row_num} has invalid timing value {mean}"),
            ));
        }
        let median = median_opt.unwrap_or(mean);
        let mad = col_mad
            .map(|c| parse_opt_f64(cell(&row, c), "mad_ns", row_num))
            .transpose()?
            .flatten()
            .unwrap_or(0.0)
            .max(0.0);
        let std_dev = col_std
            .map(|c| parse_opt_f64(cell(&row, c), "std_dev_ns", row_num))
            .transpose()?
            .flatten()
            .unwrap_or(0.0)
            .max(0.0);
        let min = col_min
            .map(|c| parse_opt_f64(cell(&row, c), "min_ns", row_num))
            .transpose()?
            .flatten()
            .unwrap_or(mean);
        let max = col_max
            .map(|c| parse_opt_f64(cell(&row, c), "max_ns", row_num))
            .transpose()?
            .flatten()
            .unwrap_or(mean);

        let n_opt = col_n
            .map(|c| parse_opt_usize(cell(&row, c), "n", row_num))
            .transpose()?
            .flatten();
        let rounds_opt = col_rounds
            .map(|c| parse_opt_usize(cell(&row, c), "rounds", row_num))
            .transpose()?
            .flatten();
        let n = n_opt.or(rounds_opt).unwrap_or(1);
        let rounds = rounds_opt.or(n_opt).unwrap_or(n);

        let cold_start_ns = col_cold
            .map(|c| parse_opt_f64(cell(&row, c), "cold_start_ns", row_num))
            .transpose()?
            .flatten()
            .unwrap_or(0.0)
            .max(0.0);
        let subgroup = col_subgroup
            .map(|c| cell(&row, c).trim())
            .filter(|s| !s.is_empty())
            .map(String::from);

        if let Some(c) = col_unreliable {
            if cell(&row, c).trim().eq_ignore_ascii_case("true") {
                unreliable = true;
            }
        }

        let mut summary = Summary::new();
        summary.n = n;
        summary.min = min;
        summary.max = max;
        summary.mean = mean;
        summary.variance = std_dev * std_dev;
        summary.median = median;
        summary.mad = mad;

        let bench = BenchmarkResult {
            name: bench_name.to_string(),
            summary,
            subgroup,
            cold_start_ns,
            ..Default::default()
        };

        let group_idx = if let Some(&existing) = group_indices.get(&group_name) {
            existing
        } else {
            let new_idx = groups.len();
            group_indices.insert(group_name.clone(), new_idx);
            groups.push(GroupAccumulator {
                group_name,
                benchmarks: Vec::new(),
                max_rounds: 0,
                throughput_samples: Vec::new(),
            });
            new_idx
        };

        let acc = &mut groups[group_idx];
        acc.benchmarks.push(bench);
        acc.max_rounds = acc.max_rounds.max(rounds);

        if mean > 0.0 {
            if let (Some(vc), Some(uc)) = (col_tp_val, col_tp_unit) {
                if let Some(val) = parse_opt_f64(cell(&row, vc), "throughput_val", row_num)? {
                    let unit = cell(&row, uc).trim();
                    if val > 0.0 && !unit.is_empty() {
                        if let Some(sample) = infer_throughput_sample(val, unit, mean) {
                            acc.throughput_samples.push(sample);
                        }
                    }
                }
            } else if let Some(mc) = col_mp_s {
                if let Some(mp_s) = parse_opt_f64(cell(&row, mc), "megapixels_s", row_num)? {
                    if mp_s > 0.0 {
                        let elements = mp_s * 1e6 * (mean / 1e9);
                        acc.throughput_samples.push((
                            ThroughputKind::Elements,
                            Some("px".to_string()),
                            elements,
                        ));
                    }
                }
            }
        }
        row_count += 1;
    }

    if row_count == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "CSV contains no benchmark rows",
        ));
    }

    let comparisons = groups
        .into_iter()
        .map(|acc| {
            let (throughput, throughput_unit) =
                resolve_group_throughput(&acc.throughput_samples, acc.benchmarks.len());
            ComparisonResult {
                group_name: acc.group_name,
                benchmarks: acc.benchmarks,
                completed_rounds: acc.max_rounds,
                throughput,
                throughput_unit,
                ..Default::default()
            }
        })
        .collect();

    let testbed = comment_lines
        .iter()
        .find_map(|c| c.strip_prefix("context="))
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        .and_then(|val| val.get("testbed").cloned())
        .and_then(|tb| serde_json::from_value(tb).ok());

    Ok(SuiteResult {
        run_id: RunId("csv-import".to_string()),
        comparisons,
        unreliable,
        testbed,
        ..Default::default()
    })
}

fn cell(row: &[String], index: usize) -> &str {
    row.get(index).map(String::as_str).unwrap_or("")
}

fn parse_opt_f64(raw: &str, col: &str, row_num: usize) -> io::Result<Option<f64>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val: f64 = trimmed.parse().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("CSV row {row_num} has non-numeric '{col}' value {trimmed:?}"),
        )
    })?;
    if !val.is_finite() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("CSV row {row_num} has non-finite '{col}' value {trimmed:?}"),
        ));
    }
    Ok(Some(val))
}

fn parse_opt_usize(raw: &str, col: &str, row_num: usize) -> io::Result<Option<usize>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Ok(v) = trimmed.parse::<usize>() {
        return Ok(Some(v));
    }
    // Accept integer floats like "30.0" that occasionally appear in exported CSVs.
    if let Ok(f) = trimmed.parse::<f64>() {
        if f.is_finite() && f >= 0.0 && f.fract() == 0.0 && f <= usize::MAX as f64 {
            return Ok(Some(f as usize));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("CSV row {row_num} has invalid integer '{col}' value {trimmed:?}"),
    ))
}

fn infer_throughput_sample(
    val: f64,
    unit: &str,
    mean_ns: f64,
) -> Option<(ThroughputKind, Option<String>, f64)> {
    let seconds = mean_ns / 1e9;
    match unit {
        "GiB/s" => Some((
            ThroughputKind::Bytes,
            None,
            val * (1024.0 * 1024.0 * 1024.0) * seconds,
        )),
        "MiB/s" => Some((
            ThroughputKind::Bytes,
            None,
            val * (1024.0 * 1024.0) * seconds,
        )),
        "GB/s" => Some((ThroughputKind::Bytes, None, val * 1e9 * seconds)),
        "MB/s" => Some((ThroughputKind::Bytes, None, val * 1e6 * seconds)),
        _ => {
            let prefix = unit.strip_suffix("/s")?;
            if prefix.is_empty() {
                return None;
            }
            let (scale, base) = if let Some(rest) = prefix.strip_prefix('G') {
                if rest.is_empty() {
                    (1.0, prefix)
                } else {
                    (1e9, rest)
                }
            } else if let Some(rest) = prefix.strip_prefix('M') {
                if rest.is_empty() {
                    (1.0, prefix)
                } else {
                    (1e6, rest)
                }
            } else if let Some(rest) = prefix.strip_prefix('K') {
                if rest.is_empty() {
                    (1.0, prefix)
                } else {
                    (1e3, rest)
                }
            } else {
                (1.0, prefix)
            };
            let custom_unit = (base != "ops").then(|| base.to_string());
            Some((ThroughputKind::Elements, custom_unit, val * scale * seconds))
        }
    }
}

fn resolve_group_throughput(
    samples: &[(ThroughputKind, Option<String>, f64)],
    bench_count: usize,
) -> (Option<Throughput>, Option<String>) {
    if samples.is_empty() || samples.len() != bench_count {
        return (None, None);
    }
    let (kind, ref unit, _) = samples[0];
    if !samples.iter().all(|(k, u, _)| *k == kind && u == unit) {
        return (None, None);
    }
    let mut counts: Vec<f64> = samples.iter().map(|(_, _, c)| *c).collect();
    counts.sort_by(|a, b| a.total_cmp(b));
    let median = counts[counts.len() / 2];
    if !median.is_finite() || median < 1.0 {
        return (None, None);
    }
    // Only attach group-level throughput if all rows share the same work size (within 5%).
    let min_c = counts[0];
    let max_c = counts[counts.len() - 1];
    if max_c > min_c * 1.05 {
        return (None, None);
    }
    let count = median.round() as u64;
    let tp = match kind {
        ThroughputKind::Bytes => Throughput::Bytes(count),
        ThroughputKind::Elements => Throughput::Elements(count),
    };
    (Some(tp), unit.clone())
}

/// Minimal RFC 4180 CSV parser handling quoted fields, escaped `""`, and CRLF/LF.
fn parse_csv_records(input: &str) -> io::Result<Vec<Vec<String>>> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if at_field_start => {
                    in_quotes = true;
                    at_field_start = false;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                    at_field_start = true;
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                    at_field_start = true;
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                    at_field_start = true;
                }
                _ => {
                    field.push(ch);
                    at_field_start = false;
                }
            }
        }
    }

    if in_quotes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unterminated quoted field in CSV",
        ));
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }

    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::Throughput;

    #[test]
    fn round_trips_to_csv_and_generates_charts() {
        let mut s1 = Summary::from_slice(&[10_000_000.0, 10_200_000.0, 9_900_000.0]);
        s1.n = 30;
        let mut s2 = Summary::from_slice(&[25_000_000.0, 25_500_000.0, 24_800_000.0]);
        s2.n = 30;

        let suite = SuiteResult {
            comparisons: vec![ComparisonResult {
                group_name: "p3-photo".into(),
                benchmarks: vec![
                    BenchmarkResult {
                        name: "fast, \"quoted\"".into(),
                        summary: s1,
                        ..Default::default()
                    },
                    BenchmarkResult {
                        name: "slow".into(),
                        summary: s2,
                        ..Default::default()
                    },
                ],
                completed_rounds: 30,
                throughput: Some(Throughput::Elements(8_294_400)),
                throughput_unit: Some("px".into()),
                ..Default::default()
            }],
            ..Default::default()
        };

        let csv = suite.to_csv();
        let parsed = SuiteResult::from_csv(&csv).unwrap();
        assert_eq!(parsed.comparisons.len(), 1);
        assert_eq!(parsed.comparisons[0].group_name, "p3-photo");
        assert_eq!(parsed.comparisons[0].benchmarks.len(), 2);
        assert_eq!(parsed.comparisons[0].benchmarks[0].name, "fast, \"quoted\"");
        assert!((parsed.comparisons[0].benchmarks[0].summary.mean - 10_033_333.33).abs() < 1.0);
        assert!(parsed.comparisons[0].throughput.is_some());
        assert_eq!(parsed.comparisons[0].throughput_unit.as_deref(), Some("px"));
        assert!(!parsed.confirmation_issues().is_empty());
    }

    #[test]
    fn parses_snapshot_csv_with_comments() {
        let csv = "\
# zenbench-snapshot-v1 evidence_sha256=abc
# usage={\"read\":[\"zenbench\",\"read\",\"x\"]}
# context={}
group,benchmark,mean_ns,mad_ns,n,scope,unreliable,mode,baseline,change_pct,lo_pct,hi_pct,verdict
sort,std,1200.5,15.2,30,within_process,false,iterate,,,,,unconfirmed
sort,radix,650.0,8.1,30,within_process,false,iterate,,,,,unconfirmed
";
        let parsed = SuiteResult::from_csv(csv).unwrap();
        assert_eq!(parsed.comparisons.len(), 1);
        assert_eq!(parsed.comparisons[0].group_name, "sort");
        assert_eq!(parsed.comparisons[0].benchmarks[0].name, "std");
        assert!((parsed.comparisons[0].benchmarks[1].summary.mean - 650.0).abs() < 1e-6);
        assert!((parsed.comparisons[0].benchmarks[1].summary.mad - 8.1).abs() < 1e-6);
    }

    #[test]
    fn parses_compact_shootout_csv_with_crlf_and_megapixels() {
        let csv = "revision,case,engine,mean_ns,mad_ns,rounds,megapixels_s\r\n\
                   783e9d8e,p3-photo-rgb8,Rust lcms (default),11400000.0,200000.0,15,726.00\r\n\
                   783e9d8e,p3-photo-rgb8,C Little CMS 2.20,55600000.0,400000.0,15,149.00\r\n";
        let parsed = SuiteResult::from_csv(csv).unwrap();
        assert_eq!(parsed.comparisons.len(), 1);
        let comp = &parsed.comparisons[0];
        assert_eq!(comp.group_name, "p3-photo-rgb8");
        assert_eq!(comp.benchmarks.len(), 2);
        assert_eq!(comp.completed_rounds, 15);
        assert_eq!(comp.throughput_unit.as_deref(), Some("px"));
        match &comp.throughput {
            Some(Throughput::Elements(px)) => assert!((*px as i64 - 8_294_400).abs() < 40_000),
            other => panic!("expected pixel throughput, got {other:?}"),
        }
    }

    #[test]
    fn rejects_missing_columns_and_empty_inputs() {
        assert!(SuiteResult::from_csv("").is_err());
        assert!(SuiteResult::from_csv("group,benchmark\ng,b\n").is_err());
        assert!(SuiteResult::from_csv("group,mean_ns\ng,100\n").is_err());
        assert!(SuiteResult::from_csv("group,benchmark,mean_ns\ng,b,-5\n").is_err());
    }
}
