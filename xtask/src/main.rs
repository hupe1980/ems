//! Workspace guards.
//!
//! Checks that are cheap to run and expensive to skip. Each one exists because
//! the failure it catches is silent: nothing crashes, nothing logs, the system
//! is simply wrong in a way that surfaces months later.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

mod design;
mod guard_inputs;

fn main() -> Result<()> {
    let root = workspace_root()?;
    match std::env::args().nth(1).as_deref() {
        Some("check-citations") => check_citations(&root),
        Some("check-events") => check_events(&root),
        Some("check-manifests") => check_manifests(&root),
        Some("check-wire") => check_wire(&root).map(drop),
        Some("check-vital") => check_vital(&root),
        Some("check-examples") => check_examples(&root),
        Some("check-stats") => check_stats(&root),
        Some("check-notes") => check_notes(&root),
        Some("check-deps") => check_deps(&root),
        Some("check-deps-used") => check_deps_used(&root).map(drop),
        Some("check-actions") => check_actions(&root),
        Some("check-api") => check_api(&root, std::env::args().any(|a| a == "--write")),
        Some("check-design") => design::check_design(&root),
        Some("check-guard-inputs") => guard_inputs::check_guard_inputs(&root),
        Some("check-all") => {
            check_citations(&root)?;
            check_actions(&root)?;
            check_events(&root)?;
            check_manifests(&root)?;
            check_wire(&root)?;
            check_vital(&root)?;
            check_examples(&root)?;
            check_deps(&root)?;
            check_deps_used(&root)?;
            check_notes(&root)?;
            check_api(&root, false)?;
            design::check_design(&root)?;
            guard_inputs::check_guard_inputs(&root)?;
            check_stats(&root)
        }
        Some("help" | "--help" | "-h") | None => {
            print_help();
            Ok(())
        }
        Some(other) => {
            print_help();
            bail!("unknown task: {other}")
        }
    }
}

fn print_help() {
    println!(
        "\
cargo xtask <task>

  check-citations   Resolve regulatory citation prefixes against indexed sources.
  check-events      Check CloudEvents types against the ems-events catalogue.
  check-manifests   Check files required for crate packaging.
  check-wire        Verify public representations of quantities, dates and instants.
  check-vital       Check daemon liveness monitoring for background tasks.
  check-examples    Validate example daemon configurations.
  check-stats       Compare published workspace counts with build inputs.
  check-notes       Check reference labels and links when their sources are present.
  check-deps        Compare documented dependency versions with the manifest.
  check-deps-used   Detect unused dependencies.
  check-actions     Verify workflow action pins.
  check-api         Compare the OpenAPI contract and API guide with the router.
                    Use --write to update both generated copies.
  check-design      Check the stack design copies and that own styles use its tokens.
  check-guard-inputs  Check that the guard reads measurements, never a plan or proposal.
  check-all         all of the above
"
    );
}

fn workspace_root() -> Result<PathBuf> {
    let mut dir = std::env::current_dir()?;
    loop {
        if dir.join("Cargo.toml").exists() && dir.join("crates").exists() {
            return Ok(dir);
        }
        if !dir.pop() {
            bail!("no workspace root above the current directory");
        }
    }
}

/// Collect every `.rs` file under `crates/` and `services/`.
fn rust_sources(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for top in ["crates", "services", "xtask"] {
        collect(&root.join(top), &mut files)?;
    }
    files.sort();
    Ok(files)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

// ── check-api ───────────────────────────────────────────────────────────────

/// Hold the published contract to the code.
///
/// The document and the reference table are generated from the route table and
/// the handlers' own types. Checked in, they are what an integrator reads and
/// what a review sees change — so a response type cannot change without the
/// contract changing in the same commit.
fn check_api(root: &Path, write: bool) -> Result<()> {
    const BEGIN: &str = "<!-- api:begin -->\n";
    const END: &str = "<!-- api:end -->";
    let print = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new(env!("CARGO"))
            .current_dir(root)
            .args(["run", "--quiet", "-p", "hemsd", "--", "openapi"])
            .args(args)
            .output()
            .context("running `hemsd openapi`")?;
        if !out.status.success() {
            bail!(
                "`hemsd openapi` failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        String::from_utf8(out.stdout).context("the contract is UTF-8")
    };
    let (json, table) = (print(&[])?, print(&["--markdown"])?);
    let open = open_bodies(&serde_json::from_str(&json)?);
    if !open.is_empty() {
        bail!(
            "check-api: a misspelt field in these request bodies is dropped without a word, and \
             the caller gets the default instead:\n  {}\n  \
             Put `#[serde(deny_unknown_fields)]` on the type.",
            open.join("\n  ")
        );
    }

    let json_path = root.join("services/hemsd/openapi.json");
    let page_path = root.join("site/content/docs/api.md");
    let page = std::fs::read_to_string(&page_path).context("reading the API page")?;
    let (head, rest) = page
        .split_once(BEGIN)
        .context("the API page has no `<!-- api:begin -->` marker")?;
    let (_, tail) = rest
        .split_once(END)
        .context("the API page has no `<!-- api:end -->` marker")?;
    let page_now = format!("{head}{BEGIN}{table}{END}{tail}");

    if write {
        std::fs::write(&json_path, &json)?;
        std::fs::write(&page_path, &page_now)?;
        println!("check-api: wrote the contract and the API page's table");
        return Ok(());
    }
    let kept = std::fs::read_to_string(&json_path).unwrap_or_default();
    if kept != json || page != page_now {
        bail!(
            "check-api: the box's API changed and the published contract did not.\n  \
             Run `cargo xtask check-api --write`, read the diff, and commit it."
        );
    }
    println!(
        "check-api: {} operations, the contract and the API page agree with the code",
        table.lines().count().saturating_sub(2)
    );
    Ok(())
}

/// The operations whose request body takes a field it does not know.
fn open_bodies(contract: &serde_json::Value) -> Vec<String> {
    // A browser writes this one, and `PushSubscription.toJSON()` may grow.
    const WRITTEN_ELSEWHERE: &str = "#/components/schemas/PushSubscribe";

    fn strict(contract: &serde_json::Value, schema: &serde_json::Value) -> bool {
        if let Some(reference) = schema["$ref"].as_str() {
            return reference == WRITTEN_ELSEWHERE
                || contract
                    .pointer(reference.trim_start_matches('#'))
                    .is_some_and(|named| strict(contract, named));
        }
        if let Some(choices) = schema["oneOf"].as_array() {
            return choices.iter().all(|choice| strict(contract, choice));
        }
        schema["additionalProperties"] == false
    }

    let mut open = Vec::new();
    for (path, operations) in contract["paths"].as_object().into_iter().flatten() {
        for (method, operation) in operations.as_object().into_iter().flatten() {
            let bodies = operation["requestBody"]["content"].as_object();
            if bodies
                .into_iter()
                .flatten()
                .any(|(_, body)| !strict(contract, &body["schema"]))
            {
                open.push(format!("{} {path}", method.to_uppercase()));
            }
        }
    }
    open
}

#[cfg(test)]
mod open_bodies_tests {
    use serde_json::json;

    #[test]
    fn a_body_that_drops_what_it_does_not_know_is_named() {
        let body = |name: &str| {
            json!({ "requestBody": { "content": { "application/json": {
                "schema": { "$ref": format!("#/components/schemas/{name}") }
            } } } })
        };
        let contract = json!({
            "paths": { "/v1/a": { "post": body("Strict"), "put": body("Open"), "get": {} } },
            "components": { "schemas": {
                "Strict": { "additionalProperties": false },
                "Open": { "type": "object" },
            } }
        });
        assert_eq!(super::open_bodies(&contract), ["PUT /v1/a"]);
    }
}

// ── check-actions ───────────────────────────────────────────────────────────

/// Every `uses:` in a workflow names a full 40-hex commit, or a local `./` action.
///
/// The failure it prevents: a tag is a pointer its owner can move. A release
/// workflow that says `actions/checkout@v4` runs whatever `v4` points at on the
/// day it runs, which includes the day somebody else's account is compromised —
/// and the release it builds carries a provenance attestation that would vouch
/// for it. A commit cannot move. The tag stays beside it as a comment, so a
/// reader still sees which release it is.
fn check_actions(root: &Path) -> Result<()> {
    let dir = root.join(".github/workflows");
    if !dir.exists() {
        println!("check-actions: no workflows in this checkout");
        return Ok(());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "yml" || e == "yaml"))
        .collect();
    files.sort();
    let mut pinned = 0usize;
    let mut loose = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file)?;
        for (n, line) in text.lines().enumerate() {
            if let Some(target) = action_reference(line) {
                if action_is_pinned(target) {
                    pinned += 1;
                } else {
                    loose.push(format!(
                        "  {}:{}: `{target}`",
                        file.strip_prefix(root).unwrap_or(file).display(),
                        n + 1
                    ));
                }
            }
        }
    }
    if loose.is_empty() {
        println!(
            "check-actions: {pinned} action references across {} workflows, every one pinned to a commit",
            files.len()
        );
        Ok(())
    } else {
        eprintln!("check-actions: actions referenced by a movable ref rather than a commit SHA:");
        for l in &loose {
            eprintln!("{l}");
        }
        bail!("{} unpinned action reference(s)", loose.len())
    }
}

