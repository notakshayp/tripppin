//! Skills: tools and instructions a small model loads only when the task needs them, so its
//! prompt carries a few core tools instead of every schema.
//!
//! The built-in skills group the typed tools. People (or the agent) can add their own as
//! `~/.local/share/tripppin/skills/<name>/SKILL.md`: a front matter with `name`, `description`
//! and optionally `tools` (comma separated), then the instructions.

use serde_json::{Value, json};

/// Tools every model always has.
pub const CORE: &[&str] = &[
    "reply",
    "local_ip",
    "exec",
    "job_wait",
    "read_file",
    "write_file",
    "edit_file",
    "plan",
    "done",
    "note",
    "load_skill",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub tools: Vec<String>,
    pub body: String,
}

const BUILTIN: &[(&str, &str, &[&str], &str)] = &[
    (
        "apps",
        "install, remove and open apps (Alpine packages and Flathub)",
        &["pkg_search", "pkg_add", "pkg_remove", "open_app", "store_search", "store_install"],
        "Search first (pkg_search, store_search), then install with pkg_add (Alpine) or store_install (Flathub). \
pkg_add opens the app it installs; open_app opens one already installed.",
    ),
    (
        "web",
        "search the internet, read pages, or hand a research question to a helper",
        &["web_search", "web_read", "research"],
        "Use web_search for facts that may have changed, web_read on a result's URL, research for questions that \
need several searches.",
    ),
    (
        "widgets",
        "create, change, inspect, reload or remove desktop widgets",
        &[
            "widget_create",
            "widget_update",
            "widget_read",
            "widget_reload",
            "widget_logs",
            "widget_remove",
            "widget_list",
        ],
        "Use only these tools for widgets: never write their files or restart their host. widget_create and \
widget_update check their own result and print it: errors, what each source returned, and a preview image path. \
If creation fails, fix the named field and retry widget_create. For an existing widget use widget_update. Run `trip check <name>` in exec to see it when needed \
(exit 0 fine, 1 errors). widget_logs shows errors from the running desktop.\n\
Design for the Tripppin desktop. Use a calm, flat style with the host's warm light/dark surfaces and Inter sans-serif typography. \
Use sentence case, one primary value or action, a short supporting line and 8–12 px gaps. Use small readable labels and big or huge for the primary value. Use mono only for code. Keep layouts responsive to tile dimensions. Avoid nested cards, repeated titles, frames, shadows and decorative badges. \
Use signal for the selected accent, ok for positive readings, warn and bad for problems. Avoid colouring every value. \
Keep content near the top unless the layout benefits from a spacer. Use a clear line_chart for trends. \
Write a declarative widget (JSON, no code) unless you need logic. Example, a clock and disk bar: sources \
[{\"name\":\"t\",\"builtin\":\"time\"},{\"name\":\"d\",\"builtin\":\"disk\",\"every_secs\":60}], ui \
{\"type\":\"col\",\"children\":[{\"type\":\"label\",\"text\":\"$t.hhmm\",\"size\":\"huge\"},{\"type\":\"bar\",\"value\":\"$d.percent\"}]}. \
A source runs one command or one https fetch (host in permissions.net) and returns text or JSON; use \"path\" \
to pick a JSON field and \"format\": \"json\" or \"lines\". A script widget is plain JavaScript in a sandbox: \
render(state, data) returns a ui node. There is NO DOM, DOMParser, document, window, fetch, timers or modules, so \
turn RSS/XML/HTML into data with a command (for example sed or grep in a cmd source, printing one item per line \
with format \"lines\") or a JSON endpoint, then lay the lines out with a list node. Test every command with exec \
first and check its output. Commands must be finite, with no loops, installs or privilege escalation. Set every_secs to a sensible interval, usually 30–60 seconds for system readings and several minutes for web data. Prefer native time, disk, memory and battery sources to shell commands. Avoid unnecessary sources and refreshes. Inspect the returned check and preview once after creating or updating. Correct reported errors with at most two correction attempts total. If still blocked, explain the issue. Never poll the widget or run a perpetual refresh loop. Reply briefly when the check passes.",
    ),
    (
        "system",
        "system info, files, services, settings (volume, brightness, Wi-Fi), the calendar, switching model",
        &["sys_info", "list_files", "service", "setting", "calendar_add", "model_switch"],
        "Prefer these typed tools over raw commands when one fits.",
    ),
    (
        "agents",
        "hand parts of a big task to sub-agents that work in parallel",
        &["spawn_agent"],
        "spawn_agent starts a sub-agent with its own memory on one self-contained part of the task. Put several \
spawn_agent calls in one reply to run them in parallel (up to 4 at once; a local model takes them in turn). Each prompt \
must say everything the agent needs, because it sees nothing else. Give tools (space separated names) to keep it \
focused, and budget (tokens) for a bigger job. You get back each agent's short summary; check it, then combine them. \
Use sub-agents for independent pieces (research several things, check several folders), not for one quick step.",
    ),
    (
        "tasks",
        "check or stop background jobs, mark a plan step blocked, schedule automations",
        &["job_output", "job_stop", "blocked", "automation"],
        "job_output checks a job without waiting; job_stop ends it; blocked marks a plan step that can't be done; automation adds, lists or removes background automations.",
    ),
];

