use super::super::supervisor::Lifecycle;
use super::*;
use zenbench::platform::SystemState;
fn quiet() -> SystemState {
    SystemState {
        cpu_load: 0.01,
        available_ram_bytes: 8 << 30,
        total_ram_bytes: 16 << 30,
        cpu_temp_c: Some(50.0),
        heavy_process_count: 0,
    }
}
fn at(start: Instant, ms: u64) -> Instant {
    start + Duration::from_millis(ms)
}
fn lived(start: Instant, alive_ms: u64, exit_ms: u64) -> Lifecycle {
    Lifecycle {
        last_alive: Some(at(start, alive_ms)),
        exit_observed: Some(at(start, exit_ms)),
    }
}
// A sampled window as the observer records it.
fn window(state: SystemState, phase: &str) -> Value {
    let mut value = observation_value(&state, Duration::from_millis(5), phase);
    if phase == "start_transition" {
        value["used_for_admission"] = json!(false);
    }
    value
}
fn analyzed(sampled: &[Value]) -> Packet {
    let mut p = packet();
    for invocation in &mut p.invocations {
        invocation.observations = std::iter::once(window(quiet(), "boundary"))
            .chain(sampled.iter().cloned())
            .chain(std::iter::once(window(quiet(), "boundary")))
            .collect();
    }
    p.summaries = summarize(&p);
    p
}
fn resource_issue(p: &Packet) -> bool {
    p.summaries[0]["validity_issues"]
        .as_array()
        .unwrap()
        .contains(&json!("missing, stale or unclean resource observations"))
}
#[test]
fn an_exit_during_a_counter_window_is_retained_as_a_transition() {
    let start = Instant::now();
    let foreign = json!({"phase":"during","cpu_load":0.3,"heavy_process_count":1,"clean":false,"ownership_independent_clean":false,"used_for_admission":true,"policy":"whole-host-strict-v1"});
    let terminal = json!({"phase":"during","cpu_load":0.16,"heavy_process_count":0,"clean":false,"ownership_independent_clean":true,"used_for_admission":true,"policy":"whole-host-strict-v1"});
    let samples = finish_resource_observations(
        vec![(start, foreign.clone()), (at(start, 20), terminal.clone())],
        lived(start, 10, 15),
        start,
    );
    assert_eq!(samples.len(), 2);
    // A real foreign observation before the exit observation stays
    // unchanged and still rejects admission.
    let mut expected_foreign = foreign;
    expected_foreign["sample_completed_after_start_ns"] = json!("0");
    expected_foreign["leader_last_alive_after_start_ns"] = json!("10000000");
    expected_foreign["leader_exit_observed_after_start_ns"] = json!("15000000");
    assert_eq!(samples[0], expected_foreign);
    // The window completing after the exit observation may contain the
    // reaped leader's unassignable CPU. Preserve its counters, without
    // misclassifying them as foreign work.
    assert_eq!(samples[1]["phase"], "exit_transition");
    assert_eq!(samples[1]["used_for_admission"], false);
    assert_eq!(samples[1]["admission_waiver"], "cpu_load_magnitude");
    assert_eq!(samples[1]["cpu_load"], terminal["cpu_load"]);
    assert_eq!(samples[1]["clean"], false);
}
#[test]
fn transitions_never_waive_global_resource_failures_or_unknowns() {
    let start = Instant::now();
    for lifecycle in [Lifecycle::default(), lived(start, 10, 15)] {
        for phase in ["during", "start_transition", "exit_transition"] {
            for global in [Some(false), None] {
                let mut sample =
                    json!({"phase":phase,"cpu_load":0.16,"clean":false,"used_for_admission":true});
                if let Some(global) = global {
                    sample["ownership_independent_clean"] = json!(global);
                }
                let result =
                    finish_resource_observations(vec![(at(start, 20), sample)], lifecycle, start);
                assert_eq!(result[0]["used_for_admission"], true);
                assert_eq!(result[0]["clean"], false);
                assert_eq!(result[0]["admission_waiver"], Value::Null);
            }
        }
    }
}
#[test]
fn no_proved_live_window_cannot_authorize_confirmation() {
    let start = Instant::now();
    let samples = vec![
        (
            start,
            json!({"phase":"start_transition","ownership_independent_clean":true,"clean":true,"used_for_admission":false,"policy":"whole-host-strict-v1"}),
        ),
        (
            at(start, 5),
            json!({"phase":"during","ownership_independent_clean":true,"clean":true,"used_for_admission":true,"policy":"whole-host-strict-v1"}),
        ),
        (
            at(start, 20),
            json!({"phase":"exit_transition","ownership_independent_clean":true,"clean":true,"used_for_admission":false,"policy":"whole-host-strict-v1"}),
        ),
    ];
    // Control: the same clean windows with an owned lifecycle are admissible.
    let p = analyzed(&finish_resource_observations(
        samples.clone(),
        lived(start, 10, 15),
        start,
    ));
    assert_eq!(exit_code(&p), 0);
    for lifecycle in [
        Lifecycle::default(),
        Lifecycle {
            last_alive: Some(at(start, 10)),
            exit_observed: None,
        },
        Lifecycle {
            last_alive: None,
            exit_observed: Some(at(start, 15)),
        },
        lived(start, 15, 15),
    ] {
        let mut p = packet();
        for invocation in &mut p.invocations {
            invocation.observations =
                finish_resource_observations(samples.clone(), lifecycle, start);
            assert_eq!(
                invocation.observations.last().unwrap()["phase"],
                "lifecycle_unobserved"
            );
        }
        assert_eq!(analyze(&mut p), 2);
        assert_eq!(p.summaries[0]["verdict"], "invalid");
        assert!(resource_issue(&p));
    }
}
#[test]
fn a_live_window_after_the_last_probe_stays_subject_to_admission() {
    // Alive at 100 ms, a foreign-load window completes at 110 ms, the leader
    // exits at 120 ms and the owned probe observes it at 125 ms.
    let start = Instant::now();
    let busy = SystemState {
        cpu_load: 0.3,
        ..quiet()
    };
    let classify = |at_110: Value| {
        finish_resource_observations(
            vec![
                (start, window(quiet(), "start_transition")),
                (at(start, 50), window(quiet(), "during")),
                (at(start, 110), at_110),
                (at(start, 130), window(busy.clone(), "during")),
            ],
            lived(start, 100, 125),
            start,
        )
    };
    let classified = classify(window(busy.clone(), "during"));
    assert_eq!(classified.len(), 4);
    assert_eq!(classified[2]["phase"], "during");
    assert_eq!(classified[2]["used_for_admission"], true);
    assert_eq!(classified[2]["clean"], false);
    assert_eq!(classified[2]["cpu_load"], 0.3);
    assert_eq!(classified[3]["phase"], "exit_transition");
    assert_eq!(classified[3]["used_for_admission"], false);
    let p = analyzed(&classified);
    assert_eq!(exit_code(&p), 2);
    assert_eq!(p.summaries[0]["verdict"], "invalid");
    assert!(resource_issue(&p));
    // Control: the same schedule with a quiet 110 ms window is admissible.
    let p = analyzed(&classify(window(quiet(), "during")));
    assert_eq!(exit_code(&p), 0);
    assert!(!resource_issue(&p));
}
#[test]
fn only_windows_completing_at_or_after_the_exit_observation_are_terminal() {
    let start = Instant::now();
    let exit = at(start, 125);
    let busy = window(
        SystemState {
            cpu_load: 0.3,
            ..quiet()
        },
        "during",
    );
    let classified = finish_resource_observations(
        vec![
            (exit - Duration::from_nanos(1), busy.clone()),
            (exit, busy.clone()),
        ],
        lived(start, 100, 125),
        start,
    );
    assert_eq!(classified[0]["phase"], "during");
    assert_eq!(classified[0]["used_for_admission"], true);
    assert_eq!(classified[0]["clean"], false);
    assert_eq!(classified[1]["phase"], "exit_transition");
    assert_eq!(classified[1]["used_for_admission"], false);
    assert_eq!(
        classified[1]["leader_exit_observed_after_start_ns"],
        "125000000"
    );
}
#[test]
fn a_missing_exit_observation_never_relabels_or_admits() {
    let start = Instant::now();
    let busy = SystemState {
        cpu_load: 0.3,
        ..quiet()
    };
    let lifecycle = Lifecycle {
        last_alive: Some(at(start, 100)),
        exit_observed: None,
    };
    let classified = finish_resource_observations(
        vec![
            (at(start, 50), window(quiet(), "during")),
            (at(start, 900), window(busy, "during")),
        ],
        lifecycle,
        start,
    );
    assert_eq!(classified[1]["phase"], "during");
    assert_eq!(classified[1]["used_for_admission"], true);
    assert_eq!(classified[1]["clean"], false);
    assert_eq!(
        classified[1]["leader_exit_observed_after_start_ns"],
        Value::Null
    );
    assert_eq!(classified[2]["phase"], "lifecycle_unobserved");
    // All-clean windows without an owned exit observation are still refused.
    let p = analyzed(&finish_resource_observations(
        vec![(at(start, 50), window(quiet(), "during"))],
        lifecycle,
        start,
    ));
    assert_eq!(exit_code(&p), 2);
    assert!(resource_issue(&p));
}
#[test]
fn foreign_heavy_processes_invalidate_start_and_exit_windows() {
    let start = Instant::now();
    let heavy = SystemState {
        heavy_process_count: 1,
        ..quiet()
    };
    // Unassignable worker CPU raises only the whole-host magnitude.
    let start_cpu = SystemState {
        cpu_load: 0.2,
        ..quiet()
    };
    let exit_cpu = SystemState {
        cpu_load: 0.3,
        ..quiet()
    };
    let classify = |first: SystemState, last: SystemState| {
        finish_resource_observations(
            vec![
                (start, window(first, "start_transition")),
                (at(start, 50), window(quiet(), "during")),
                (at(start, 130), window(last, "during")),
            ],
            lived(start, 100, 125),
            start,
        )
    };
    // Control: transitions carrying only unassignable CPU are admissible.
    let control = classify(start_cpu.clone(), exit_cpu.clone());
    for transition in [&control[0], &control[2]] {
        assert_eq!(transition["used_for_admission"], false);
        assert_eq!(transition["admission_waiver"], "cpu_load_magnitude");
    }
    assert_eq!(exit_code(&analyzed(&control)), 0);
    for (phase, first, last) in [
        (
            "start_transition",
            SystemState {
                heavy_process_count: 1,
                ..start_cpu.clone()
            },
            exit_cpu.clone(),
        ),
        (
            "exit_transition",
            start_cpu.clone(),
            SystemState {
                heavy_process_count: 1,
                ..exit_cpu.clone()
            },
        ),
        ("exit_transition", quiet(), heavy.clone()),
    ] {
        let classified = classify(first, last);
        let transition = classified.iter().find(|o| o["phase"] == phase).unwrap();
        assert_eq!(transition["heavy_process_count"], 1);
        assert_eq!(transition["used_for_admission"], true);
        assert_eq!(transition["clean"], false);
        assert_eq!(transition["admission_waiver"], Value::Null);
        let p = analyzed(&classified);
        assert_eq!(exit_code(&p), 2);
        assert_eq!(p.summaries[0]["verdict"], "invalid");
        assert!(resource_issue(&p));
    }
}
#[test]
fn admission_checks_each_ownership_independent_resource() {
    let config = zenbench::GateConfig::strict();
    let ok = Duration::from_millis(5);
    let both = Admission {
        cpu_load_within_limit: true,
        ownership_independent: true,
    };
    assert_eq!(admission(&quiet(), ok), both);
    // Existing inclusive limits and unknown-temperature policy are unchanged.
    let edge = SystemState {
        cpu_load: config.max_cpu_load,
        available_ram_bytes: config.min_available_ram_bytes,
        cpu_temp_c: config.max_cpu_temp_c,
        heavy_process_count: config.max_heavy_processes,
        ..quiet()
    };
    assert_eq!(admission(&edge, Duration::from_secs(2)), both);
    let unknown_temperature = SystemState {
        cpu_temp_c: None,
        ..quiet()
    };
    assert_eq!(admission(&unknown_temperature, ok), both);
    let hot = config.max_cpu_temp_c.unwrap() + 0.1;
    for (name, state, duration) in [
        (
            "low RAM",
            SystemState {
                available_ram_bytes: config.min_available_ram_bytes - 1,
                ..quiet()
            },
            ok,
        ),
        (
            "stale",
            quiet(),
            Duration::from_secs(2) + Duration::from_nanos(1),
        ),
        (
            "over temperature",
            SystemState {
                cpu_temp_c: Some(hot),
                ..quiet()
            },
            ok,
        ),
        (
            "non-finite temperature",
            SystemState {
                cpu_temp_c: Some(f64::NAN),
                ..quiet()
            },
            ok,
        ),
        (
            "non-finite CPU",
            SystemState {
                cpu_load: f64::NAN,
                ..quiet()
            },
            ok,
        ),
        (
            "negative infinite CPU",
            SystemState {
                cpu_load: f64::NEG_INFINITY,
                ..quiet()
            },
            ok,
        ),
        (
            "foreign heavy process",
            SystemState {
                heavy_process_count: config.max_heavy_processes + 1,
                ..quiet()
            },
            ok,
        ),
    ] {
        assert!(!admission(&state, duration).ownership_independent, "{name}");
        let value = observation_value(&state, duration, "during");
        assert_eq!(value["ownership_independent_clean"], false, "{name}");
        assert_eq!(value["clean"], false, "{name}");
        assert_eq!(value["used_for_admission"], true, "{name}");
        assert_eq!(
            value["heavy_process_count"], state.heavy_process_count,
            "{name}"
        );
        assert_eq!(
            value["available_ram_bytes"], state.available_ram_bytes,
            "{name}"
        );
    }
    // Only the whole-host CPU magnitude depends on assigning worker CPU.
    let busy = SystemState {
        cpu_load: config.max_cpu_load + 0.01,
        ..quiet()
    };
    assert_eq!(
        admission(&busy, ok),
        Admission {
            cpu_load_within_limit: false,
            ownership_independent: true,
        }
    );
    let value = observation_value(&busy, ok, "during");
    assert_eq!(value["clean"], false);
    assert_eq!(value["ownership_independent_clean"], true);
    let value = observation_value(&quiet(), ok, "during");
    assert_eq!(value["clean"], true);
    assert_eq!(value["ownership_independent_clean"], true);
    assert_eq!(value["policy"], "whole-host-strict-v1");
}
#[test]
fn a_live_snapshot_reports_its_own_admission() {
    let monitor = zenbench::platform::SystemMonitor::new();
    let value = observe(&monitor, &[std::process::id()], "boundary");
    let state = SystemState {
        cpu_load: value["cpu_load"].as_f64().unwrap_or(f64::NAN),
        available_ram_bytes: value["available_ram_bytes"].as_u64().unwrap(),
        total_ram_bytes: 0,
        cpu_temp_c: value["cpu_temp_c"].as_f64(),
        heavy_process_count: value["heavy_process_count"].as_u64().unwrap() as usize,
    };
    let duration = Duration::from_nanos(value["sample_duration_ns"].as_u64().unwrap());
    // A fresh monitor waits for the minimum CPU sampling interval.
    assert!(
        duration >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL / 2,
        "{value}"
    );
    let expected = admission(&state, duration);
    assert_eq!(
        value["ownership_independent_clean"],
        expected.ownership_independent
    );
    assert_eq!(
        value["clean"],
        expected.cpu_load_within_limit && expected.ownership_independent
    );
    assert_eq!(value["phase"], "boundary");
}