/// The target of a `uses:` key on this line, without a trailing comment.
fn action_reference(line: &str) -> Option<&str> {
    let trimmed = line.trim_start().trim_start_matches("- ").trim_start();
    let rest = trimmed.strip_prefix("uses:")?;
    let target = rest
        .split('#')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(['"', '\'']);
    (!target.is_empty()).then_some(target)
}

/// Pinned means a local action, a container digest, or `owner/repo@<40 hex>`.
fn action_is_pinned(target: &str) -> bool {
    if target.starts_with("./") || target.starts_with("docker://") && target.contains("@sha256:") {
        return true;
    }
    target.rsplit_once('@').is_some_and(|(_, r)| {
        r.len() == 40
            && r.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

// ── check-citations ─────────────────────────────────────────────────────────

/// Citation prefix, source title and lookup key used by the citation and count checks.
const SOURCES: [(&str, &str, &str); 5] = [
    ("[A1 ", "BK6-22-300 Anlage 1", "bk6-22-300-anlage1"),
    (
        "[MiSpeL A1 ",
        "MiSpeL Anlage 1 (Abgrenzungsoption)",
        "mispel-anlage1-abgrenzungsoption",
    ),
    (
        "[MiSpeL A2 ",
        "MiSpeL Anlage 2 (Pauschaloption)",
        "mispel-anlage2-pauschaloption",
    ),
    (
        "[LPC-",
        "EEBUS Limitation of Power Consumption",
        "LimitationOfPowerConsumption",
    ),
    (
        "[MGCP-",
        "EEBUS Monitoring of Grid Connection Point",
        "MonitoringOfGridConnectionPoint",
    ),
];

/// How many regulatory citations the workspace carries.
fn count_citations(root: &Path) -> Result<usize> {
    let mut citations = 0usize;
    for file in rust_sources(root)? {
        let text = std::fs::read_to_string(&file)?;
        for (prefix, _, _) in &SOURCES {
            citations += text.matches(prefix).count();
        }
    }
    Ok(citations)
}

fn check_citations(root: &Path) -> Result<()> {
    let index = root.join("concepts/REFERENCES.md");
    if !index.exists() {
        println!("check-citations: concepts/REFERENCES.md is absent (it is gitignored); skipping");
        return Ok(());
    }
    let index = std::fs::read_to_string(&index)?;

    let sources = SOURCES;

    let mut used: BTreeSet<&str> = BTreeSet::new();
    let mut citations = 0usize;
    for file in rust_sources(root)? {
        let text = std::fs::read_to_string(&file)?;
        for (prefix, _, _) in &sources {
            let count = text.matches(prefix).count();
            if count > 0 {
                used.insert(prefix);
                citations += count;
            }
        }
    }

    let mut missing = Vec::new();
    for (prefix, document, needle) in &sources {
        if used.contains(prefix) && !index.contains(needle) {
            missing.push(format!(
                "  {prefix}…]  →  {document}  (not indexed in concepts/REFERENCES.md)"
            ));
        }
    }

    if missing.is_empty() {
        println!(
            "check-citations: {citations} citations across {} document families, all indexed",
            used.len()
        );
        Ok(())
    } else {
        eprintln!("check-citations: citations to documents the index does not carry:");
        for m in &missing {
            eprintln!("{m}");
        }
        bail!("{} uncited document(s)", missing.len())
    }
}

// ── check-manifests ─────────────────────────────────────────────────────────

/// Resolve decision, risk and milestone labels when the registers are available.
fn check_notes(root: &Path) -> Result<()> {
    let notes = root.join("concepts");
    let mut known: BTreeSet<String> = BTreeSet::new();
    let mut wrong: Vec<String> = Vec::new();
    let mut registers: Vec<(char, &str)> = Vec::new();

    for (letter, file) in [
        ('D', "DECISIONS.md"),
        ('R', "RISKS.md"),
        ('M', "ROADMAP.md"),
    ] {
        let path = notes.join(file);
        if !path.exists() {
            continue;
        }
        registers.push((letter, file));
        for line in std::fs::read_to_string(&path)?.lines() {
            // The register's own row shape: `| D42 | …`. A label inside a row's
            // prose is a cross-reference, not a definition.
            let Some(rest) = line.strip_prefix("| ") else {
                continue;
            };
            let Some(label) = label_at(rest, letter) else {
                continue;
            };
            if !known.insert(label.clone()) {
                wrong.push(format!("  {file}: {label} is defined twice"));
            }
        }
    }
    // The registers are local and unpublished, so a label in a comment points
    // a reader of the published code at nothing. The reason goes in words.
    for file in rust_sources(root)? {
        let text = std::fs::read_to_string(&file)?;
        let relative = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .display()
            .to_string();
        for (line_no, line) in text.lines().enumerate() {
            let Some(at) = line.find("//") else { continue };
            for label in internal_labels(&line[at..]) {
                wrong.push(format!(
                    "  {relative}:{}: {label} cites an unpublished note; say the reason instead",
                    line_no + 1
                ));
            }
        }
    }
    if registers.is_empty() {
        if wrong.is_empty() {
            println!("check-notes: no comment cites an internal note");
            return Ok(());
        }
        eprintln!("check-notes: comments cite internal notes:");
        for line in &wrong {
            eprintln!("{line}");
        }
        bail!("a comment cites a decision, risk or milestone label");
    }

    let named = stale_names(root, &mut wrong)?;
    let linked = internal_links(root, &mut wrong)?;
    let filed = feedback_files(root, &mut wrong)?;

    if wrong.is_empty() {
        println!(
            "check-notes: no comment cites one of the {} decisions, risks and milestones; \
             {named} names a current-state note gives, {linked} links between notes and {filed} \
             sibling-crate feedback files, all resolving",
            known.len()
        );
        return Ok(());
    }
    eprintln!("check-notes: the notes and the code disagree:");
    for line in &wrong {
        eprintln!("{line}");
    }
    bail!("a label or a name in the architecture notes resolves to nothing")
}

/// Identifiers the **current-state** notes name that the workspace does not
/// define.
///
/// A note that describes what exists is a map, and a map naming a road that was
/// renamed is worse than one that leaves it out.
///
/// The corpus is `crates/` and `services/` — **not** `xtask/`. Including this
/// file would make the guard blind to any name its own doc comments quote.
///
/// **Snake-case only**, and that is the whole of the precision. A field or a
/// function is almost always this workspace's own and is exactly what gets
/// renamed; a `CamelCase` name in these notes is as often a type in an upstream
/// crate or one that is designed and not written. The registers that legitimately
/// name what does *not* exist — the decision log's rejected alternatives, the
/// risks, the roadmap, the market comparison — are skipped wholesale rather than
/// annotated, because naming the unbuilt is their job.
fn stale_names(root: &Path, wrong: &mut Vec<String>) -> Result<usize> {
    /// Named in a current-state note and deliberately not ours.
    const FOREIGN: [(&str, &str); 3] = [
        (
            "dlms_cosem",
            "the DLMS/COSEM protocol family, not a crate here",
        ),
        (
            "max_power_kw",
            "a field of the § 41e dispatch event `flexd` will emit",
        ),
        (
            "g_shared",
            "the shared-limit term in the planner's own notation",
        ),
    ];
    // These five are *about* what does not exist: rejected alternatives, open
    // risks, unbuilt work, other people's products, other people's documents —
    // the primary-source index describes what each file in `reference/` covers
    // in the source's own vocabulary, not in this workspace's.
    const REGISTERS: [&str; 5] = [
        "DECISIONS.md",
        "RISKS.md",
        "ROADMAP.md",
        "MARKET_LANDSCAPE.md",
        "REFERENCES.md",
    ];

    let notes = root.join("concepts");
    if !notes.exists() {
        return Ok(0);
    }
    let mut corpus = String::new();
    for file in rust_sources(root)? {
        if file.starts_with(root.join("xtask")) {
            continue;
        }
        corpus.push_str(&std::fs::read_to_string(&file)?);
    }
    for manifest in ["Cargo.toml", "justfile", "deny.toml"] {
        if let Ok(text) = std::fs::read_to_string(root.join(manifest)) {
            corpus.push_str(&text);
        }
    }

    let mut checked = 0usize;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&notes)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    files.sort();
    for path in files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        if REGISTERS.contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        for identifier in backticked_snake_case(&text) {
            if FOREIGN.iter().any(|(allowed, _)| *allowed == identifier) {
                continue;
            }
            checked += 1;
            if !corpus.contains(&identifier) {
                wrong.push(format!(
                    "  concepts/{name}: `{identifier}` is named as if it exists and the \
                     workspace does not define it"
                ));
            }
        }
    }
    Ok(checked)
}

/// Every `` `snake_case_name` `` in a document: backticked, lower-case, and
/// carrying at least one underscore, with nothing path-like or file-like in it.
///
/// Fenced blocks are removed first. Splitting the whole document on the backtick
/// and taking alternate spans is the obvious reading and it is wrong: a ``` fence
/// is three of them, so one code block inverts the parity and every inline span
/// after it is read as prose.
fn backticked_snake_case(text: &str) -> Vec<String> {
    let mut prose = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced {
            prose.push_str(line);
            prose.push('\n');
        }
    }

    let mut found = Vec::new();
    for span in prose.split('`').skip(1).step_by(2) {
        if span.len() < 3 || span.len() > 60 {
            continue;
        }
        if !span.contains('_') {
            continue;
        }
        if !span
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            continue;
        }
        if span.starts_with('_') || span.ends_with('_') {
            continue;
        }
        found.push(span.to_owned());
    }
    found.sort();
    found.dedup();
    found
}

