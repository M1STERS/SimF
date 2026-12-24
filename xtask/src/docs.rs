//! `cargo xtask check-docs`: every relative link of the repository's Markdown files
//! leads somewhere, and every `#anchor` names a heading.
//!
//! Neither mdBook nor GitHub reports a link to a heading that does not exist: the
//! link just opens the page at its top. Anchors are derived from headings as both
//! derive them: lowercased, spaces become `-`, and punctuation other than `-` and `_`
//! is dropped; a repeated heading gets `-1`, `-2`... Links to other sites are not
//! checked.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// The Markdown files checked, relative to the repository root.
const FILES: &[&str] = &[
    "README.md",
    "CONTRIBUTING.md",
    "AGENTS.md",
    "library/third-party/README.md",
];

/// The book's pages.
const BOOK: &str = "docs/src";

/// Every problem found: a link to a file that does not exist or to a heading that does
/// not exist, or a page of the book that `SUMMARY.md` does not list.
pub fn check(root: &Path) -> Vec<String> {
    let mut files: Vec<PathBuf> = FILES.iter().map(|f| root.join(f)).collect();
    let mut pages: Vec<PathBuf> = std::fs::read_dir(root.join(BOOK))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "md"))
                .collect()
        })
        .unwrap_or_default();
    pages.sort();
    files.extend(pages.iter().cloned());

    let mut problems = Vec::new();
    let mut anchors: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            problems.push(format!("{}: cannot be read", shown(root, file)));
            continue;
        };
        for (line, target) in links(&text) {
            let (path, anchor) = target.split_once('#').unwrap_or((target.as_str(), ""));
            let resolved = if path.is_empty() {
                file.clone()
            } else {
                normalize(&file.parent().unwrap_or(root).join(path))
            };
            let at = format!("{} line {line}: `{target}`", shown(root, file));
            if !resolved.exists() {
                problems.push(format!("{at}: there is no {}", shown(root, &resolved)));
                continue;
            }
            if anchor.is_empty() || resolved.extension().is_none_or(|e| e != "md") {
                continue;
            }
            let known = anchors.entry(resolved.clone()).or_insert_with(|| {
                std::fs::read_to_string(&resolved)
                    .map(|t| headings(&t))
                    .unwrap_or_default()
            });
            if !known.iter().any(|a| a == anchor) {
                problems.push(format!(
                    "{at}: {} has no heading `#{anchor}`",
                    shown(root, &resolved)
                ));
            }
        }
    }

    // mdBook builds only the pages SUMMARY.md lists.
    let summary = std::fs::read_to_string(root.join(BOOK).join("SUMMARY.md")).unwrap_or_default();
    let listed: Vec<String> = links(&summary).into_iter().map(|(_, t)| t).collect();
    for page in &pages {
        let name = page.file_name().unwrap_or_default().to_string_lossy();
        if name != "SUMMARY.md" && !listed.iter().any(|l| *l == name) {
            problems.push(format!(
                "{}: not listed in {BOOK}/SUMMARY.md",
                shown(root, page)
            ));
        }
    }
    problems
}

/// `path` relative to `root`, with forward slashes, for messages.
fn shown(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// `path` with its `.` and `..` components resolved.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The targets of the relative links `[text](target)` and `href="target"`, and of the
/// pictures `src="target"`, in `text`, with their lines,
/// outside code blocks and code spans.
fn links(text: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut fenced = false;
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let line = without_code_spans(line);
        let mut rest = line.as_str();
        while let Some(start) = rest.find("](") {
            let after = &rest[start + 2..];
            let Some(end) = after.find(')') else { break };
            let target = after[..end].trim();
            let external = target.contains("://") || target.starts_with("mailto:");
            if !target.is_empty() && !external {
                found.push((index + 1, target.to_string()));
            }
            rest = &after[end..];
        }
        // The README's links and pictures in HTML.
        for attribute in ["href=\"", "src=\""] {
            for after in line.split(attribute).skip(1) {
                let target = after.split('"').next().unwrap_or("").trim();
                let external = target.contains("://") || target.starts_with("mailto:");
                if !target.is_empty() && !external {
                    found.push((index + 1, target.to_string()));
                }
            }
        }
    }
    found
}

/// `line` with its code spans (`` `...` ``) removed.
fn without_code_spans(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '`' {
            out.push(c);
            continue;
        }
        // A span opened by n backticks ends at the next run of n.
        let mut ticks = 1;
        while chars.peek() == Some(&'`') {
            chars.next();
            ticks += 1;
        }
        let mut run = 0;
        for c in chars.by_ref() {
            if c == '`' {
                run += 1;
                if run == ticks {
                    break;
                }
            } else {
                run = 0;
            }
        }
    }
    out
}

/// The anchors of the headings of `text`, as mdBook and GitHub make them.
fn headings(text: &str) -> Vec<String> {
    let mut anchors: Vec<String> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let Some(title) = line.strip_prefix('#') else {
            continue;
        };
        if fenced {
            continue;
        }
        let title = title.trim_start_matches('#');
        if !title.starts_with(' ') {
            continue;
        }
        let base = anchor(&visible(title.trim().trim_end_matches('#').trim()));
        let mut id = base.clone();
        let mut n = 1;
        while anchors.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        anchors.push(id);
    }
    anchors
}

/// The text of a heading as shown: without backticks, and links as their text.
fn visible(title: &str) -> String {
    let mut out = String::new();
    let mut rest = title;
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after
            .find("](")
            .and_then(|mid| after[mid + 2..].find(')').map(|end| (mid, mid + 2 + end)))
        {
            Some((mid, end)) => {
                out.push_str(&after[..mid]);
                rest = &after[end + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace('`', "")
}

fn anchor(text: &str) -> String {
    text.chars()
        .filter_map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c.to_lowercase().next().unwrap_or(c))
            } else if c.is_whitespace() {
                Some('-')
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_are_made_as_mdbook_and_github_make_them() {
        let text = "# Title\n## The `[state]` and `[[when]]` tables\n### `ntc`: thermistor\n\
                    ## Memory: states and rules\n## Title\n```\n# not a heading\n```\n\
                    ## A [link](x.md) inside\n#nospace\n";
        assert_eq!(
            headings(text),
            [
                "title",
                "the-state-and-when-tables",
                "ntc-thermistor",
                "memory-states-and-rules",
                "title-1",
                "a-link-inside"
            ]
        );
    }

    #[test]
    fn links_are_found_outside_code() {
        let text = "See [a](a.md#x) and [b](https://example.com).\n`[c](c.md)` and \
                    ``[d](d.md)``\n```\n[e](e.md)\n```\n[f](#g) [h](h.md)\n";
        assert_eq!(
            links(text),
            [
                (1, "a.md#x".to_string()),
                (6, "#g".to_string()),
                (6, "h.md".to_string())
            ]
        );
    }

    /// The front page is partly HTML, because Markdown cannot centre or size a picture.
    #[test]
    fn links_in_html_are_found() {
        let text = "<a href=\"a.md\"><img src=\"i.png\" width=\"9\"></a>\n`<a href=\"b.md\">`\n";
        assert_eq!(
            links(text),
            [(1, "a.md".to_string()), (1, "i.png".to_string())]
        );
    }

    /// The repository's own documentation.
    #[test]
    fn every_link_of_the_documentation_resolves() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let problems = check(&normalize(&root));
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