fn dir() -> std::path::PathBuf {
    crate::paths::data_dir().join("skills")
}

/// Reads a SKILL.md: its front matter and the instructions after it.
pub fn parse(name: &str, text: &str) -> Skill {
    let mut skill =
        Skill { name: name.into(), description: String::new(), tools: Vec::new(), body: text.trim().into() };
    if let Some(rest) = text.trim_start().strip_prefix("---")
        && let Some((head, body)) = rest.split_once("\n---")
    {
        for line in head.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            let v = v.trim().trim_matches('"');
            match k.trim() {
                "name" if !v.is_empty() => skill.name = v.into(),
                "description" => skill.description = v.into(),
                "tools" => skill.tools = v.split([',', ' ']).filter(|t| !t.is_empty()).map(String::from).collect(),
                _ => {}
            }
        }
        skill.body = body.trim().into();
    }
    skill
}

/// The built-in skills, then the person's own (a name they reuse replaces the built-in).
pub fn all() -> Vec<Skill> {
    let mut out: Vec<Skill> = BUILTIN
        .iter()
        .map(|(n, d, t, b)| Skill {
            name: n.to_string(),
            description: d.to_string(),
            tools: t.iter().map(|s| s.to_string()).collect(),
            body: b.to_string(),
        })
        .collect();
    let mut own: Vec<Skill> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(e.path().join("SKILL.md")).ok()?;
            Some(parse(&name, &text))
        })
        .collect();
    own.sort_by(|a, b| a.name.cmp(&b.name));
    for s in own {
        out.retain(|b| b.name != s.name);
        out.push(s);
    }
    out
}

pub fn find(name: &str) -> Option<Skill> {
    let want = name.trim().to_lowercase();
    all().into_iter().find(|s| s.name.to_lowercase() == want)
}

/// The skill holding `tool`, if any.
pub fn of_tool(tool: &str) -> Option<String> {
    all().into_iter().find(|s| s.tools.iter().any(|t| t == tool)).map(|s| s.name)
}

/// The `load_skill` schema, listing what can be loaded.
pub fn schema() -> Value {
    let list: Vec<String> = all().iter().map(|s| format!("{}: {}", s.name, s.description)).collect();
    json!({
        "type": "function",
        "function": {
            "name": "load_skill",
            "description": format!("Load a skill: its tools and how to use them, for the rest of this chat. Skills: {}.", list.join("; ")),
            "parameters": {
                "type": "object",
                "properties": { "name": { "type": "string", "description": "The skill's name." } },
                "required": ["name"]
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_skill_file() {
        let s = parse("x", "---\nname: deploy\ndescription: ship it\ntools: exec, web_read\n---\nRun make.\n");
        assert_eq!(s.name, "deploy");
        assert_eq!(s.description, "ship it");
        assert_eq!(s.tools, ["exec", "web_read"]);
        assert_eq!(s.body, "Run make.");
        assert_eq!(parse("plain", "Just text.").body, "Just text.");
    }

    #[test]
    fn every_tool_is_core_or_in_a_skill() {
        let mut names: Vec<String> = crate::agent::tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().into())
            .collect();
        names.retain(|n| !CORE.contains(&n.as_str()));
        for n in names {
            assert!(of_tool(&n).is_some(), "{n} is in no skill");
        }
    }
}