/// Every relative link from one note to another resolves to a file that is there.
///
/// Cheap, and the moment it earns its keep is a **split**: a note that grows to
/// cover four topics gets divided, and every inbound link that pointed at the
/// half that moved is now wrong. There is no build step over these documents and
/// nothing else would say so.
fn internal_links(root: &Path, wrong: &mut Vec<String>) -> Result<usize> {
    let notes = root.join("concepts");
    if !notes.exists() {
        return Ok(0);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&notes)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    files.sort();

    let mut checked = 0usize;
    for path in &files {
        let from = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        for target in markdown_links(&std::fs::read_to_string(path)?) {
            checked += 1;
            // The anchor is not checked: a heading is prose and renaming one is
            // not the defect this exists for.
            let file = target.split('#').next().unwrap_or_default();
            if file.is_empty() {
                continue;
            }
            if !notes.join(file).exists() {
                wrong.push(format!(
                    "  concepts/{from}: links to {file}, which is not there"
                ));
            }
        }
    }
    Ok(checked)
}

/// Check local feedback cited by current notes. Historical decisions can cite retired files.
fn feedback_files(root: &Path, wrong: &mut Vec<String>) -> Result<usize> {
    const CURRENT: [&str; 2] = ["ROADMAP.md", "RISKS.md"];
    let notes = root.join("concepts");
    let mut checked = 0usize;
    for name in CURRENT {
        let path = notes.join(name);
        if !path.exists() {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        for file in text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
            .map(|word| word.trim_end_matches('.'))
            .filter(|word| word.starts_with("FEEDBACK_"))
        {
            checked += 1;
            if !root.join(file).is_file() {
                wrong.push(format!(
                    "  concepts/{name}: names {file}, which is missing from the checkout"
                ));
            }
        }
    }
    Ok(checked)
}

/// The targets of every `[text](target.md)` in a document.
fn markdown_links(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let bytes = text.as_bytes();
    for (i, _) in text.match_indices("](") {
        let start = i + 2;
        let Some(end) = text[start..].find(')').map(|n| start + n) else {
            continue;
        };
        let target = &text[start..end];
        // Only sibling notes: an absolute URL, a path with a directory in it and
        // an image are all somebody else's to resolve.
        if target.contains("://") || target.contains('/') || !target.contains(".md") {
            continue;
        }
        if i > 0 && bytes[i - 1] == b'!' {
            continue;
        }
        found.push(target.to_owned());
    }
    found
}

/// A label at the very start of `text`: the letter, at least one digit, and any
/// lower-case suffix (`M5c`).
fn label_at(text: &str, letter: char) -> Option<String> {
    let rest = text.strip_prefix(letter)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let suffix: String = rest[digits.len()..]
        .chars()
        .take_while(char::is_ascii_lowercase)
        .collect();
    Some(format!("{letter}{digits}{suffix}"))
}

/// Decision, risk and milestone labels in a comment.
///
/// Not a label: a weather model (`ICON-D2`, preceded by a hyphen), the stack's
/// autonomy class (`class D3`), and anything quoted in backticks, which is how
/// this file names the shape it looks for.
fn internal_labels(comment: &str) -> Vec<String> {
    let mut quoted = false;
    let mut outside = String::with_capacity(comment.len());
    for c in comment.chars() {
        if c == '`' {
            quoted = !quoted;
        }
        outside.push(if quoted { ' ' } else { c });
    }
    let mut found = Vec::new();
    for letter in ['D', 'R', 'M'] {
        for label in cites(&outside, letter) {
            let at = outside.find(&label).unwrap_or(0);
            let before = &outside[..at];
            if before.ends_with('-') || before.ends_with("class ") {
                continue;
            }
            found.push(label);
        }
    }
    found
}

/// Every citation of one register's letter on one line.
///
/// Bounded by a non-identifier character on both sides, so a hexadecimal
/// literal, an identifier like `R2D2` and — the one that actually fired —
/// `SOLAR_CONSTANT_W_PER_M2` are not read as labels. The underscore counts as
/// part of the identifier; leaving it out found two milestones inside a constant
/// naming a unit.
fn cites(line: &str, letter: char) -> Vec<String> {
    let identifier = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let bytes = line.as_bytes();
    let mut found = Vec::new();
    for (i, c) in line.char_indices() {
        if c != letter || (i > 0 && identifier(bytes[i - 1])) {
            continue;
        }
        let Some(label) = label_at(&line[i..], letter) else {
            continue;
        };
        // Three digits is the widest register; more is a version or a part
        // number that happens to start with the same letter.
        if label.len() > 5 {
            continue;
        }
        if line[i + label.len()..]
            .bytes()
            .next()
            .is_some_and(identifier)
        {
            continue;
        }
        found.push(label);
    }
    found
}

fn check_stats(root: &Path) -> Result<()> {
    let config = root.join("site/config.toml");
    if !config.exists() {
        println!("check-stats: no site to check");
        return Ok(());
    }
    let config = std::fs::read_to_string(&config)?;
    let stated = |key: &str| -> Option<usize> {
        config
            .lines()
            .find(|l| l.trim_start().starts_with(key))
            .and_then(|l| l.split('"').nth(1))
            .and_then(|v| v.parse().ok())
    };

    let mut wrong = Vec::new();
    let mut check = |key: &str, actual: usize| match stated(key) {
        Some(claimed) if claimed == actual => {}
        Some(claimed) => wrong.push(format!(
            "  {key}: the site says {claimed}, the build counts {actual}"
        )),
        None => wrong.push(format!("  {key}: the site does not state it")),
    };

    let citations = count_citations(root)?;
    let tests = count_tests(root)?;
    check("stat_rules", citations);
    check("stat_tests", tests);
    check("stat_crates", pure_crates(root)?);
    wrong.extend(readme_figures(
        root,
        citations,
        tests,
        wire_fields(root)?,
        declared_dependencies(root)?,
    )?);

    if wrong.is_empty() {
        println!(
            "check-stats: every counted figure the site, the README and the notes state matches the build"
        );
        return Ok(());
    }
    eprintln!("check-stats: a stated figure is not one the build produces:");
    for line in &wrong {
        eprintln!("{line}");
    }
    bail!("the stated numbers have drifted")
}

/// Every count `README.md` states in prose.
///
/// Validate every occurrence of each required published figure.
fn readme_figures(
    root: &Path,
    citations: usize,
    tests: usize,
    wire: usize,
    dependencies: usize,
) -> Result<Vec<String>> {
    // Written with a space between the thousands, as everything in German
    // convention here is, so the comparison is on the digits.
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    // The number immediately before `marker`: the trailing run of digits and the
    // spaces between them, scanned backwards and put back the right way round.
    let before = |text: &str, marker: &str| -> String {
        let head = text.split_once(marker).map(|(head, _)| head).unwrap_or("");
        head.chars()
            .rev()
            .take_while(|c| c.is_ascii_digit() || *c == ' ')
            .collect::<String>()
            .chars()
            .rev()
            .collect()
    };

    let mut wrong = Vec::new();
    for (document, what, marker, actual) in [
        ("README.md", "tests", " tests. `just ci` runs", tests),
        ("README.md", "citations", " citations across", citations),
        (
            "README.md",
            "citations",
            " of them against an index of primary sources",
            citations,
        ),
        (
            "README.md",
            "quantities",
            " quantities and instants, each of which",
            wire,
        ),
        (
            "README.md",
            "dependencies",
            " declared dependencies,",
            dependencies,
        ),
        // The architecture notes state the test count too. They are internal, so
        // a checkout without them is not a failure — but a checkout *with* them
        // must not carry a figure the build contradicts.
        ("concepts/OVERVIEW.md", "tests", " tests, `just ci`", tests),
    ] {
        let path = root.join(document);
        let internal = document.starts_with("concepts/");
        if internal && !path.exists() {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;

        // Every occurrence, not the first: the same figure is stated more than
        // once and the copies have drifted apart from each other before.
        let mut rest = text.as_str();
        let mut found = 0usize;
        while let Some(at) = rest.find(marker) {
            found += 1;
            match digits(&before(rest, marker)).parse::<usize>() {
                Ok(claimed) if claimed == actual => {}
                Ok(claimed) => wrong.push(format!(
                    "  {document} {what}: it says {claimed}, the build counts {actual}"
                )),
                Err(_) => wrong.push(format!(
                    "  {document} {what}: no number before \"{}\"",
                    marker.trim()
                )),
            }
            rest = &rest[at + marker.len()..];
        }
        if found == 0 {
            wrong.push(format!(
                "  {document} {what}: the sentence this guard reads is gone, \
                 so the figure is unchecked"
            ));
        }
    }
    Ok(wrong)
}

/// Count Rust test attributes for the published workspace statistics.
fn count_tests(root: &Path) -> Result<usize> {
    let mut tests = 0usize;
    let mut files = rust_sources(root)?;
    collect(&root.join("tools"), &mut files)?;
    for file in files {
        for line in std::fs::read_to_string(&file)?.lines() {
            let line = line.trim();
            if line == "#[test]" || line == "#[tokio::test]" || line.starts_with("#[tokio::test(") {
                tests += 1;
            }
        }
    }
    Ok(tests)
}

/// Count the crates listed in the purity recipe.
fn pure_crates(root: &Path) -> Result<usize> {
    let justfile = std::fs::read_to_string(root.join("justfile"))?;
    Ok(justfile
        .lines()
        .find(|l| l.trim_start().starts_with("pure="))
        .map_or(0, |l| l.matches("ems-").count()))
}

fn check_examples(root: &Path) -> Result<()> {
    let mut missing = Vec::new();
    let mut unparsed = Vec::new();
    let mut plaintext = Vec::new();
    let mut checked = 0usize;
    let services = root.join("services");
    if !services.exists() {
        println!("check-examples: no services to check");
        return Ok(());
    }
    let mut daemons: Vec<PathBuf> = std::fs::read_dir(&services)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("src/main.rs").exists())
        .collect();
    daemons.sort();

    for daemon in daemons {
        let name = daemon
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        // These read-only previews have no configuration-file entry point.
        if matches!(name.as_str(), "bemsd" | "cemsd") {
            continue;
        }
        checked += 1;
        let example = daemon.join(format!("{name}.example.toml"));
        if !example.exists() {
            missing.push(name.clone());
            continue;
        }
        // Anywhere in the crate: `config.rs` for most, `lib.rs` for `agentd`.
        let needle = format!("{name}.example.toml");
        let mut sources = Vec::new();
        collect(&daemon.join("src"), &mut sources)?;
        let parsed = sources.into_iter().any(|p| {
            std::fs::read_to_string(&p)
                .map(|text| text.contains("include_str!") && text.contains(&needle))
                .unwrap_or(false)
        });
        if !parsed {
            unparsed.push(name.clone());
        }

        // Every URL the example actually sets — commented lines are suggestions
        // a reader has to uncomment, and this guard is about what a copied file
        // does. A `key = "http://host"` that is not loopback is a deployment the
        // daemon refuses at start-up, so shipping one is shipping a file that
        // looks authoritative and does not work.
        for (n, line) in std::fs::read_to_string(&example)?.lines().enumerate() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some(url) = line.split('"').nth(1) else {
                continue;
            };
            if (url.starts_with("http://") || url.starts_with("https://"))
                && !is_confidential_url(url)
            {
                plaintext.push(format!("  {name}.example.toml:{}: {url}", n + 1));
            }
        }
    }

    if missing.is_empty() && unparsed.is_empty() && plaintext.is_empty() {
        println!("check-examples: {checked} daemons, each with an example a test parses");
        return Ok(());
    }
    if !missing.is_empty() {
        eprintln!("check-examples: a daemon ships no annotated example, or nothing parses it:");
        for line in &missing {
            eprintln!("{line}");
        }
    }
    if !unparsed.is_empty() {
        eprintln!("check-examples: an example exists and no test reads it:");
        for line in &unparsed {
            eprintln!("{line}");
        }
    }
    if !plaintext.is_empty() {
        eprintln!(
            "check-examples: an example configures an endpoint the daemon will refuse at \
             start-up — `https` anywhere, plain `http` only to a loopback address (D85):"
        );
        for line in &plaintext {
            eprintln!("{line}");
        }
    }
    bail!("a shipped example is wrong")
}

