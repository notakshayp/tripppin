//! Code colours for Ask's code blocks: syntect's grammars (pure-Rust regex, no themes), with
//! each scope sorted into a few tones that the palette colours, so code follows light and dark.
//! Diffs get their own pass: removed lines red, added lines green.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Comment,
    String,
    Keyword,
    Number,
    Function,
    Type,
    /// A diff's hunk header or file names.
    Meta,
    Added,
    Removed,
}

/// A block's lines, each a run of (tone, text).
pub type Lines = Arc<Vec<Vec<(Tone, String)>>>;

/// Past this a block is shown plain: colouring it would cost more than it gives.
const MAX_CHARS: usize = 60_000;
/// Blocks kept coloured; the view asks again every frame, so the work is done once.
const CACHE: usize = 64;

fn syntaxes() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// `code` coloured as `lang` (a fence tag like `rust`, `py`, `sh` or `diff`), or as what it looks
/// like when there is no tag.
pub fn highlight(lang: Option<&str>, code: &str) -> Lines {
    static CACHED: OnceLock<Mutex<HashMap<u64, Lines>>> = OnceLock::new();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (lang, code).hash(&mut h);
    let key = h.finish();
    let cache = CACHED.get_or_init(Default::default);
    if let Some(l) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return l;
    }
    let lines = Arc::new(colour(lang.map(str::trim).filter(|l| !l.is_empty()), code));
    if let Ok(mut c) = cache.lock() {
        if c.len() >= CACHE {
            c.clear();
        }
        c.insert(key, lines.clone());
    }
    lines
}

fn plain(code: &str) -> Vec<Vec<(Tone, String)>> {
    code.lines().map(|l| vec![(Tone::Plain, l.to_string())]).collect()
}

fn colour(lang: Option<&str>, code: &str) -> Vec<Vec<(Tone, String)>> {
    if is_diff(lang, code) {
        return diff(code);
    }
    if code.len() > MAX_CHARS {
        return plain(code);
    }
    let ss = syntaxes();
    let Some(syntax) = find(ss, lang, code) else { return plain(code) };
    runs_for(ss, syntax, code.lines()).unwrap_or_else(|| plain(code))
}

/// Each line as runs of tones, parsed in order as one file.
fn runs_for<'l>(
    ss: &SyntaxSet,
    syntax: &SyntaxReference,
    lines: impl Iterator<Item = &'l str>,
) -> Option<Vec<Vec<(Tone, String)>>> {
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut out = Vec::new();
    for line in lines {
        let with_nl = format!("{line}\n");
        let ops = state.parse_line(&with_nl, ss).ok()?;
        let mut runs: Vec<(Tone, String)> = Vec::new();
        let mut at = 0;
        let push = |tone: Tone, s: &str, runs: &mut Vec<(Tone, String)>| {
            let s = s.trim_end_matches('\n');
            if s.is_empty() {
                return;
            }
            match runs.last_mut() {
                Some((t, text)) if *t == tone => text.push_str(s),
                _ => runs.push((tone, s.to_string())),
            }
        };
        for (pos, op) in ops {
            let pos = pos.min(with_nl.len());
            if pos > at {
                push(tone_of(&stack), &with_nl[at..pos], &mut runs);
                at = pos;
            }
            stack.apply(&op).ok()?;
        }
        push(tone_of(&stack), &with_nl[at..], &mut runs);
        out.push(runs);
    }
    Some(out)
}

/// What a line of a diff is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// `diff`, `index`, `---` and `+++`: which files.
    File,
    /// `@@ -a,b +c,d @@`: where the next lines sit.
    Hunk,
    Context,
    Added,
    Removed,
}

/// One line of a diff, as GitHub shows it: its line numbers on each side and its text (without
/// the +, - or space in front) in syntax colours.
#[derive(Clone, Debug)]
pub struct DiffLine {
    pub change: Change,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub runs: Vec<(Tone, String)>,
}

