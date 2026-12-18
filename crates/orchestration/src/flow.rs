use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const MAX_FLOW_NOTE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum FlowActor {
    Agent(String),
    Script(Vec<String>),
    AskPerson,
    NotifyPerson,
    End,
}

impl FlowActor {
    pub fn display(&self) -> String {
        match self {
            FlowActor::Agent(name) => format!("agent \"{name}\""),
            FlowActor::Script(argv) => format!("script {}", argv.join(" ")),
            FlowActor::AskPerson => "ask the person".to_string(),
            FlowActor::NotifyPerson => "notify the person".to_string(),
            FlowActor::End => "end".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowArrow {
    pub outcome: Option<String>,
    pub target: String,
    pub max_times: Option<u32>,
    pub then_stage: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowStageDef {
    pub name: String,
    pub actor: FlowActor,
    pub timeout_secs: Option<u64>,
    pub arrows: Vec<FlowArrow>,
    pub prompt: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedFlow {
    pub name: String,
    pub start: String,
    pub on_error: Option<String>,
    pub on_abort: Option<String>,
    pub stages: Vec<FlowStageDef>,
    pub uses_input: bool,
    pub has_script_stage: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowProblem {
    pub severity: String, // "error" | "warning"
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowCheckReport {
    pub ready: bool,
    pub errors: usize,
    pub warnings: usize,
    pub stages: Vec<String>,
    pub agents: Vec<String>,
    pub problems: Vec<FlowProblem>,
    pub flow: Option<ParsedFlow>,
    pub fatal_error: Option<String>,
    pub exit_code: i32,
}

impl FlowCheckReport {
    pub fn fatal(msg: impl Into<String>) -> Self {
        let m = msg.into();
        Self {
            ready: false,
            errors: 1,
            warnings: 0,
            stages: Vec::new(),
            agents: Vec::new(),
            problems: Vec::new(),
            flow: None,
            fatal_error: Some(m),
            exit_code: 2,
        }
    }

    pub fn format_outline(&self) -> String {
        if let Some(err) = &self.fatal_error {
            return format!("cannot check flow: {err}");
        }
        let mut out = String::new();
        if let Some(flow) = &self.flow {
            out.push_str(&format!(
                "Flow: {} (start: {}{})\n",
                flow.name,
                flow.start,
                if flow.has_script_stage {
                    ", includes script stage — user start required"
                } else {
                    ""
                }
            ));
            if let Some(err_route) = &flow.on_error {
                out.push_str(&format!("  on error -> {err_route}\n"));
            }
            if let Some(abort_route) = &flow.on_abort {
                out.push_str(&format!("  on abort -> {abort_route}\n"));
            }
            out.push_str("Stages:\n");
            for st in &flow.stages {
                let timeout_str = st
                    .timeout_secs
                    .map(|s| format!(" (within {s}s)"))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "  • {}: {}{}\n",
                    st.name,
                    st.actor.display(),
                    timeout_str
                ));
                for ar in &st.arrows {
                    let limit = match (ar.max_times, &ar.then_stage) {
                        (Some(n), Some(th)) => format!(" (at most {n} times, then {th})"),
                        (Some(n), None) => format!(" (at most {n} times)"),
                        _ => String::new(),
                    };
                    if let Some(oc) = &ar.outcome {
                        out.push_str(&format!("      [{oc}] -> {}{limit}\n", ar.target));
                    } else {
                        out.push_str(&format!("      -> {}{limit}\n", ar.target));
                    }
                }
            }
        }
        if self.problems.is_empty() {
            out.push_str("Status: ready to run (0 errors, 0 warnings)");
        } else {
            out.push_str(&format!(
                "Problems ({} error(s), {} warning(s)):\n",
                self.errors, self.warnings
            ));
            for p in &self.problems {
                out.push_str(&format!(
                    "  [{}] line {}: {}\n",
                    p.severity, p.line, p.message
                ));
            }
        }
        out.trim_end().to_string()
    }

    pub fn format_json(&self) -> String {
        if let Some(err) = &self.fatal_error {
            serde_json::json!({
                "ready": false,
                "error": err,
            })
            .to_string()
        } else {
            serde_json::json!({
                "ready": self.ready,
                "errors": self.errors,
                "warnings": self.warnings,
                "stages": self.stages,
                "agents": self.agents,
                "problems": self.problems,
            })
            .to_string()
        }
    }
}

pub fn starter_flow_markdown(name: Option<&str>) -> String {
    let title = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Build and review");
    let slug = title.to_ascii_lowercase();
    format!(
        r#"# {title}

```flow
name: {slug}
start: build
on error: escalate
on abort: cancelled

build:    Builder -> verify
verify:   Reviewer (within 20 minutes) -> approved: land | changes: build (at most 3 times, then escalate)
land:     ask the person -> ship: done | revise: build (at most 2 times, then cancelled)
escalate: notify the person -> cancelled
done:     end
cancelled: end
```

## build

Implement the requested change: {{{{input}}}}

Previous review feedback (if any):
{{{{verify.output?}}}}

## verify

Review the implementation for: {{{{input}}}}

Builder summary:
{{{{build.output}}}}

Answer `approved` if ready, or `changes` with concrete fixes.

## land

Build and review passed. Ship this change?
"#
    )
}

pub fn parse_and_check_flow_markdown(markdown: &str, fallback_title: &str) -> FlowCheckReport {
    if markdown.len() > MAX_FLOW_NOTE_BYTES {
        return FlowCheckReport::fatal("note is larger than 256 KiB");
    }

    let lines: Vec<&str> = markdown.lines().collect();
    let mut note_heading: Option<String> = None;
    let mut flow_start_line: Option<usize> = None;
    let mut flow_end_line: Option<usize> = None;
    let mut second_flow_line: Option<usize> = None;

    let mut in_fence = false;
    for (idx, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if !in_fence && flow_start_line.is_none() && note_heading.is_none() {
            if let Some(h1) = trimmed.strip_prefix("# ") {
                if !h1.trim().is_empty() {
                    note_heading = Some(h1.trim().to_string());
                }
            }
        }
        if !in_fence && (trimmed == "```flow" || trimmed.starts_with("```flow ")) {
            if flow_start_line.is_none() {
                flow_start_line = Some(idx);
                in_fence = true;
            } else if second_flow_line.is_none() {
                second_flow_line = Some(idx + 1);
            }
        } else if in_fence && trimmed.starts_with("```") {
            flow_end_line = Some(idx);
            in_fence = false;
        }
    }

    let Some(start_idx) = flow_start_line else {
        return FlowCheckReport::fatal("note holds no ```flow block");
    };
    let Some(end_idx) = flow_end_line else {
        return FlowCheckReport::fatal("unclosed ```flow block");
    };

    let mut problems: Vec<FlowProblem> = Vec::new();
    if let Some(dup_line) = second_flow_line {
        problems.push(FlowProblem {
            severity: "error".to_string(),
            line: dup_line,
            message: "One note holds at most one ```flow block.".to_string(),
        });
    }

    // Parse sections BELOW the flow block (`## stage_name`)
    let mut sections: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut current_sec: Option<(String, usize, Vec<String>)> = None;
    for (offset, raw) in lines.iter().enumerate().skip(end_idx + 1) {
        let trimmed = raw.trim();
        if let Some(h2) = trimmed.strip_prefix("## ") {
            if let Some((sec_name, sec_line, buf)) = current_sec.take() {
                sections.insert(sec_name, (sec_line, buf.join("\n").trim().to_string()));
            }
            current_sec = Some((h2.trim().to_string(), offset + 1, Vec::new()));
        } else if let Some((_, _, ref mut buf)) = current_sec {
            buf.push((*raw).to_string());
        }
    }
    if let Some((sec_name, sec_line, buf)) = current_sec.take() {
        sections.insert(sec_name, (sec_line, buf.join("\n").trim().to_string()));
    }

    let mut flow_name: Option<String> = None;
    let mut start_stage: Option<(String, usize)> = None;
    let mut on_error: Option<(String, usize)> = None;
    let mut on_abort: Option<(String, usize)> = None;
    let mut stages: Vec<FlowStageDef> = Vec::new();
    let mut stage_names_seen: BTreeSet<String> = BTreeSet::new();

    for idx in (start_idx + 1)..end_idx {
        let line_no = idx + 1;
        let stripped = strip_comment(lines[idx]).trim();
        if stripped.is_empty() {
            continue;
        }
        if stripped.contains("=>") || stripped.contains("-->") {
            problems.push(FlowProblem {
                severity: "error".to_string(),
                line: line_no,
                message: "The arrow is written `->` (hyphen and greater-than sign).".to_string(),
            });
            continue;
        }

        let Some((lhs, rhs)) = stripped.split_once(':') else {
            problems.push(FlowProblem {
                severity: "error".to_string(),
                line: line_no,
                message: format!("Expected `stage: actor` or header on `{stripped}`."),
            });
            continue;
        };
        let key = lhs.trim();
        let rest = rhs.trim();

        match key {
            "name" => {
                if !rest.is_empty() {
                    flow_name = Some(rest.to_string());
                }
            }
            "start" => {
                start_stage = Some((rest.to_string(), line_no));
            }
            "on error" => {
                on_error = Some((rest.to_string(), line_no));
            }
            "on abort" => {
                on_abort = Some((rest.to_string(), line_no));
            }
            stage_name => {
                if !is_valid_stage_name(stage_name) {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: line_no,
                        message: format!(
                            "Invalid stage name `{stage_name}`: use letters, digits, `-` and `_`."
                        ),
                    });
                    continue;
                }
                if !stage_names_seen.insert(stage_name.to_string()) {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: line_no,
                        message: format!("Duplicate stage `{stage_name}`."),
                    });
                    continue;
                }
                let (actor_part, arrow_part) = match rest.split_once("->") {
                    Some((a, b)) => (a.trim(), Some(b.trim())),
                    None => (rest, None),
                };
                let (actor_raw, timeout_secs) = match extract_within_timeout(actor_part) {
                    Ok(v) => v,
                    Err(e) => {
                        problems.push(FlowProblem {
                            severity: "error".to_string(),
                            line: line_no,
                            message: e,
                        });
                        (actor_part.to_string(), None)
                    }
                };
                let actor = parse_actor(&actor_raw);
                let mut arrows = Vec::new();
                if let Some(ar_text) = arrow_part {
                    match parse_arrows(ar_text, line_no) {
                        Ok(parsed) => {
                            if parsed.len() > 8 {
                                problems.push(FlowProblem {
                                    severity: "error".to_string(),
                                    line: line_no,
                                    message: "A stage may have at most 8 outcomes.".to_string(),
                                });
                            }
                            arrows = parsed;
                        }
                        Err(e) => problems.push(FlowProblem {
                            severity: "error".to_string(),
                            line: line_no,
                            message: e,
                        }),
                    }
                }
                if matches!(actor, FlowActor::NotifyPerson | FlowActor::End)
                    && arrows.iter().any(|a| a.outcome.is_some())
                {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: line_no,
                        message: format!(
                            "`{}` takes no named outcomes.",
                            actor.display()
                        ),
                    });
                }

                let prompt = sections.get(stage_name).map(|(_, body)| body.clone());
                if matches!(actor, FlowActor::Agent(_) | FlowActor::AskPerson)
                    && prompt.as_deref().unwrap_or("").is_empty()
                {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: line_no,
                        message: format!(
                            "Stage `{stage_name}` has no prompt: add a `## {stage_name}` section below the flow block."
                        ),
                    });
                }