/// Whether a URL in a shipped example is one the daemon will actually accept.
///
/// The parse check says an example matches its struct; this says it describes a
/// deployment that can start. An example recommending `http://histd.internal`
/// recommends that a household's § 14a evidence and the token that writes it
/// cross a network in the clear, and it looks as authoritative as the line above
/// it.
///
/// The same rule as `ems_service::http::confidential`, spelled out rather than
/// called: `xtask` guards the workspace and so may not depend on it.
fn is_confidential_url(url: &str) -> bool {
    if let Some(rest) = url.strip_prefix("https://") {
        return !rest.is_empty();
    }
    let Some(rest) = url.strip_prefix("http://") else {
        // Not a URL at all — a path, a bare host, an `env:` reference. Not this
        // guard's question.
        return true;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit_once(':')
        .map_or(rest, |(host, _)| host);
    let host = host.trim_matches(['[', ']']);
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn check_vital(root: &Path) -> Result<()> {
    let mut bare = Vec::new();
    let mut checked = 0usize;
    let services = root.join("services");
    if !services.exists() {
        println!("check-vital: no services to check");
        return Ok(());
    }
    for entry in std::fs::read_dir(&services)? {
        let main = entry?.path().join("src/main.rs");
        if !main.exists() {
            continue;
        }
        let text = std::fs::read_to_string(&main)?;
        for (n, line) in text.lines().enumerate() {
            let Some(rest) = line.split_once("tokio::spawn(").map(|(_, r)| r) else {
                continue;
            };
            checked += 1;
            // The signal handler is the one task that ends on purpose.
            if rest.contains("on_signal") {
                continue;
            }
            bare.push(format!(
                "  {}:{}: {}",
                main.strip_prefix(root).unwrap_or(&main).display(),
                n + 1,
                line.trim()
            ));
        }
    }

    if bare.is_empty() {
        println!("check-vital: {checked} spawns in daemon mains, every long-running one vital");
        Ok(())
    } else {
        eprintln!(
            "check-vital: a daemon spawns a task outside `Health::vital`, so `/livez` cannot \
             fail when it dies (D132):"
        );
        for b in &bare {
            eprintln!("{b}");
        }
        eprintln!(
            "  use `health.vital(name, shutdown, task)`, or `shutdown::on_signal` if the task \
             is meant to return."
        );
        bail!("{} background task(s) outside Health::vital", bare.len())
    }
}

fn check_manifests(root: &Path) -> Result<()> {
    let mut missing = Vec::new();
    let mut checked = 0usize;

    for dir in ["crates", "services"] {
        let base = root.join(dir);
        if !base.exists() {
            continue;
        }
        for entry in std::fs::read_dir(&base)? {
            let crate_dir = entry?.path();
            let manifest = crate_dir.join("Cargo.toml");
            if !manifest.exists() {
                continue;
            }
            let text = std::fs::read_to_string(&manifest)?;
            for (key, default) in [("readme", "README.md"), ("license-file", "")] {
                let Some(named) = manifest_file(&text, key, default) else {
                    continue;
                };
                checked += 1;
                if !crate_dir.join(&named).exists() {
                    missing.push(format!(
                        "  {}: {key} = {named:?}, which is not there",
                        manifest.strip_prefix(root).unwrap_or(&manifest).display()
                    ));
                }
            }
        }
    }

    missing.extend(published_leaks(root)?);
    if missing.is_empty() {
        println!("check-manifests: {checked} manifest file references, all present");
        Ok(())
    } else {
        eprintln!("check-manifests: packaging problems:");
        for m in &missing {
            eprintln!("{m}");
        }
        bail!("{} packaging problem(s)", missing.len())
    }
}

/// What a published crate must not carry: a private key, or a name that only
/// means something inside the stack. A stack role event is declared by the
/// service that sends it, never by a published crate.
const UNPUBLISHABLE: [(&str, &str); 2] = [
    ("PRIVATE KEY-----", "a PEM private key"),
    ("urn:open-utility-stack", "a stack URN"),
];

/// Files in publishable crates that carry something in [`UNPUBLISHABLE`].
fn published_leaks(root: &Path) -> Result<Vec<String>> {
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "target") {
                    walk(&path, files)?;
                }
            } else {
                files.push(path);
            }
        }
        Ok(())
    }
    let mut leaks = Vec::new();
    for entry in std::fs::read_dir(root.join("crates"))? {
        let crate_dir = entry?.path();
        let Ok(manifest) = std::fs::read_to_string(crate_dir.join("Cargo.toml")) else {
            continue;
        };
        if manifest
            .lines()
            .any(|l| l.split_whitespace().collect::<String>() == "publish=false")
        {
            continue;
        }
        let mut files = Vec::new();
        walk(&crate_dir, &mut files)?;
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            for (needle, what) in UNPUBLISHABLE {
                if text.contains(needle) {
                    leaks.push(format!(
                        "  {}: {what} in a published crate",
                        file.strip_prefix(root).unwrap_or(&file).display()
                    ));
                }
            }
        }
    }
    Ok(leaks)
}

