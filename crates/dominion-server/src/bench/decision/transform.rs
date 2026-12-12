//! Counterfactuals: a case with another revision of the playbook's files, without its
//! thinking or prose, without analyst notes, or with text replaced.

use super::capture::{ANALYST_PATTERN, PLAYBOOK_REPO};
use super::ir::{DecisionCase, ToolCall};
use crate::bench::playbook::{Snapshot, playbook_path};
use regex::Regex;
use serde_json::{Map, Value, json};

/// Replaces the Markdown section under `heading` (through the next heading of its level
/// or above, or the first of `stop_markers`, which stays) with `replacement`.
pub fn replace_section(
    text: &str,
    heading: &str,
    replacement: &str,
    stop_markers: &[String],
) -> Option<String> {
    let needle = heading.trim();
    let found = Regex::new(&format!(r"(?m)^{}\s*$", regex::escape(needle)))
        .ok()?
        .find(text)?;
    let after = found.end();
    let level = needle.len() - needle.trim_start_matches('#').len();
    let mut end = text.len();
    if level > 0 {
        let next = Regex::new(&format!(r"(?m)^#{{1,{level}}}\s+")).ok()?;
        if let Some(m) = next.find(&text[after..]) {
            end = end.min(after + m.start());
        }
    }
    for marker in stop_markers.iter().filter(|m| !m.is_empty()) {
        if let Some(pos) = text[after..].find(marker.as_str()) {
            end = end.min(after + pos);
        }
    }
    let suffix = &text[end..];
    // The section's own gap before what follows stays: a blank line before the next
    // heading, the space before a marker mid-line (Antigravity's tool names).
    let removed = &text[found.start()..end];
    let gap = &removed[removed.trim_end().len()..];
    let sep = match (suffix.chars().next(), gap.is_empty()) {
        (None, _) => "",
        (Some(_), false) => gap,
        (Some(c), true) if c.is_whitespace() => "",
        (Some(_), true) => " ",
    };
    Some(format!(
        "{}{}{sep}{suffix}",
        &text[..found.start()],
        replacement.trim()
    ))
}

fn call_arguments<'a>(case: &'a DecisionCase, id: &str) -> Option<&'a Map<String, Value>> {
    (case.context.messages.iter())
        .flat_map(|m| &m.tool_calls)
        .find(|c: &&ToolCall| c.id == id)
        .map(|c| &c.arguments)
}

fn line_arg(args: &Map<String, Value>, keys: &[&str]) -> Option<usize> {
    keys.iter()
        .find_map(|k| args.get(*k)?.as_u64())
        .map(|n| n as usize)
}