                stages.push(FlowStageDef {
                    name: stage_name.to_string(),
                    actor,
                    timeout_secs,
                    arrows,
                    prompt,
                    line: line_no,
                });
            }
        }
    }

    if stages.is_empty() {
        problems.push(FlowProblem {
            severity: "error".to_string(),
            line: start_idx + 1,
            message: "Flow defines no stages.".to_string(),
        });
    }
    if stages.len() > 64 {
        problems.push(FlowProblem {
            severity: "error".to_string(),
            line: start_idx + 1,
            message: "A flow has at most 64 stages.".to_string(),
        });
    }

    let known_names: Vec<String> = stages.iter().map(|s| s.name.clone()).collect();
    let known_set: BTreeSet<String> = known_names.iter().cloned().collect();

    let resolved_start = if let Some((ref st, line_no)) = start_stage {
        if !known_set.contains(st) {
            problems.push(FlowProblem {
                severity: "error".to_string(),
                line: line_no,
                message: unknown_stage_msg(st, &known_names),
            });
        }
        st.clone()
    } else {
        stages
            .first()
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "start".to_string())
    };

    for (opt, label) in [(&on_error, "on error"), (&on_abort, "on abort")] {
        if let Some((target, line_no)) = opt {
            if !known_set.contains(target) {
                problems.push(FlowProblem {
                    severity: "error".to_string(),
                    line: *line_no,
                    message: format!("{label}: {}", unknown_stage_msg(target, &known_names)),
                });
            }
        }
    }

    for st in &stages {
        for ar in &st.arrows {
            if !known_set.contains(&ar.target) {
                problems.push(FlowProblem {
                    severity: "error".to_string(),
                    line: ar.line,
                    message: unknown_stage_msg(&ar.target, &known_names),
                });
            }
            if let Some(ref th) = ar.then_stage {
                if !known_set.contains(th) {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: ar.line,
                        message: unknown_stage_msg(th, &known_names),
                    });
                }
            } else if ar.max_times.is_some() && on_error.is_none() {
                problems.push(FlowProblem {
                    severity: "warning".to_string(),
                    line: ar.line,
                    message: format!(
                        "Arrow from `{}` has `(at most ...)` without `then` or `on error:`.",
                        st.name
                    ),
                });
            }
        }
    }

    // Check for unbounded loops (cycle in subgraph of edges WITHOUT `max_times`)
    let mut unbounded_adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for st in &stages {
        let mut nexts = Vec::new();
        for ar in &st.arrows {
            if ar.max_times.is_none() && known_set.contains(&ar.target) {
                nexts.push(ar.target.as_str());
            }
            if let Some(ref th) = ar.then_stage {
                if known_set.contains(th) {
                    nexts.push(th.as_str());
                }
            }
        }
        unbounded_adj.insert(st.name.as_str(), nexts);
    }
    if let Some(cycle_node) = detect_cycle(&unbounded_adj) {
        let line = stages
            .iter()
            .find(|s| s.name == cycle_node)
            .map(|s| s.line)
            .unwrap_or(start_idx + 1);
        problems.push(FlowProblem {
            severity: "error".to_string(),
            line,
            message: format!(
                "A loop through `{cycle_node}` has no limit: give one arrow of the round `(at most N times, then …)`."
            ),
        });
    }

    // Check template interpolations (`{{input}}`, `{{stage.output}}`, `{{stage.output?}}`)
    let mut uses_input = false;
    let stage_map: BTreeMap<&str, &FlowStageDef> =
        stages.iter().map(|s| (s.name.as_str(), s)).collect();
    let regex_tpl = regex::Regex::new(r"\{\{\s*([^}]+?)\s*\}\}").unwrap();

    for st in &stages {
        let Some(ref prompt) = st.prompt else {
            continue;
        };
        let sec_line = sections
            .get(&st.name)
            .map(|(l, _)| *l)
            .unwrap_or(st.line);
        for cap in regex_tpl.captures_iter(prompt) {
            let expr = cap[1].trim();
            if expr == "input" {
                uses_input = true;
                continue;
            }
            let optional = expr.ends_with('?');
            let clean = expr.trim_end_matches('?');
            if let Some((ref_stage, field)) = clean.split_once('.') {
                if field != "output" && field != "outcome" {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: sec_line,
                        message: format!(
                            "Unknown field `{field}` in `{{{{{expr}}}}}` (expected `.output` or `.outcome`)."
                        ),
                    });
                    continue;
                }
                if !known_set.contains(ref_stage) {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: sec_line,
                        message: unknown_stage_msg(ref_stage, &known_names),
                    });
                } else if !optional
                    && can_reach_without(&resolved_start, &st.name, ref_stage, &stage_map)
                {
                    problems.push(FlowProblem {
                        severity: "error".to_string(),
                        line: sec_line,
                        message: format!(
                            "A value read too early: `{{{{{clean}}}}}` in `{}` can run before `{ref_stage}`; write `{{{{{clean}?}}}}`.",
                            st.name
                        ),
                    });
                }
            } else {
                problems.push(FlowProblem {
                    severity: "error".to_string(),
                    line: sec_line,
                    message: format!("Unrecognized placeholder `{{{{{expr}}}}}`."),
                });
            }
        }
    }

    let mut agents_set = BTreeSet::new();
    let mut has_script_stage = false;
    for st in &stages {
        match &st.actor {
            FlowActor::Agent(a) => {
                agents_set.insert(a.clone());
            }
            FlowActor::Script(_) => {
                has_script_stage = true;
            }
            _ => {}
        }
    }

    let errors = problems.iter().filter(|p| p.severity == "error").count();
    let warnings = problems.iter().filter(|p| p.severity == "warning").count();
    let final_name = flow_name
        .or(note_heading)
        .unwrap_or_else(|| fallback_title.to_string());

    let parsed = ParsedFlow {
        name: final_name,
        start: resolved_start,
        on_error: on_error.map(|(s, _)| s),
        on_abort: on_abort.map(|(s, _)| s),
        stages,
        uses_input,
        has_script_stage,
    };

    FlowCheckReport {
        ready: errors == 0,
        errors,
        warnings,
        stages: known_names,
        agents: agents_set.into_iter().collect(),
        problems,
        flow: Some(parsed),
        fatal_error: None,
        exit_code: if errors == 0 { 0 } else { 1 },
    }
}