/// The file a manifest key names, if it names one.
///
/// `key = "path"` gives the path; a bare `key = true` (which Cargo reads as the
/// conventional filename) gives `default`, when there is one.
fn manifest_file(manifest: &str, key: &str, default: &str) -> Option<String> {
    let line = manifest
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with(key) && l[key.len()..].trim_start().starts_with('='))?;
    let value = line.split_once('=')?.1.trim();
    if value == "true" {
        return (!default.is_empty()).then(|| default.to_string());
    }
    if value == "false" {
        return None;
    }
    Some(value.trim_matches('"').to_string())
}

// ── check-events ────────────────────────────────────────────────────────────

/// Every string that looks like an EMS CloudEvents type has to be in the
/// catalogue, every type pattern has to match something in it, and every
/// catalogued type has to have a sender.
///
/// The failures it prevents: an emitter and a consumer that spell the same event
/// differently, and a catalogue entry nothing sends — a subscription to it is
/// one that never fires. Nothing breaks, nothing logs, and the feature simply
/// never happens.
fn check_events(root: &Path) -> Result<()> {
    let catalogue_dir = root.join("crates/ems-events");
    let catalogue = std::fs::read_to_string(catalogue_dir.join("src/lib.rs"))?;
    let mut sources = Vec::new();
    for file in rust_sources(root)? {
        if file.starts_with(&catalogue_dir) {
            continue;
        }
        let in_tests = file
            .strip_prefix(root)
            .is_ok_and(|rel| rel.components().any(|c| c.as_os_str() == "tests"));
        sources.push((file.clone(), in_tests, std::fs::read_to_string(&file)?));
    }
    // Types on a contract the catalogue does not own (`erasure@1`) are declared
    // by the service that sends them, and are held to the same two rules.
    let roles: Vec<(String, String)> = sources
        .iter()
        .filter(|(_, in_tests, _)| !in_tests)
        .flat_map(|(_, _, text)| role_events(text))
        .collect();

    let mut unknown: Vec<(PathBuf, String)> = Vec::new();
    let mut found = 0usize;
    for (file, _, text) in &sources {
        for literal in string_literals(text) {
            if !literal.starts_with(ems_events::PREFIX) {
                continue;
            }
            found += 1;
            // A family a subscriber filters on (`de.ems.grid.`) is as good as
            // the types it starts, and one that starts none is the same silent
            // failure as a misspelt type.
            let known = if literal.ends_with('.') {
                ems_events::ALL
                    .iter()
                    .any(|t| t.as_str().starts_with(&literal))
            } else {
                literal.parse::<ems_events::EventType>().is_ok()
                    || roles.iter().any(|(_, name)| *name == literal)
            };
            if !known {
                unknown.push((file.clone(), literal));
            }
        }
    }

    // SR-173: a fixture in an integration test is not a sender.
    let senders: Vec<&str> = sources
        .iter()
        .filter(|(_, in_tests, _)| !in_tests)
        .map(|(_, _, text)| text.as_str())
        .collect();
    let mut unsent = unsent_types(&catalogue, &senders);
    for (constant, _) in &roles {
        // The declaration names the constant once; a sender names it again.
        let uses: usize = senders
            .iter()
            .map(|text| text.matches(constant.as_str()).count())
            .sum();
        if uses < 2 {
            unsent.push(constant.clone());
        }
    }

    if unknown.is_empty() && unsent.is_empty() {
        println!(
            "check-events: {found} event references, all in the catalogue; {} catalogued types, each with a sender",
            ems_events::ALL.len()
        );
        return Ok(());
    }
    for (file, literal) in &unknown {
        eprintln!(
            "check-events: {}: {literal:?} is not in ems-events",
            file.display()
        );
    }
    for name in &unsent {
        eprintln!("check-events: {name} has no sender outside the catalogue and integration tests");
    }
    bail!(
        "{} uncatalogued event type(s), {} catalogued type(s) without a sender",
        unknown.len(),
        unsent.len()
    )
}