/// A diff laid out line by line, its code coloured by the language of the file it changes (from
/// the `+++` name), or `None` when `code` isn't a diff.
pub fn diff_lines(lang: Option<&str>, code: &str) -> Option<Arc<Vec<DiffLine>>> {
    static CACHED: OnceLock<Mutex<HashMap<u64, Arc<Vec<DiffLine>>>>> = OnceLock::new();
    if !is_diff(lang.map(str::trim).filter(|l| !l.is_empty()), code) {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    code.hash(&mut h);
    let key = h.finish();
    let cache = CACHED.get_or_init(Default::default);
    if let Some(l) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return Some(l);
    }
    let lines = Arc::new(lay_out_diff(code));
    if let Ok(mut c) = cache.lock() {
        if c.len() >= CACHE {
            c.clear();
        }
        c.insert(key, lines.clone());
    }
    Some(lines)
}

fn lay_out_diff(code: &str) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let (mut old, mut new) = (1u32, 1u32);
    for l in code.lines() {
        let line = |change, old, new, text: &str| DiffLine { change, old, new, runs: vec![(Tone::Plain, text.into())] };
        if l.starts_with("diff ") || l.starts_with("index ") || l.starts_with("--- ") || l.starts_with("+++ ") {
            out.push(line(Change::File, None, None, l));
        } else if l.starts_with("@@") {
            // @@ -12,7 +12,8 @@ heading
            let mut nums = l.split_whitespace().skip(1);
            let start = |w: Option<&str>| w.and_then(|w| w[1..].split(',').next()?.parse::<u32>().ok());
            old = start(nums.next()).unwrap_or(1);
            new = start(nums.next()).unwrap_or(1);
            out.push(line(Change::Hunk, None, None, l));
        } else if let Some(rest) = l.strip_prefix('+') {
            out.push(line(Change::Added, None, Some(new), rest));
            new += 1;
        } else if let Some(rest) = l.strip_prefix('-') {
            out.push(line(Change::Removed, Some(old), None, rest));
            old += 1;
        } else {
            out.push(line(Change::Context, Some(old), Some(new), l.strip_prefix(' ').unwrap_or(l)));
            old += 1;
            new += 1;
        }
    }
    // Colour the code by the changed file's language, keeping the tints underneath.
    let ss = syntaxes();
    let ext = code
        .lines()
        .find_map(|l| l.strip_prefix("+++ "))
        .and_then(|f| f.trim().rsplit('.').next())
        .filter(|e| !e.contains('/'));
    if let Some(syntax) = ext.and_then(|e| ss.find_syntax_by_extension(e)).filter(|_| code.len() <= MAX_CHARS) {
        let code_lines: Vec<usize> =
            (0..out.len()).filter(|&i| !matches!(out[i].change, Change::File | Change::Hunk)).collect();
        let texts: Vec<String> = code_lines.iter().map(|&i| out[i].runs[0].1.clone()).collect();
        if let Some(runs) = runs_for(ss, syntax, texts.iter().map(String::as_str)) {
            for (i, r) in code_lines.into_iter().zip(runs) {
                out[i].runs = r;
            }
        }
    }
    out
}

/// The grammar for a fence tag, else by the first line (a shebang, `<?xml`), else by a few tells.
fn find<'a>(ss: &'a SyntaxSet, lang: Option<&str>, code: &str) -> Option<&'a SyntaxReference> {
    if let Some(l) = lang {
        let l = match l.to_lowercase().as_str() {
            "shell" | "console" | "zsh" | "ash" => "bash".to_string(),
            "jsonc" => "json".to_string(),
            "ts" | "typescript" | "tsx" => "js".to_string(),
            "toml" | "ini" | "conf" => "ini".to_string(),
            o => o.to_string(),
        };
        if let Some(s) = ss.find_syntax_by_token(&l) {
            return Some(s);
        }
    }
    if let Some(s) = code.lines().next().and_then(|f| ss.find_syntax_by_first_line(f)) {
        return Some(s);
    }
    let has = |w: &str| code.contains(w);
    let token = if has("fn ") && (has("let ") || has("->") || has("::")) {
        "rs"
    } else if has("def ") || (has("import ") && has(":\n")) {
        "py"
    } else if code.trim_start().starts_with(['{', '[']) && has("\":") {
        "json"
    } else if has("function ") || has("const ") && has("=>") {
        "js"
    } else if code.lines().any(|l| l.starts_with("$ ") || l.starts_with("sudo ") || l.starts_with("doas ")) {
        "bash"
    } else {
        return None;
    };
    ss.find_syntax_by_token(token)
}

