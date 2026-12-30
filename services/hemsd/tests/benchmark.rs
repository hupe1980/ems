//! `hemsd benchmark`, held to figures it did not compute itself.
//!
//! The fixture is two weeks of the SMART-HEMS-Benchmark's California house
//! (`tests/fixtures/benchmark/NOTICE.md`). Most tests replay its first three
//! days, which is enough for every inequality below to be able to fail.

use std::path::PathBuf;

use hemsd::benchmark::{
    Controller, House, ReadOptions, ReplayOptions, Report, Series, Step, read_series, replay, run,
};
use rust_decimal::Decimal;

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/benchmark")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn house() -> House {
    House::from_json(&fixture("scenario.json")).expect("the fixture scenario")
}

fn three_days() -> ReadOptions {
    ReadOptions {
        days: Some(3),
        ..ReadOptions::default()
    }
}

fn series_with(load: &str, pv: &str, prices: &str, options: ReadOptions) -> Series {
    read_series(&house(), load, pv, prices, options).expect("the fixture reads")
}

fn series() -> Series {
    series_with(
        &fixture("load.csv"),
        &fixture("pv.csv"),
        &fixture("prices.csv"),
        three_days(),
    )
}

fn hourly() -> ReplayOptions {
    ReplayOptions {
        replan_slots: 4,
        perfect_foresight: false,
    }
}

fn report(series: &Series, options: ReplayOptions) -> (Report, Vec<(Controller, Vec<Step>)>) {
    run(&house(), series, options, &mut |_, _| {}).expect("the replay runs")
}

fn row(report: &Report, controller: Controller) -> &hemsd::benchmark::Row {
    report
        .rows
        .iter()
        .find(|r| r.controller == controller)
        .unwrap_or_else(|| panic!("no {controller:?} row"))
}

/// Rewrite one column of a CSV, row by row.
fn map_column(csv: &str, column: &str, f: impl Fn(&str) -> String) -> String {
    let mut lines = csv.lines();
    let header = lines.next().unwrap();
    let k = header.split(',').position(|h| h == column).unwrap();
    let mut out = vec![header.to_owned()];
    for line in lines {
        let mut cells: Vec<String> = line.split(',').map(str::to_owned).collect();
        cells[k] = f(&cells[k]);
        out.push(cells.join(","));
    }
    out.join("\n") + "\n"
}

#[test]
fn grid_only_costs_the_load_at_the_import_price_to_the_cent() {
    // An independent sum straight from the files: each quarter hour's load in
    // kW, times a quarter hour, rounded to the Wh, at the half hour's price.
    let load = fixture("load.csv");
    let prices = fixture("prices.csv");
    let price_at: std::collections::BTreeMap<String, Decimal> = prices
        .lines()
        .skip(1)
        .map(|l| {
            let c: Vec<&str> = l.split(',').collect();
            (c[1].to_owned(), c[3].parse().unwrap())
        })
        .collect();
    let mut expected = Decimal::ZERO;
    for line in load.lines().skip(1).take(3 * 96) {
        let c: Vec<&str> = line.split(',').collect();
        let kw: f64 = c[2].parse().unwrap();
        let wh = Decimal::from((kw * 250.0).round() as i64);
        let half_hour = format!(
            "{}{}",
            &c[0][..14],
            if &c[0][14..16] < "30" {
                "00:00"
            } else {
                "30:00"
            }
        );
        expected += wh / Decimal::ONE_THOUSAND * price_at[&half_hour] / Decimal::ONE_HUNDRED;
    }
    let (report, _) = report(&series(), hourly());
    assert_eq!(
        row(&report, Controller::GridOnly).cost,
        expected.round_dp(2)
    );
}

#[test]
fn every_controller_closes_its_energy_balance_in_every_quarter_hour() {
    let s = series();
    let (_, runs) = report(&s, hourly());
    for (controller, steps) in &runs {
        for (i, step) in steps.iter().enumerate() {
            let net = step.import_w - step.export_w;
            let load = s.load_w[i];
            let expected = load - step.pv_w + step.battery_w;
            assert!(
                (net - expected).abs() < 1e-6,
                "{controller:?} slot {i}: grid {net} W, load − PV + battery {expected} W"
            );
            assert!(
                step.pv_w <= s.pv_w[i] + 1e-9,
                "{controller:?} slot {i} invented PV"
            );
        }
    }
}