pub fn interpolate_flow_prompt(
    template: &str,
    input: Option<&str>,
    outputs: &BTreeMap<String, String>,
    outcomes: &BTreeMap<String, String>,
) -> String {
    let regex_tpl = regex::Regex::new(r"\{\{\s*([^}]+?)\s*\}\}").unwrap();
    regex_tpl
        .replace_all(template, |caps: &regex::Captures| {
            let expr = caps[1].trim();
            if expr == "input" {
                return input.unwrap_or("").to_string();
            }
            let clean = expr.trim_end_matches('?');
            if let Some((st, field)) = clean.split_once('.') {
                match field {
                    "output" => outputs.get(st).cloned().unwrap_or_default(),
                    "outcome" => outcomes.get(st).cloned().unwrap_or_default(),
                    _ => String::new(),
                }
            } else {
                String::new()
            }
        })
        .into_owned()
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '#' && !in_quotes {
            return &line[..idx];
        }
    }
    line
}

fn is_valid_stage_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn extract_within_timeout(actor_part: &str) -> Result<(String, Option<u64>), String> {
    let trimmed = actor_part.trim();
    if let Some(idx) = trimmed.rfind("(within ") {
        if trimmed.ends_with(')') {
            let actor = trimmed[..idx].trim().to_string();
            let inside = trimmed[idx + 8..trimmed.len() - 1].trim();
            let parts: Vec<&str> = inside.split_whitespace().collect();
            if parts.len() != 2 {
                return Err(format!("Invalid time limit `(within {inside})`."));
            }
            let num: u64 = parts[0]
                .parse()
                .map_err(|_| format!("Invalid number in `(within {inside})`."))?;
            let mult = match parts[1].to_ascii_lowercase().as_str() {
                "second" | "seconds" | "s" => 1,
                "minute" | "minutes" | "m" => 60,
                "hour" | "hours" | "h" => 3600,
                "day" | "days" | "d" => 86400,
                _ => return Err(format!("Unknown time unit `{}`.", parts[1])),
            };
            let secs = num.saturating_mul(mult);
            if secs == 0 || secs > 7 * 86400 {
                return Err("Stage time limit must be between 1 second and 7 days.".to_string());
            }
            return Ok((actor, Some(secs)));
        }
    }
    Ok((trimmed.to_string(), None))
}