#[test]
fn scoped_counters_do_not_waive_cpu_load_at_leader_exit() {
    let start = Instant::now();
    let alive = start + Duration::from_secs(1);
    let exit = alive + Duration::from_millis(5);
    let sample = json!({"phase":"during","cpu_accounting":accounting::METHOD,
        "owned_cpu_lower_bound_usec":10, "used_for_admission":true,
        "ownership_independent_clean":true,"clean":false});
    let rows = finish_resource_observations(
        vec![(exit, sample)],
        crate::support::supervisor::Lifecycle {
            last_alive: Some(alive),
            exit_observed: Some(exit),
        },
        start,
    );
    assert_eq!(rows[0]["phase"], "scoped_exit");
    assert_eq!(rows[0]["used_for_admission"], true);
    assert_eq!(rows[0]["clean"], false);
    assert!(rows[0]["admission_waiver"].is_null());
}
fn packet() -> Packet {
    let arm = |id| json!({"id":id,"program":"fixture","revision":"oracle"});
    let plan: Plan=serde_json::from_value(json!({"schema":1,"baseline":arm("base"),"candidates":[arm("edit")],
        "cases":[{"id":"one"}],"metric":{"extract":{"kind":"prefix","prefix":"TIME "},"unit":"ns","expected":2,"resolution":0.001},
        "check":{"kind":"files","paths":["result.bin"]},"warmup":"fixture","blocks":5,
        "confirmation":{"margin_pct":1.0,"control_margin_pct":1.0,"family_confidence":0.95,"scope":"oracle"}})).unwrap();
    plan.validate().unwrap();
    let mut packet = Packet {
        kind: "zenbench_pair".into(),
        mode: "confirm".into(),
        schema: 1,
        fingerprint: String::new(),
        plan,
        identities: Value::Null,
        context: Value::Null,
        seed: 1,
        schedule: schedule(1, 5, 3, 1),
        invocations: Vec::new(),
        summaries: Vec::new(),
        decision: Value::Null,
        complete: true,
        placement: json!({"status":"enforced_uniform"}),
        elapsed_seconds: 0.0,
        resume_from: None,
        commands: Value::Null,
    };
    for block in 0..5 {
        for (order, arm) in packet.schedule[0][block].iter().copied().enumerate() {
            packet.invocations.push(Invocation {
                case: 0,
                block,
                arm,
                order,
                output: PathBuf::new(),
                status: "completed".into(),
                error: None,
                values_ns: if arm == 1 {
                    vec![80.0, 100.0]
                } else {
                    vec![90.0, 110.0]
                },
                wall_seconds: 0.0,
                exit_code: Some(0),
                process_id: Some(1),
                continuation_safe: true,
                observations: vec![
                    json!({"phase":"boundary","clean":true,"used_for_admission":true,"policy":"whole-host-strict-v1"}),
                    json!({"phase":"during","clean":true,"used_for_admission":true,"policy":"whole-host-strict-v1"}),
                    json!({"phase":"boundary","clean":true,"used_for_admission":true,"policy":"whole-host-strict-v1"}),
                ],
                artifacts: BTreeMap::new(),
                correctness: Some(json!("same")),
                priority: Value::Null,
            });
        }
    }
    packet
}
fn analyze(p: &mut Packet) -> i32 {
    p.summaries = summarize(p);
    exit_code(p)
}
#[test]
fn resource_summary_counts_only_windows_that_can_reject() {
    let mut p = packet();
    p.context = json!({"resource_accounting":accounting::METHOD});
    p.invocations[0].observations = vec![
        json!({"phase":"during","policy":"whole-host-strict-v1","used_for_admission":true,
            "clean":false,"cpu_load":0.1,"heavy_process_count":1}),
        json!({"phase":"exit_transition","policy":"whole-host-strict-v1","used_for_admission":false,
            "clean":false,"cpu_load":0.3,"heavy_process_count":0}),
        json!({"phase":"scoped_exit","policy":"whole-host-strict-v1","used_for_admission":true,
            "clean":false,"cpu_load":null,"heavy_process_count":0}),
    ];
    let summary = resource_admission_summary(&p);
    assert_eq!(summary["cpu_accounting"], accounting::METHOD);
    assert_eq!(summary["checked_windows"], 44);
    assert_eq!(summary["rejected_windows"], 2);
    assert_eq!(summary["cpu_above_limit_windows"], 1);
    assert_eq!(summary["heavy_process_windows"], 1);
    assert_eq!(summary["cpu_unavailable_windows"], 1);
}
#[test]
fn case_fit_keeps_strata_and_excludes_failed_coordinates() {
    let mut p = packet();
    let original = p.invocations.clone();
    for (index, (bytes, codec)) in [(2, "a"), (4, "a"), (8, "a"), (2, "b"), (4, "b")]
        .into_iter()
        .enumerate()
    {
        let case = serde_json::from_value(json!({
            "id":index.to_string(),"fields":{"size":bytes.to_string(),"codec":codec}
        }))
        .unwrap();
        if index == 0 {
            p.plan.cases[index] = case;
            p.invocations.clear();
        } else {
            p.plan.cases.push(case);
        }
        for mut row in original.clone() {
            row.case = index;
            let offset = if codec == "a" { 10.0 } else { 20.0 };
            row.values_ns = vec![offset + f64::from(bytes) * 3.0; 2];
            if index == 2 && row.arm == 1 {
                row.status = "failed".into();
            }
            p.invocations.push(row);
        }
    }
    let value = fit::analyze(&p, "size", "bytes", &[]).unwrap();
    let fits = value["fits"].as_array().unwrap();
    assert_eq!(fits.len(), 4);
    assert_eq!(value["excluded_cases"][0]["case"], "2");
    assert!(
        fits.iter()
            .all(|fit| (fit["slope_ns_per_axis_unit"].as_f64().unwrap() - 3.0).abs() < 1e-12)
    );
    assert!((fits[0]["intercept_ns"].as_f64().unwrap() - 10.0).abs() < 1e-12);
    assert!((fits[2]["intercept_ns"].as_f64().unwrap() - 20.0).abs() < 1e-12);
    assert!(fit::analyze(&p, "missing", "bytes", &[]).is_err());
    p.plan.cases[1].fields.insert("size".into(), "NaN".into());
    assert!(fit::analyze(&p, "size", "bytes", &[]).is_err());
    p.plan.cases[1].fields.insert("size".into(), "2.0".into());
    assert!(
        fit::analyze(&p, "size", "bytes", &[])
            .unwrap_err()
            .contains("duplicate")
    );
}
#[test]
fn fixed_block_decisions_and_indivisible_repetitions() {
    let mut p = packet();
    assert_eq!(analyze(&mut p), 0);
    assert_eq!(p.summaries[0]["verdict"], "improvement");
    assert_eq!(p.summaries[0]["interval"]["blocks"], 5);
    assert_eq!(p.summaries[0]["interval"]["comparisons_in_family"], 2);
    for i in &mut p.invocations {
        if i.arm == 1 {
            i.values_ns = vec![110.0, 130.0];
        }
    }
    assert_eq!(analyze(&mut p), 1);
    assert_eq!(p.summaries[0]["verdict"], "regression");
    for i in &mut p.invocations {
        if i.arm == 1 {
            i.values_ns = vec![90.0, 110.0];
        }
    }
    assert_eq!(analyze(&mut p), 0);
    assert_eq!(p.summaries[0]["verdict"], "equivalent");
}
#[test]
fn incomplete_confirmation_contracts_are_refused_before_execution() {
    for (pointer, value) in [
        ("/blocks", json!(4)),
        ("/aa", json!(false)),
        ("/metric/resolution", json!(0)),
        ("/confirmation/control_margin_pct", json!(0)),
        ("/confirmation/scope", json!("")),
        ("/confirmation/accept", json!("p_value")),
        ("/confirmation/family_confidence", json!(1)),
        ("/check", json!({"kind":"unchecked","reason":"exploration"})),
    ] {
        let mut value_plan = serde_json::to_value(packet().plan).unwrap();
        *value_plan.pointer_mut(pointer).unwrap() = value;
        let plan: Plan = serde_json::from_value(value_plan).unwrap();
        assert!(plan.validate().is_err(), "accepted invalid field {pointer}");
    }
}
#[test]
fn declared_acceptance_rule_is_not_replaced_by_significance() {
    let mut p = packet();
    p.plan.confirmation.as_mut().unwrap().accept = "equivalence".into();
    assert_eq!(analyze(&mut p), 2); // An improvement does not establish equivalence.
    p.plan.confirmation.as_mut().unwrap().accept = "improvement".into();
    assert_eq!(analyze(&mut p), 0);
    for i in &mut p.invocations {
        if i.arm == 1 {
            i.values_ns = vec![90.0, 110.0];
        }
    }
    assert_eq!(analyze(&mut p), 2); // Equivalence does not establish improvement.
}
#[test]
fn failed_control_noise_and_missing_data_cannot_accept() {
    let mut p = packet();
    for i in &mut p.invocations {
        if i.arm == 2 {
            i.values_ns = vec![95.0, 115.0];
        }
    }
    assert_eq!(analyze(&mut p), 2);
    assert_eq!(p.summaries[0]["verdict"], "inconclusive");
    let mut p = packet();
    p.invocations[0].observations[1]["clean"] = json!(false);
    assert_eq!(analyze(&mut p), 2);
    assert_eq!(p.summaries[0]["verdict"], "invalid");
    let mut p = packet();
    p.invocations.pop();
    p.complete = false;
    assert_eq!(analyze(&mut p), 2);
    assert_eq!(p.summaries[0]["complete_blocks"], 4);
    let mut p = packet();
    p.invocations[0].status = "failed".into();
    assert_eq!(analyze(&mut p), 2);
    assert_eq!(p.summaries[0]["complete_blocks"], 4);
    let mut p = packet();
    p.placement["status"] = json!("unrestricted");
    assert_eq!(analyze(&mut p), 2);
}
#[test]
fn resolution_and_all_declared_cells_determine_family() {
    let mut p = packet();
    p.plan.metric.resolution = Some(2.0);
    assert_eq!(analyze(&mut p), 2);
    assert_eq!(p.summaries[0]["control_equivalent"], false);
    let mut p = packet();
    p.plan.cases.push(p.plan.cases[0].clone());
    p.plan.cases[1].id = "missing".into();
    p.complete = false;
    assert_eq!(analyze(&mut p), 2);
    assert_eq!(p.summaries[0]["interval"]["comparisons_in_family"], 4);
    assert_eq!(p.summaries[2]["verdict"], "invalid");
}