/// The constant and wire name of every `RoleEvent` a source declares:
/// `const NAME: RoleEvent = RoleEvent::new("de.ems.…", …)`.
fn role_events(source: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut constant: Option<String> = None;
    for line in source.lines().map(str::trim) {
        let declared = line
            .split_once("const ")
            .and_then(|(_, rest)| rest.split_once(':'))
            .filter(|(_, ty)| ty.trim_start().starts_with("RoleEvent"));
        if let Some((name, _)) = declared {
            constant = Some(name.trim().to_owned());
        }
        if let Some(name) = &constant
            && let Some(wire) = string_literals(line)
                .into_iter()
                .find(|l| l.starts_with(ems_events::PREFIX))
        {
            out.push((name.clone(), wire));
            constant = None;
        }
    }
    out
}

/// The constants the `catalogue!` table declares that no sender names.
fn unsent_types(catalogue: &str, senders: &[&str]) -> Vec<String> {
    let start = catalogue.find("catalogue! {").unwrap_or(catalogue.len());
    catalogue[start..]
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.trim().split_once(" = \"")?;
            (rest.contains(ems_events::PREFIX)
                && !name.is_empty()
                && name.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
            .then(|| name.to_owned())
        })
        .filter(|name| !senders.iter().any(|text| names_word(text, name)))
        .collect()
}

/// Whether `word` occurs in `text` as a whole identifier.
fn names_word(text: &str, word: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

#[cfg(test)]
mod check_events_tests {
    use super::*;

    const CATALOGUE: &str = r#"
catalogue! {
    /// sent
    DEVICE_LOST = "de.ems.device.lost", Confidential, Standard;
    /// only a fixture names it
    SITE_PLAN_PUBLISHED = "de.ems.site.plan.published", Confidential, Standard;
}
"#;

    #[test]
    fn a_type_only_a_test_names_has_no_sender() {
        // SR-173: a type only a fixture names is never sent.
        let sender = "out.push(ems_events::DEVICE_LOST);";
        assert_eq!(unsent_types(CATALOGUE, &[sender]), ["SITE_PLAN_PUBLISHED"]);
        assert!(unsent_types(CATALOGUE, &[sender, "SITE_PLAN_PUBLISHED"]).is_empty());
    }

    #[test]
    fn a_longer_identifier_does_not_count_as_a_sender() {
        assert!(!names_word("DEVICE_LOST_AGAIN", "DEVICE_LOST"));
        assert!(names_word("(ems_events::DEVICE_LOST)", "DEVICE_LOST"));
    }
}

/// Every double-quoted string literal in `text`, escapes handled naïvely.
///
/// Good enough for a guard: a false positive is a build failure with an
/// explanatory message, which is a cheap way to be wrong.
fn string_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut literal = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '"' => break,
                other => literal.push(other),
            }
        }
        out.push(literal);
    }
    out
}