fn parse_actor(raw: &str) -> FlowActor {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("end") {
        return FlowActor::End;
    }
    if s.eq_ignore_ascii_case("ask the person") {
        return FlowActor::AskPerson;
    }
    if s.eq_ignore_ascii_case("notify the person") {
        return FlowActor::NotifyPerson;
    }
    if let Some(rest) = s.strip_prefix("script ") {
        let words = split_words(rest.trim());
        return FlowActor::Script(words);
    }
    if let Some(rest) = s.strip_prefix("agent ") {
        let clean = rest.trim().trim_matches('"').to_string();
        return FlowActor::Agent(clean);
    }
    FlowActor::Agent(s.trim_matches('"').to_string())
}

fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch.is_whitespace() && !in_quotes {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_arrows(ar_text: &str, line_no: usize) -> Result<Vec<FlowArrow>, String> {
    let mut arrows = Vec::new();
    for branch in ar_text.split('|') {
        let b = branch.trim();
        if b.is_empty() {
            return Err("Empty outcome branch after `|`.".to_string());
        }
        let (outcome, rest) = if let Some((oc, tg)) = b.split_once(':') {
            (Some(oc.trim().trim_matches('"').to_string()), tg.trim())
        } else {
            (None, b)
        };
        let (target, max_times, then_stage) = if let Some(p_idx) = rest.find("(at most ") {
            if !rest.ends_with(')') {
                return Err(format!("Unclosed `(at most ...)` limit in `{b}`."));
            }
            let tgt = rest[..p_idx].trim().to_string();
            let inside = rest[p_idx + 9..rest.len() - 1].trim();
            // e.g. "3 times, then escalate" or "3 times"
            let (count_part, then_part) = match inside.split_once(',') {
                Some((c, t)) => (c.trim(), Some(t.trim())),
                None => (inside, None),
            };
            let count_num_str = count_part
                .split_whitespace()
                .next()
                .ok_or_else(|| "Missing trip count in `(at most ...)`.".to_string())?;
            let max_n: u32 = count_num_str
                .parse()
                .map_err(|_| format!("Invalid trip count `{count_num_str}`."))?;
            if max_n == 0 {
                return Err("Trip limit in `(at most ...)` must be >= 1.".to_string());
            }
            let then_st = if let Some(tp) = then_part {
                let st = tp
                    .strip_prefix("then ")
                    .ok_or_else(|| format!("Expected `then <stage>` in `(at most {inside})`."))?;
                Some(st.trim().to_string())
            } else {
                None
            };
            (tgt, Some(max_n), then_st)
        } else {
            (rest.to_string(), None, None)
        };

        if target.is_empty() {
            return Err(format!("Missing target stage in `{b}`."));
        }
        arrows.push(FlowArrow {
            outcome,
            target,
            max_times,
            then_stage,
            line: line_no,
        });
    }
    Ok(arrows)
}

fn detect_cycle<'a>(adj: &BTreeMap<&'a str, Vec<&'a str>>) -> Option<String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Color {
        White,
        Gray,
        Black,
    }
    let mut state: BTreeMap<&str, Color> = adj.keys().map(|k| (*k, Color::White)).collect();

    fn dfs<'a>(
        u: &'a str,
        adj: &BTreeMap<&'a str, Vec<&'a str>>,
        state: &mut BTreeMap<&'a str, Color>,
    ) -> Option<String> {
        state.insert(u, Color::Gray);
        if let Some(neighbors) = adj.get(u) {
            for &v in neighbors {
                match state.get(v).copied().unwrap_or(Color::Black) {
                    Color::Gray => return Some(v.to_string()),
                    Color::White => {
                        if let Some(hit) = dfs(v, adj, state) {
                            return Some(hit);
                        }
                    }
                    Color::Black => {}
                }
            }
        }
        state.insert(u, Color::Black);
        None
    }

    for &node in adj.keys() {
        if state.get(node) == Some(&Color::White) {
            if let Some(hit) = dfs(node, adj, &mut state) {
                return Some(hit);
            }
        }
    }
    None
}