fn tone_of(stack: &ScopeStack) -> Tone {
    for scope in stack.as_slice().iter().rev() {
        let s = scope.build_string();
        let starts = |p: &str| s.starts_with(p);
        let tone = if starts("comment") {
            Tone::Comment
        } else if starts("string") {
            Tone::String
        } else if starts("constant.numeric") || starts("constant.language") || starts("constant.character") {
            Tone::Number
        } else if starts("keyword") || starts("storage") {
            Tone::Keyword
        } else if starts("entity.name.function") || starts("support.function") || starts("variable.function") {
            Tone::Function
        } else if starts("entity.name") || starts("support.type") || starts("support.class") {
            Tone::Type
        } else if starts("markup.inserted") {
            Tone::Added
        } else if starts("markup.deleted") {
            Tone::Removed
        } else {
            continue;
        };
        return tone;
    }
    Tone::Plain
}

/// A diff: tagged so, or with no tag and hunk headers or both file lines.
fn is_diff(lang: Option<&str>, code: &str) -> bool {
    match lang.map(str::to_lowercase).as_deref() {
        Some("diff" | "patch" | "udiff") => true,
        Some(_) => false,
        None => {
            code.lines().any(|l| l.starts_with("@@ "))
                || (code.lines().any(|l| l.starts_with("--- ")) && code.lines().any(|l| l.starts_with("+++ ")))
        }
    }
}

fn diff(code: &str) -> Vec<Vec<(Tone, String)>> {
    code.lines()
        .map(|l| {
            let tone = if l.starts_with("+++") || l.starts_with("---") || l.starts_with("@@") || l.starts_with("diff ")
            {
                Tone::Meta
            } else if l.starts_with('+') {
                Tone::Added
            } else if l.starts_with('-') {
                Tone::Removed
            } else {
                Tone::Plain
            };
            vec![(tone, l.to_string())]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tones(lines: &Lines, i: usize) -> Vec<Tone> {
        lines[i].iter().map(|r| r.0).collect()
    }

    #[test]
    fn rust_by_its_tag_gets_keywords_strings_and_comments() {
        let l = highlight(Some("rust"), "fn main() {\n    let s = \"hi\"; // greet\n}");
        assert!(tones(&l, 0).contains(&Tone::Keyword));
        assert!(tones(&l, 1).contains(&Tone::String));
        assert!(tones(&l, 1).contains(&Tone::Comment));
        // Nothing is lost: the runs put back together are the line.
        let back: String = l[1].iter().map(|r| r.1.as_str()).collect();
        assert_eq!(back, "    let s = \"hi\"; // greet");
    }

    #[test]
    fn untagged_code_is_recognised_and_diffs_are_red_and_green() {
        let l = highlight(None, "#!/bin/sh\necho \"hi\"");
        assert!(tones(&l, 1).contains(&Tone::String));
        let d = highlight(None, "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n same");
        assert_eq!(
            d.iter().map(|r| r[0].0).collect::<Vec<_>>(),
            [Tone::Meta, Tone::Meta, Tone::Meta, Tone::Removed, Tone::Added, Tone::Plain]
        );
        assert_eq!(highlight(None, "just words")[0][0].0, Tone::Plain);
    }

    #[test]
    fn diffs_number_both_sides_from_their_hunks() {
        let d = diff_lines(
            Some("diff"),
            "--- a/x.rs\n+++ b/x.rs\n@@ -10,2 +10,2 @@\n let a = 1;\n-let b = 2;\n+let b = 3;",
        )
        .unwrap();
        let rows: Vec<_> = d.iter().map(|l| (l.change, l.old, l.new)).collect();
        assert_eq!(rows[3], (Change::Context, Some(10), Some(10)));
        assert_eq!(rows[4], (Change::Removed, Some(11), None));
        assert_eq!(rows[5], (Change::Added, None, Some(11)));
        // The code keeps its syntax colours.
        assert!(d[5].runs.iter().any(|r| r.0 == Tone::Keyword));
        assert!(diff_lines(Some("rust"), "-x").is_none());
    }
}