#[test]
fn ems_beats_self_consumption_on_the_same_battery() {
    let (report, _) = report(&series(), hourly());
    let ems = row(&report, Controller::Ems);
    assert!(
        ems.saving_vs_self_consumption > Decimal::ZERO,
        "a 12-to-71 price spread is worth more than the battery's round-trip loss; ems saved {}",
        ems.saving_vs_self_consumption
    );
}

#[test]
fn the_bound_is_at_least_as_good_as_ems_and_says_it_is_a_bound() {
    let (report, _) = report(
        &series(),
        ReplayOptions {
            perfect_foresight: true,
            ..hourly()
        },
    );
    let causal = row(&report, Controller::Ems).cost;
    let bound = row(&report, Controller::EmsPerfectForesight).cost;
    assert!(
        bound <= causal,
        "the bound cost {bound}, the causal run {causal}"
    );
    let table = report.table();
    assert!(
        table.contains("perfect foresight (bound)") && table.contains("No box can reach it"),
        "{table}"
    );
}

#[test]
fn without_the_flag_there_is_no_bound() {
    let (report, _) = report(&series(), hourly());
    assert!(
        report
            .rows
            .iter()
            .all(|r| r.controller != Controller::EmsPerfectForesight)
    );
    assert!(!report.table().contains("bound"), "{}", report.table());
}

#[test]
fn the_causal_run_does_not_see_the_future() {
    // Poison everything after noon of the second day. Every decision before it
    // must be the same to the bit: if one moved, a plan read a realised value.
    let s = series();
    let cut = 96 + 48;
    let mut poisoned = s.clone();
    for i in cut..poisoned.len() {
        poisoned.load_w[i] *= 3.0;
        poisoned.pv_w[i] = 0.0;
    }
    let ems =
        |series: &Series| replay(&house(), series, Controller::Ems, hourly(), &mut |_| {}).unwrap();
    let (clean, dirty) = (ems(&s), ems(&poisoned));
    assert_eq!(clean[..cut], dirty[..cut]);
    assert_ne!(
        clean[cut..],
        dirty[cut..],
        "the poison should matter after the cut"
    );
}

#[test]
fn the_bound_does_see_the_future() {
    // The same poison moves the bound's decisions before the cut: it plans on
    // the realised series, which is what makes it a bound.
    let s = series();
    let cut = 96 + 48;
    let mut poisoned = s.clone();
    for i in cut..poisoned.len() {
        poisoned.load_w[i] *= 3.0;
        poisoned.pv_w[i] = 0.0;
    }
    let bound = |series: &Series| {
        replay(
            &house(),
            series,
            Controller::EmsPerfectForesight,
            hourly(),
            &mut |_| {},
        )
        .unwrap()
    };
    assert_ne!(bound(&s)[..cut], bound(&poisoned)[..cut]);
}

#[test]
fn kw_and_wh_files_replay_to_the_same_figures() {
    let wh = |csv: &str, column: &str| {
        map_column(csv, column, |v| {
            format!("{}", v.parse::<f64>().unwrap() * 250.0)
        })
    };
    let kw = series();
    let as_wh = series_with(
        &wh(&fixture("load.csv"), "load_watth_value"),
        &wh(&fixture("pv.csv"), "pv_watth_value"),
        &fixture("prices.csv"),
        three_days(),
    );
    assert_eq!(kw.reading.unit, hemsd::benchmark::Unit::Kw);
    assert_eq!(as_wh.reading.unit, hemsd::benchmark::Unit::WhPerQuarterHour);
    let (a, _) = report(&kw, hourly());
    let (b, _) = report(&as_wh, hourly());
    for (x, y) in a.rows.iter().zip(&b.rows) {
        assert_eq!(x.cost, y.cost, "{:?}", x.controller);
        assert!(
            (x.import_kwh - y.import_kwh).abs() < 1e-6,
            "{:?}",
            x.controller
        );
    }
}