fn can_reach_without(
    start: &str,
    goal: &str,
    avoid: &str,
    stages: &BTreeMap<&str, &FlowStageDef>,
) -> bool {
    if start == avoid {
        return false;
    }
    if start == goal {
        return true;
    }
    let mut visited = BTreeSet::new();
    let mut q = VecDeque::new();
    visited.insert(start);
    q.push_back(start);
    while let Some(curr) = q.pop_front() {
        if curr == goal {
            return true;
        }
        if let Some(st) = stages.get(curr) {
            for ar in &st.arrows {
                let next = ar.target.as_str();
                if next != avoid && stages.contains_key(next) && visited.insert(next) {
                    q.push_back(next);
                }
                if let Some(ref th) = ar.then_stage {
                    let th_s = th.as_str();
                    if th_s != avoid && stages.contains_key(th_s) && visited.insert(th_s) {
                        q.push_back(th_s);
                    }
                }
            }
        }
    }
    false
}

fn unknown_stage_msg(unknown: &str, candidates: &[String]) -> String {
    let mut best: Option<(&str, usize)> = None;
    for c in candidates {
        let d = levenshtein(unknown, c);
        if d <= 2 {
            if best.map(|(_, bd)| d < bd).unwrap_or(true) {
                best = Some((c.as_str(), d));
            }
        }
    }
    if let Some((sugg, _)) = best {
        format!("Unknown stage `{unknown}`. Did you mean `{sugg}`?")
    } else {
        format!("Unknown stage `{unknown}`.")
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let mut dp: Vec<usize> = (0..=bc.len()).collect();
    for (i, &ca) in ac.iter().enumerate() {
        let mut prev = dp[0];
        dp[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let tmp = dp[j + 1];
            let cost = usize::from(ca != cb);
            dp[j + 1] = (dp[j + 1] + 1).min(dp[j] + 1).min(prev + cost);
            prev = tmp;
        }
    }
    dp[bc.len()]
}
