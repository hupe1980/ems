//! `check-clock`: only simulated time may be made from the calendar alone.
//!
//! A driver counts the § 14a failsafe on the steady half of `ems_drv::Now`.
//! `Now::simulated` derives that half from the calendar, so one call in the
//! running box would let a corrected clock end the failsafe early.

use std::path::Path;

use anyhow::{Result, bail};

/// Where a calendar moment may stand for both clocks: the simulators.
const SIMULATORS: &[&str] = &[
    "crates/ems-drv/src/testing/",
    "services/hemsd/src/house/",
    "services/hemsd/src/scenario.rs",
];

/// Where a `Now` is put together from its two halves.
const CLOCKS: &[&str] = &[
    "crates/ems-core/src/clock.rs",
    "services/hemsd/src/clock.rs",
];

pub fn check_clock(root: &Path) -> Result<()> {
    let mut problems = Vec::new();
    for path in crate::rust_sources(root)? {
        let name = path.strip_prefix(root)?.to_string_lossy().into_owned();
        let shipped =
            ["crates/", "services/"].iter().any(|d| name.starts_with(d)) && name.contains("/src/");
        if !shipped || CLOCKS.contains(&name.as_str()) {
            continue;
        }
        let simulator = SIMULATORS.iter().any(|s| name.starts_with(s));
        for (line, what) in made_by_hand(&std::fs::read_to_string(&path)?) {
            if !(simulator && what == SIMULATED) {
                problems.push(format!("{name}:{line}: {what}"));
            }
        }
    }
    if problems.is_empty() {
        println!("check-clock: every driver counts on the steady clock");
        return Ok(());
    }
    eprintln!("check-clock: take the time from `hemsd::clock::now` instead:");
    for p in &problems {
        eprintln!("  {p}");
    }
    bail!("{} moment(s) made by hand", problems.len())
}

const SIMULATED: &str = "`Now::simulated` outside a simulator";
const LITERAL: &str = "a `Now` put together outside a clock";

/// Every hand-made moment before the first test module, with its line.
fn made_by_hand(text: &str) -> Vec<(usize, &'static str)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        if line.starts_with("#[cfg(test)]")
            && lines.get(n + 1).is_some_and(|next| next.contains("mod "))
        {
            break;
        }
        let code = line.split("//").next().unwrap_or_default();
        if code.contains("Now::simulated") {
            found.push((n + 1, SIMULATED));
        }
        if let Some((before, _)) = code.split_once("Now {") {
            let word = before.trim_end_matches("ems_drv::").trim_end();
            let declares = ["->", "struct", "impl", "for"]
                .iter()
                .any(|d| word.ends_with(d));
            let longer = before.ends_with(|c: char| c.is_alphanumeric() || c == '_');
            if !declares && !longer {
                found.push((n + 1, LITERAL));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_made_by_hand_is_named() {
        let text = "fn now() -> Now {\n    let a = ems_drv::Now::simulated(wall);\n    ems_drv::Now { wall, steady }\n}\n// Now::simulated\n#[cfg(test)]\nmod tests { const T: Now = Now::simulated(X); }";
        assert_eq!(made_by_hand(text), [(2, SIMULATED), (3, LITERAL)]);
        assert!(made_by_hand("impl Add for Now {\nlet x = NotNow { a };").is_empty());
    }
}