#[test]
fn utc_timestamps_and_pacific_ones_replay_to_the_same_figures() {
    // The fixture is Pacific standard time. Rewritten as UTC, the sun has to
    // say UTC and the year has to come out the same.
    let format = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
    let to_utc = |raw: &str| {
        let at = time::PrimitiveDateTime::parse(raw, &format).unwrap() + time::Duration::hours(8);
        at.format(&format).unwrap()
    };
    let shift = |csv: &str| {
        let csv = map_column(csv, "report_time", to_utc);
        if csv.starts_with("datetime,") {
            map_column(&csv, "datetime", to_utc)
        } else {
            csv
        }
    };
    let pacific = series();
    let utc = series_with(
        &shift(&fixture("load.csv")),
        &shift(&fixture("pv.csv")),
        &shift(&fixture("prices.csv")),
        three_days(),
    );
    assert_eq!(pacific.reading.utc_offset_min, -8 * 60);
    assert_eq!(utc.reading.utc_offset_min, 0);
    assert_eq!(
        utc.start, pacific.start,
        "the same instants, written two ways"
    );
    let (a, _) = report(&pacific, hourly());
    let (b, _) = report(&utc, hourly());
    assert_eq!(a.rows, b.rows);
}

#[test]
fn a_stated_offset_the_sun_contradicts_is_refused_unless_trusted() {
    let utc = ReadOptions {
        utc_offset: Some(time::UtcOffset::UTC),
        ..three_days()
    };
    let e = read_series(
        &house(),
        &fixture("load.csv"),
        &fixture("pv.csv"),
        &fixture("prices.csv"),
        utc,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("−08:00") && e.contains("--trust-offset"), "{e}");
    let trusted = ReadOptions {
        trust_offset: true,
        ..utc
    };
    let s = read_series(
        &house(),
        &fixture("load.csv"),
        &fixture("pv.csv"),
        &fixture("prices.csv"),
        trusted,
    )
    .expect("trusted");
    assert_eq!(s.reading.utc_offset_min, 0);
    assert_eq!(s.reading.inferred_offset_min, -8 * 60);
}

#[test]
fn a_missing_quarter_hour_is_refused_with_its_timestamp() {
    let load: String = fixture("load.csv")
        .lines()
        .filter(|l| !l.starts_with("2024-06-02 10:15:00"))
        .map(|l| format!("{l}\n"))
        .collect();
    let e = read_series(
        &house(),
        &load,
        &fixture("pv.csv"),
        &fixture("prices.csv"),
        three_days(),
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("2024-06-02 10:00") && e.contains("2024-06-02 10:15"),
        "{e}"
    );
}