/// A read of `path` made again from `snapshot`, with the lines the original call read:
/// the direct agents' `read_file` by the tool itself, Antigravity's `StartLine` and
/// `EndLine`, Claude's `offset` and `limit`. An error is what the reader would say.
fn reread(
    snapshot: &Snapshot,
    path: &str,
    args: &Map<String, Value>,
    direct: bool,
) -> Result<String, String> {
    if direct {
        let mut call = json!({"path": path});
        for key in ["offset", "limit"] {
            if let Some(v) = args.get(key) {
                call[key] = v.clone();
            }
        }
        return crate::runner::direct::read_file(&snapshot.dir, &call);
    }
    let content = std::fs::read_to_string(snapshot.dir.join(path))
        .map_err(|_| format!("{path}: no such file in the playbook"))?;
    let start = line_arg(args, &["StartLine", "offset"]);
    let end = line_arg(args, &["EndLine"])
        .or_else(|| line_arg(args, &["limit"]).map(|limit| start.unwrap_or(1).max(1) + limit - 1));
    if start.is_none() && end.is_none() {
        return Ok(content);
    }
    let first = start.unwrap_or(1).max(1) - 1;
    let last = end.unwrap_or(usize::MAX);
    Ok(content
        .lines()
        .skip(first)
        .take(last.saturating_sub(first))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// The case with its playbook files (system sections and file reads) as `snapshot` has
/// them, and what was patched.
pub fn patch_playbook(
    case: &DecisionCase,
    snapshot: &Snapshot,
) -> Result<(DecisionCase, Vec<String>), String> {
    let mut patched = case.clone();
    let mut applied = vec![];
    let label = &snapshot.label;
    let context = &mut patched.context;
    for file in context
        .system_refs
        .iter_mut()
        .filter(|r| r.repo == PLAYBOOK_REPO)
    {
        file.path = playbook_path(&file.path).unwrap_or_else(|| file.path.clone());
        let content = snapshot.read(&file.path)?;
        let Some(section) = &file.section else {
            context.system = content;
            applied.push(format!("system <- {}@{label}", file.path));
            continue;
        };
        if let Some(system) =
            replace_section(&context.system, section, &content, &file.stop_markers)
        {
            context.system = system;
            applied.push(format!("system[{section}] <- {}@{label}", file.path));
        }
        // Some runners (Antigravity) also give the brief in the first message.
        for (i, message) in context.messages.iter_mut().enumerate() {
            if message.role == "user"
                && message.content.contains(section.as_str())
                && let Some(text) =
                    replace_section(&message.content, section, &content, &file.stop_markers)
            {
                message.content = text;
                applied.push(format!("messages[{i}][{section}] <- {}@{label}", file.path));
            }
        }
    }
    let direct = case.meta.metadata["source_runner"] == "direct";
    for i in 0..patched.context.messages.len() {
        for j in 0..patched.context.messages[i].tool_results.len() {
            let result = &patched.context.messages[i].tool_results[j];
            let Some(file) = result.file_ref.clone().filter(|r| r.repo == PLAYBOOK_REPO) else {
                continue;
            };
            let path = playbook_path(&file.path).unwrap_or(file.path);
            let args = call_arguments(case, &result.call_id)
                .cloned()
                .unwrap_or_default();
            let read = reread(snapshot, &path, &args, direct);
            let result = &mut patched.context.messages[i].tool_results[j];
            let missing = if read.is_err() { " (missing)" } else { "" };
            applied.push(format!(
                "messages[{i}].tool_result({}) <- {path}@{label}{missing}",
                result.name
            ));
            // A file the revision lacks is read as the direct agents' tool reports it.
            result.ok = read.is_ok();
            result.content = read.unwrap_or_else(|e| format!("ERROR: {e}"));
            if let Some(file) = &mut result.file_ref {
                file.path = path;
            }
        }
    }
    Ok((patched, applied))
}

pub fn strip_thinking(case: &DecisionCase) -> DecisionCase {
    let mut out = case.clone();
    for message in &mut out.context.messages {
        message.thinking = None;
    }
    out
}

pub fn strip_prose(case: &DecisionCase) -> DecisionCase {
    let mut out = case.clone();
    for message in out
        .context
        .messages
        .iter_mut()
        .filter(|m| m.role == "assistant")
    {
        message.content.clear();
    }
    out
}

/// The case without the lines of user messages and tool results that match `pattern`,
/// and how many there were.
pub fn strip_matching_lines(
    case: &DecisionCase,
    pattern: &str,
) -> Result<(DecisionCase, usize), String> {
    let rx = Regex::new(pattern).map_err(|e| e.to_string())?;
    let mut out = case.clone();
    let mut removed = 0;
    let mut filter = |text: &mut String| {
        let kept: Vec<&str> = text.lines().filter(|l| !rx.is_match(l)).collect();
        let gone = text.lines().count() - kept.len();
        if gone > 0 {
            removed += gone;
            *text = kept.join("\n");
        }
    };
    for message in &mut out.context.messages {
        if message.role == "user" {
            filter(&mut message.content);
        }
        for result in &mut message.tool_results {
            filter(&mut result.content);
        }
    }
    Ok((out, removed))
}

pub fn strip_analyst_notes(case: &DecisionCase) -> (DecisionCase, usize) {
    strip_matching_lines(case, ANALYST_PATTERN).expect("analyst pattern")
}

/// The case with `old` replaced by `new` in its system prompt, messages and tool
/// results, and how many times.
pub fn replace_text(case: &DecisionCase, old: &str, new: &str) -> (DecisionCase, usize) {
    let mut out = case.clone();
    if old.is_empty() {
        return (out, 0);
    }
    let mut count = 0;
    let mut swap = |text: &mut String| {
        let n = text.matches(old).count();
        if n > 0 {
            count += n;
            *text = text.replace(old, new);
        }
    };
    swap(&mut out.context.system);
    for message in &mut out.context.messages {
        swap(&mut message.content);
        for result in &mut message.tool_results {
            swap(&mut result.content);
        }
    }
    (out, count)
}

/// The prefix as one prompt, for CLIs that take a single message.
pub fn transcript_prompt(case: &DecisionCase, instruction: &str, include_thinking: bool) -> String {
    let mut parts = vec![];
    let result = |r: &super::ir::ToolResult| {
        let status = if r.ok { "" } else { " [ERROR]" };
        format!(
            "--- TOOL RESULT ({}{status}) ---\n{}",
            r.name,
            r.content.trim()
        )
    };
    for (i, message) in case.context.messages.iter().enumerate() {
        if i == 0 && message.role == "user" && message.tool_results.is_empty() {
            parts.push(message.content.trim().to_string());
            continue;
        }
        match message.role.as_str() {
            "user" => {
                if !message.content.is_empty() {
                    parts.push(format!("--- USER ---\n{}", message.content.trim()));
                }
                parts.extend(message.tool_results.iter().map(result));
            }
            "assistant" => {
                let mut blocks = vec![];
                if include_thinking && let Some(thinking) = &message.thinking {
                    blocks.push(format!("<thinking>\n{}\n</thinking>", thinking.trim()));
                }
                if !message.content.is_empty() {
                    blocks.push(message.content.trim().to_string());
                }
                for call in &message.tool_calls {
                    blocks.push(format!(
                        "[tool_call: {}({})]",
                        call.name,
                        Value::Object(call.arguments.clone())
                    ));
                }
                if !blocks.is_empty() {
                    parts.push(format!(
                        "--- ASSISTANT (PRIOR TURN) ---\n{}",
                        blocks.join("\n")
                    ));
                }
            }
            "tool" => parts.extend(message.tool_results.iter().map(result)),
            _ => {}
        }
    }
    parts.push(format!(
        "--- NEXT DECISION (YOUR TURN NOW) ---\n{}",
        instruction.trim()
    ));
    parts.join("\n\n")
}

/// The live brief's rule against answering in text, turned around for a replay that
/// answers in JSON.
pub fn single_shot(system: &str) -> String {
    system.replace(
        "Never print a JSON action in place of calling a tool.",
        "In this offline single-decision replay, output the chosen action as a single JSON object matching the required schema.",
    )
}

/// A unified diff of the system prompt, from `before` to `after`.
pub fn system_diff(before: &DecisionCase, after: &DecisionCase) -> Result<String, String> {
    if before.context.system == after.context.system {
        return Ok(String::new());
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    for (name, text) in [
        ("original", &before.context.system),
        ("patched", &after.context.system),
    ] {
        std::fs::create_dir(dir.path().join(name)).map_err(|e| e.to_string())?;
        std::fs::write(dir.path().join(name).join("system"), text).map_err(|e| e.to_string())?;
    }
    let out = std::process::Command::new("git")
        .current_dir(dir.path())
        .args([
            "diff",
            "--no-index",
            "--no-color",
            "-U2",
            "original/system",
            "patched/system",
        ])
        .output()
        .map_err(|e| format!("running git diff: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .skip_while(|l| !l.starts_with("--- "))
        .map(|l| match l.strip_prefix("@@ ") {
            // Without the function context git adds after a hunk's range.
            Some(rest) => format!("@@ {} @@", rest.split(" @@").next().unwrap_or(rest)),
            None => l
                .replacen("--- a/", "--- ", 1)
                .replacen("+++ b/", "+++ ", 1),
        })
        .collect::<Vec<_>>()
        .join("\n"))
}