// ── check-wire ──────────────────────────────────────────────────────────────

/// Every quantity, instant and date that can be serialised says how it travels.
///
/// A quantity that becomes money or a Nachweis is `rust_decimal::Decimal`, and
/// the impl it inherits is not good enough for one: it reads
/// with `deserialize_any`, which accepts a JSON *number* — a value that has
/// already lost digits to an `f64` before it arrives — and which a format with
/// no self-describing wire cannot answer at all. `postcard` and `bincode` are
/// exactly what an embedded store speaks.
///
/// `serde(with = "rust_decimal::serde::str")` fixes it per field. The
/// alternative is `rust_decimal`'s `serde-str` feature, and a *library* may not
/// reach for it: Cargo features are global to a build graph, so it would change
/// how every `Decimal` deserialises in a crate that never named hems — and a
/// feature any other crate sets would decide how hems's own quantities travel.
///
/// The same argument applies to a `time::Date`: its inherited impl writes the
/// compact `(year, ordinal)` tuple unless `serde-human-readable` is on, so a
/// commissioning date lands in a configuration file as `[2024, 1]`.
///
/// Which is why this is a guard rather than a convention. One forgotten
/// attribute is silent.
fn check_wire(root: &Path) -> Result<usize> {
    let checked = wire_fields(root)?;
    println!("check-wire: {checked} quantities and instants, all naming their wire form");
    Ok(checked)
}

/// The count, without the line saying so — `check-stats` holds the README to this
/// number and must not reprint a guard that has already run in `check-all`.
fn wire_fields(root: &Path) -> Result<usize> {
    let mut bare = Vec::new();
    let mut checked = 0usize;

    for path in rust_sources(root)? {
        let text = std::fs::read_to_string(&path)?;
        let lines: Vec<&str> = text.lines().collect();
        // One frame per open brace, saying whether its body is the body of a
        // type that derives `Serialize`. A `fn` parameter and a `let` binding
        // are not fields, and a private helper struct nothing serialises is not
        // one either.
        let mut stack: Vec<bool> = Vec::new();
        let mut derives_serialize = false;

        for (i, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("#[") {
                if trimmed.contains("Serialize") {
                    derives_serialize = true;
                }
                continue;
            }

            if stack.last().copied().unwrap_or(false)
                && let Some(name) = decimal_field(trimmed)
                // A field that never travels has no wire form to state, and
                // demanding one would push a caller towards `serde(with)` on a
                // shape that cannot be written at all — a `BTreeMap` keyed by a
                // struct, say, whose JSON keys would have to be strings.
                && !is_skipped(&lines[..i])
            {
                checked += 1;
                if !states_its_form(&lines[..i]) {
                    bare.push(format!(
                        "  {}:{}: {name} does not say how it travels",
                        path.strip_prefix(root).unwrap_or(&path).display(),
                        i + 1,
                    ));
                }
            }

            let opens = trimmed.ends_with('{');
            if opens {
                let inherited = stack.last().copied().unwrap_or(false);
                let is_type = trimmed.contains("struct ") || trimmed.contains("enum ");
                // An enum variant carrying named fields inherits its enum's
                // derive; anything else that opens a block inside a type body
                // (an `impl`, a `fn`) does not.
                let body_of_a_type = if is_type {
                    derives_serialize
                } else if trimmed.contains("fn ") || trimmed.starts_with("impl") {
                    false
                } else {
                    inherited
                };
                stack.push(body_of_a_type);
            }
            if trimmed.starts_with('}') && !opens {
                stack.pop();
            }
            if !trimmed.is_empty() {
                derives_serialize = false;
            }
        }
    }

    if bare.is_empty() {
        Ok(checked)
    } else {
        eprintln!(
            "check-wire: a quantity or an instant must say how it travels — \
             `rust_decimal::serde::str` for a Decimal, `time::serde::rfc3339` for \
             an instant, `ems_core::wire::iso_date` for a date:"
        );
        for b in &bare {
            eprintln!("{b}");
        }
        bail!("{} field(s) with no stated wire representation", bare.len())
    }
}

/// Whether the attribute block immediately above a field says how it travels.
///
/// A `cfg_attr` that carries a `default` as well as a `with` wraps onto three
/// lines, so this walks back over the whole block rather than looking at one
/// line — which is the difference between a guard and a guard that has to be
/// switched off.
/// Whether the field on this line is `serde(skip)`ped, and therefore never
/// travels at all.
fn is_skipped(before: &[&str]) -> bool {
    for line in before.iter().rev() {
        let trimmed = line.trim();
        if trimmed.contains("serde(skip)") || trimmed.contains("serde(skip_serializing)") {
            return true;
        }
        if !(trimmed.starts_with("//")
            || trimmed.starts_with("#[")
            || trimmed.starts_with(')')
            || trimmed.starts_with("feature = ")
            || trimmed.starts_with("serde(")
            || trimmed.is_empty())
        {
            return false;
        }
    }
    false
}

fn states_its_form(before: &[&str]) -> bool {
    for line in before.iter().rev() {
        let trimmed = line.trim();
        if trimmed.contains("with = \"") {
            return true;
        }
        // Doc comments and the rest of an attribute block are still "above the
        // field"; anything else ends the search.
        if !(trimmed.starts_with("//")
            || trimmed.starts_with("#[")
            || trimmed.starts_with(')')
            || trimmed.starts_with("feature = ")
            || trimmed.starts_with("serde(")
            || trimmed.is_empty())
        {
            return false;
        }
    }
    false
}

/// The name of the field on this line, if it declares one whose wire form has
/// to be stated: a quantity or an instant.
fn decimal_field(trimmed: &str) -> Option<&str> {
    let (name, rest) = trimmed.split_once(": ")?;
    let carries = ["Decimal", "OffsetDateTime", "Date"]
        .iter()
        .any(|t| rest.contains(t));
    if !rest.ends_with(',') || !carries {
        return None;
    }
    let name = name.strip_prefix("pub ").unwrap_or(name).trim();
    (!name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()))
    .then_some(name)
}

/// Check for unused declared dependencies. Allow an explicit exemption for feature-only or native links.
fn check_deps_used(root: &Path) -> Result<usize> {
    let checked = declared_dependencies(root)?;
    println!("check-deps-used: {checked} declared dependencies, every one reached");
    Ok(checked)
}