#[test]
fn the_command_writes_a_dispatch_that_reproduces_its_ems_row() {
    let dir = std::env::temp_dir().join(format!("ems-benchmark-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dispatch = dir.join("dispatch.csv");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/benchmark");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_hemsd"))
        .args(["benchmark", "--json", "--days", "3", "--replan", "1h"])
        .arg("--scenario")
        .arg(root.join("scenario.json"))
        .arg("--load")
        .arg(root.join("load.csv"))
        .arg("--pv")
        .arg(root.join("pv.csv"))
        .arg("--prices")
        .arg(root.join("prices.csv"))
        .arg("--dispatch")
        .arg(&dispatch)
        .output()
        .expect("hemsd runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let ems = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["controller"] == "ems")
        .expect("an ems row");
    let csv = std::fs::read_to_string(&dispatch).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let (mut import, mut export) = (0.0, 0.0);
    for line in csv.lines().skip(1) {
        let c: Vec<f64> = line
            .split(',')
            .skip(1)
            .map(|v| v.parse().unwrap())
            .collect();
        import += c[2] / 4.0;
        export += c[3] / 4.0;
    }
    assert!(
        (import - ems["import_kwh"].as_f64().unwrap()).abs() < 0.01,
        "{import}"
    );
    assert!(
        (export - ems["export_kwh"].as_f64().unwrap()).abs() < 0.01,
        "{export}"
    );
    assert_eq!(csv.lines().count(), 1 + 3 * 96);
    assert!(
        csv.lines()
            .nth(1)
            .unwrap()
            .starts_with("2024-06-01 00:00:00,"),
        "{csv:.200}"
    );
}

/// The fixture's two weeks, with a household that does not repeat itself.
fn two_varied_weeks() -> Series {
    let mut whole = series_with(
        &fixture("load.csv"),
        &fixture("pv.csv"),
        &fixture("prices.csv"),
        ReadOptions::default(),
    );
    for (i, w) in whole.load_w.iter_mut().enumerate() {
        *w *= 1.0 + 0.4 * (i as f64 * 0.61).sin() * (i as f64 * 0.013).cos();
    }
    whole
}

#[test]
fn the_household_forecast_is_scored_beside_the_baselines_on_the_same_days() {
    let whole = two_varied_weeks();
    let skill = hemsd::benchmark::skill::score(&whole).expect("two weeks are enough");
    let mut names: Vec<&str> = skill.scores.iter().map(|s| s.model.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["climatology", "ems", "naive-two-day", "naive-week"]);
    assert!(skill.scores.is_sorted_by(|a, b| a.wis_w <= b.wis_w));
    for s in &skill.scores {
        assert!(s.wis_w > 0.0 && (0.0..=1.0).contains(&s.coverage), "{s:?}");
    }

    // Climatology's median by hand: the same quarter hour on every earlier day,
    // without the afternoon before, which is not metered at 14:00.
    let n = whole.load_w.len();
    let mut error = 0.0;
    for i in n - skill.days * 96..n {
        let mut seen: Vec<f64> = (1..=i / 96)
            .filter(|back| *back > 1 || i % 96 < 56)
            .map(|back| whole.load_w[i - back * 96])
            .collect();
        seen.sort_by(f64::total_cmp);
        let median = f64::midpoint(seen[(seen.len() - 1) / 2], seen[seen.len() / 2]);
        error += (whole.load_w[i] - median).abs() / (skill.days * 96) as f64;
    }
    let climatology = skill
        .scores
        .iter()
        .find(|s| s.model == "climatology")
        .unwrap();
    assert!(
        (climatology.mae_w - error).abs() < 1e-6,
        "{error} W by hand over {} days: {skill:#?}",
        skill.days
    );
}

#[test]
fn a_forecast_sees_nothing_metered_after_it_was_issued() {
    // Poison the last day from 14:00 the day before. Only that day's outcome may
    // move, so ems's median, and with it the error, moves by the poison alone.
    let clean = two_varied_weeks();
    let n = clean.load_w.len();
    let mut poisoned = clean.clone();
    for w in &mut poisoned.load_w[n - 96 - 40..n - 96] {
        *w = 50_000.0;
    }
    let ems = |s: &Series| {
        let skill = hemsd::benchmark::skill::score(s).unwrap();
        let ems = skill.scores.into_iter().find(|s| s.model == "ems").unwrap();
        (skill.days, ems.mae_w)
    };
    let ((days, before), (_, after)) = (ems(&clean), ems(&poisoned));
    // The poisoned hours belong to the day before the last and are missed there;
    // the last day's forecast is the same.
    let missed: f64 = (n - 96 - 40..n - 96)
        .map(|i| 50_000.0 - clean.load_w[i])
        .sum::<f64>()
        / (days * 96) as f64;
    assert!(
        (after - before - missed).abs() < 0.05 * missed,
        "{before} W to {after} W, against {missed} W of poison"
    );
}

#[test]
fn a_household_that_repeats_itself_is_named_as_no_test() {
    // As the benchmark ships it, every week of the load is the one before.
    let whole = series_with(
        &fixture("load.csv"),
        &fixture("pv.csv"),
        &fixture("prices.csv"),
        ReadOptions::default(),
    );
    let skill = hemsd::benchmark::skill::score(&whole).expect("two weeks are enough");
    let text = skill.to_string();
    assert!(text.contains("repeats itself"), "{text}");
    let text = hemsd::benchmark::skill::score(&two_varied_weeks())
        .unwrap()
        .to_string();
    assert!(!text.contains("repeats itself"), "{text}");
}

#[test]
fn too_few_days_are_said_and_not_scored() {
    let (report, _) = report(&series(), hourly());
    assert_eq!(report.forecast, None);
    assert!(
        report.table().contains("Household forecast: not scored"),
        "{}",
        report.table()
    );
}

#[test]
fn a_scenario_name_cannot_write_control_codes_to_the_terminal() {
    let mut scenario: serde_json::Value = serde_json::from_str(&fixture("scenario.json")).unwrap();
    scenario["name"] = "house\u{1b}[2J\r\n".into();
    let house = House::from_json(&scenario.to_string()).unwrap();
    assert!(
        !house.name.chars().any(char::is_control),
        "{:?}",
        house.name
    );
    assert!(house.name.starts_with("house"));
}

/// Two months of a home whose evenings differ by day type, as the command reads
/// it.
fn home_csv(gap: bool) -> String {
    let start = time::macros::datetime!(2026-02-02 00:00 +1);
    let mut csv = String::from("time,load_w\n");
    let mut seed = 7_u32;
    for i in 0..60 * 96_i32 {
        let at = start + time::Duration::minutes(15 * i64::from(i));
        let evening = if (72..84).contains(&(i % 96)) {
            900
        } else {
            200
        };
        let weekend = if i / 96 % 7 >= 5 { 500 } else { 0 };
        // Nobody's kettle keeps a timetable: a repeatable scatter.
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let scatter = (seed >> 16) & 511;
        let watts = evening + weekend + scatter;
        let at = at
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        if gap && (2_000..2_010).contains(&i) {
            csv.push_str(&format!("{at},\n"));
        } else {
            csv.push_str(&format!("{at},{watts}\n"));
        }
    }
    csv
}

#[test]
fn metered_homes_are_scored_beside_the_baselines_one_row_each() {
    use hemsd::benchmark::skill;
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let whole = write("whole.csv", &home_csv(false));
    let gappy = write("gappy.csv", &home_csv(true));
    let report = skill::homes(&[&whole, &gappy]).unwrap();
    let names: Vec<_> = report.homes.iter().map(|h| h.home.as_str()).collect();
    assert_eq!(names, ["whole", "gappy"]);
    assert_eq!(report.won, 2, "{report}");
    assert!(report.ratio < 1.0);
    assert!(report.homes.iter().all(|h| h.own_profile));
    assert!(
        report.homes[1].days < report.homes[0].days,
        "a day with a gap"
    );
    assert_eq!(report.chosen.as_ref().unwrap().model, "ems");
    assert!(report.to_string().contains("2 of 2 homes"));

    let refused = |text: &str, why: &str| {
        let error = skill::homes(&[write("bad.csv", text)])
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{error}");
    };
    refused("time,load_w\n", "no rows");
    refused("time,watts\n", "load_w");
    refused("time,load_w\n2026-02-02T00:00:00+01:00,5\n", "too short");
    refused("time,load_w\n2026-02-02 00:00,5\n", "RFC 3339");
    refused("time,load_w\n2026-02-02T00:00:00Z,-5\n", "household load");
    refused(
        "time,load_w\n2026-02-02T00:00:00Z,5\n2026-02-02T00:30:00Z,5\n",
        "next quarter hour",
    );
    assert!(
        skill::homes(&[&whole, &whole]).is_err(),
        "two rows nobody can tell apart"
    );
}

#[test]
fn a_feed_in_limit_holds_for_every_controller_and_costs_the_planner_least() {
    let series = series();
    let open = house();
    let capped = House {
        feed_in_limit_kw: Some(4.0),
        ..house()
    };
    let (_, free) = run(&open, &series, hourly(), &mut |_, _| {}).unwrap();
    let (report, runs) = run(&capped, &series, hourly(), &mut |_, _| {}).unwrap();
    let peak = |steps: &[Step]| steps.iter().map(|s| s.export_w).fold(0.0_f64, f64::max);
    assert!(
        free.iter().any(|(_, s)| peak(s) > 4000.0),
        "the limit never binds"
    );
    for (controller, steps) in &runs {
        assert!(
            peak(steps) <= 4000.0 + 1e-6,
            "{controller:?} fed in {} W",
            peak(steps)
        );
    }
    let cost = |c: Controller| report.rows.iter().find(|r| r.controller == c).unwrap().cost;
    assert!(cost(Controller::Ems) < cost(Controller::SelfConsumption));
}