/// The count, without the line saying so. See [`wire_fields`].
fn declared_dependencies(root: &Path) -> Result<usize> {
    let mut checked = 0usize;
    let mut unused = Vec::new();

    for member in workspace_members(root)? {
        let dir = root.join(&member);
        let manifest_path = dir.join("Cargo.toml");
        let Ok(manifest) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let mut source = std::fs::read_to_string(dir.join("build.rs")).unwrap_or_default();
        for sub in ["src", "tests", "benches", "examples"] {
            collect_rust(&dir.join(sub), &mut source);
        }

        let mut section = "";
        let mut exempt_next = false;
        for line in manifest.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                section = trimmed;
                continue;
            }
            // The section first. An exemption comment is about the entry below
            // it, so one written anywhere else — in `[package]`, in a profile —
            // must not survive to exempt the first dependency that follows it,
            // which is a guard quietly not guarding.
            if !matches!(
                section,
                "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]"
            ) {
                exempt_next = false;
                continue;
            }
            if trimmed.contains("# xtask: unreferenced") {
                exempt_next = true;
                continue;
            }
            let Some(name) = trimmed.split('=').next().map(str::trim) else {
                continue;
            };
            if name.is_empty() || trimmed.starts_with('#') || !trimmed.contains('=') {
                continue;
            }
            if std::mem::take(&mut exempt_next) {
                continue;
            }
            checked += 1;
            let ident = name.replace('-', "_");
            if !reaches(&source, &ident) {
                unused.push(format!(
                    "  {member}: `{name}` is declared and never reached"
                ));
            }
        }
    }

    if unused.is_empty() {
        return Ok(checked);
    }
    eprintln!("check-deps-used: a manifest promises what its source does not use:");
    for line in &unused {
        eprintln!("{line}");
    }
    bail!("remove it, or mark it `# xtask: unreferenced` with the reason")
}

/// Whether `source` reaches the crate named by `ident`.
///
/// Four shapes, and the last two are what make an attribute-only dependency —
/// `#[derive(Foo)]`, `#[serde(…)]` — count as reached.
fn reaches(source: &str, ident: &str) -> bool {
    let hit = |needle: String| source.contains(&needle);
    hit(format!("{ident}::"))
        || hit(format!("use {ident}"))
        || hit(format!("extern crate {ident}"))
        || hit(format!("[{ident}"))
        || hit(format!("({ident}"))
}

/// Concatenate every `.rs` file under `dir` into `out`.
fn collect_rust(dir: &Path, out: &mut String) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rust(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs")
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            out.push_str(&text);
            out.push('\n');
        }
    }
}

/// The workspace's member directories, in the order the root manifest lists them.
fn workspace_members(root: &Path) -> Result<Vec<String>> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml"))?;
    let Some(start) = manifest.find("members = [") else {
        bail!("the workspace manifest has no member list")
    };
    let rest = &manifest[start..];
    let Some(end) = rest.find(']') else {
        bail!("the workspace manifest's member list is unterminated")
    };
    Ok(rest[..end]
        .split(',')
        .filter_map(|token| {
            let token = token.trim();
            token
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .map(str::to_owned)
        })
        .collect())
}

fn check_deps(root: &Path) -> Result<()> {
    let notes = root.join("concepts/ARCHITECTURE.md");
    if !notes.exists() {
        println!("check-deps: no architecture notes to check");
        return Ok(());
    }
    let manifest = std::fs::read_to_string(root.join("Cargo.toml"))?;
    let required = workspace_requirements(&manifest);
    let notes = std::fs::read_to_string(&notes)?;

    let mut checked = 0usize;
    let mut wrong = Vec::new();
    for line in notes.lines() {
        // `| `crate` | role | 0.9, and then some prose |`
        let mut cells = line.split('|').map(str::trim);
        if cells.next().is_some_and(|before| !before.is_empty()) {
            continue;
        }
        let (Some(name), Some(_role), Some(state)) = (cells.next(), cells.next(), cells.next())
        else {
            continue;
        };
        let Some(name) = name.strip_prefix('`').and_then(|n| n.strip_suffix('`')) else {
            continue;
        };
        let Some(want) = required.get(name) else {
            continue;
        };
        let stated = state
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .find(|token| token.contains('.') && token.starts_with(|c: char| c.is_ascii_digit()));
        checked += 1;
        match stated {
            Some(stated) if stated == want.strip_prefix('=').unwrap_or(want) => {}
            Some(stated) => wrong.push(format!(
                "  {name}: the notes say {stated}, the manifest requires {want}"
            )),
            None => wrong.push(format!(
                "  {name}: the notes state no version, the manifest requires {want}"
            )),
        }
    }

    if wrong.is_empty() {
        println!("check-deps: {checked} stated sibling-crate versions, all matching the manifest");
        return Ok(());
    }
    eprintln!("check-deps: concepts/ARCHITECTURE.md states a version the manifest does not:");
    for line in &wrong {
        eprintln!("{line}");
    }
    bail!("the architecture notes' dependency table has drifted")
}

/// Every `[workspace.dependencies]` entry that names a version, by crate name.
///
/// A hand-rolled scan rather than a TOML parser: `xtask` is a guard that has to
/// build before anything else does, the section is a flat list of one-line
/// entries, and the alternative is a dependency for twenty lines of `split`.
fn workspace_requirements(manifest: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let mut inside = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[workspace.dependencies]";
            continue;
        }
        if !inside || trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        let Some((name, rest)) = trimmed.split_once('=') else {
            continue;
        };
        let name = name.trim();
        // `name = "0.9"` or `name = { version = "0.9", … }`.
        let after = rest.trim();
        // A `path` entry is one of this workspace's own crates. Its version is
        // the workspace's own and moves with every release of it, so a table
        // stating one would be a table restating `[workspace.package]` — and the
        // crate table this scan also walks lists dependencies in that column
        // rather than a version.
        if after.contains("path =") {
            continue;
        }
        let version = if let Some(quoted) = after.strip_prefix('"') {
            quoted.split('"').next().map(str::to_owned)
        } else {
            after
                .split_once("version")
                .and_then(|(_, v)| v.split('"').nth(1))
                .map(str::to_owned)
        };
        if let Some(version) = version {
            out.insert(name.to_owned(), version);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{action_is_pinned, action_reference};

    // Evidence for SR-025: an Action referenced by tag or branch is not pinned.
    #[test]
    fn a_tag_or_a_branch_is_not_a_pin_and_a_commit_is() {
        assert!(!action_is_pinned("actions/checkout@v4"));
        assert!(!action_is_pinned("dtolnay/rust-toolchain@stable"));
        assert!(!action_is_pinned("actions/checkout@11d5960a"));
        assert!(action_is_pinned(
            "actions/checkout@11d5960a326750d5838078e36cf38b85af677262"
        ));
        assert!(action_is_pinned("./.github/actions/local"));
        assert!(!action_is_pinned("docker://alpine:3"));
    }

    #[test]
    fn the_reference_is_read_past_the_list_dash_and_the_tag_comment() {
        assert_eq!(
            action_reference(
                "      - uses: actions/checkout@11d5960a326750d5838078e36cf38b85af677262 # v4"
            ),
            Some("actions/checkout@11d5960a326750d5838078e36cf38b85af677262")
        );
        assert_eq!(action_reference("        uses: \"a/b@v1\""), Some("a/b@v1"));
        assert_eq!(action_reference("      - run: cargo test"), None);
    }
}
