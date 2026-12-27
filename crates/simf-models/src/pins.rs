//! What the pins of a model are, from the drawing that old models have in the comments above
//! their `.subckt` line, whose nodes are only numbers:
//!
//! ```text
//! * connections:   non-inverting input
//! *                |  inverting input
//! *                |  |  output
//! *                |  |  |
//! .subckt AMP      1  2  28
//! ```

use std::collections::HashMap;

/// The longest name of a pin made of a label no one has a short name for: a longer one does
/// not fit in the part's box.
const LONGEST: usize = 12;

/// The comments right above each `.subckt` of a file.
pub(crate) struct Drawings<'a> {
    /// By lowercased name; `None` if the file has several of the name.
    above: HashMap<String, Option<Vec<&'a str>>>,
}

impl<'a> Drawings<'a> {
    pub fn read(text: &'a str) -> Self {
        let mut above = HashMap::new();
        let mut comments = Vec::new();
        for line in text.lines().map(str::trim) {
            if let Some(comment) = line.strip_prefix('*') {
                comments.push(comment.trim());
                continue;
            }
            if line.is_empty() {
                continue;
            }
            let mut words = line.split_whitespace();
            if words
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case(".subckt"))
                && let Some(name) = words.next()
            {
                above
                    .entry(name.to_ascii_lowercase())
                    .and_modify(|c| *c = None)
                    .or_insert_with(|| Some(std::mem::take(&mut comments)));
            }
            comments.clear();
        }
        Self { above }
    }

    /// Names for the `nodes` of the subcircuit `name`, from its drawing; a node keeps its own
    /// if its label gives none. `None` unless the nodes are numbers and the drawing has a
    /// label for each, in order: a name in the wrong place is worse than a number.
    pub fn names(&self, name: &str, nodes: &[String]) -> Option<Vec<String>> {
        let numbers = |n: &String| n.chars().all(|c| c.is_ascii_digit());
        if nodes.len() < 2 || !nodes.iter().all(numbers) {
            return None;
        }
        let comments = self.above.get(&name.to_ascii_lowercase())?.as_ref()?;
        let mut lines = comments.iter().rev().copied().peekable();
        // Under the last label, only bars: one for each node.
        while let Some((bars, "")) = lines.peek().map(|l| label(l)) {
            if bars != 0 && bars != nodes.len() {
                return None;
            }
            lines.next();
        }
        let mut names = Vec::new();
        for (k, node) in nodes.iter().enumerate().rev() {
            let (bars, mut text) = label(lines.next()?);
            if k == 0 {
                // After "connections:".
                text = text.rsplit(':').next().unwrap_or(text).trim();
            }
            if bars != k || text.is_empty() {
                return None;
            }
            names.push(pin(text).unwrap_or_else(|| node.clone()));
        }
        names.reverse();
        Some(names)
    }
}

/// How many bars a line of a drawing starts with, and what it says after them.
fn label(line: &str) -> (usize, &str) {
    let text = line.trim_start_matches(|c: char| c == '|' || c.is_whitespace());
    let bars = &line[..line.len() - text.len()];
    (bars.matches('|').count(), text)
}

/// The name of a pin that a drawing labels `text`: the same names as SimF's own op amps use,
/// or the label itself.
fn pin(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let short = match words.join(" ").as_str() {
        "non inverting input" | "noninverting input" => "inp",
        "inverting input" => "inn",
        "positive power supply" | "positive supply" => "vcc",
        "negative power supply" | "negative supply" => "vee",
        "output" | "open collector output" => "out",
        "ground" => "gnd",
        _ => {
            let name = words.join("_");
            return (name.len() <= LONGEST && name.starts_with(|c: char| c.is_ascii_alphabetic()))
                .then_some(name);
        }
    };
    Some(short.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Option<Vec<String>> {
        let line = text.lines().last().unwrap();
        let mut words = line.split_whitespace().skip(1).map(str::to_string);
        let name = words.next().unwrap();
        Drawings::read(text).names(&name, &words.collect::<Vec<_>>())
    }

    #[test]
    fn a_drawing_names_the_pins() {
        let amp = "\
* some amplifier
* connections:   Non-Inverting Input
*                | inverting input
*                | | positive power supply
*                | | | negative power supply
*                | | | | output
*                | | | | | compensation
*                | | | | | | frequency compensation
*                | | | | | | |

.SUBCKT AMP      1 2 99 50 28 7 8";
        let expected = ["inp", "inn", "vcc", "vee", "out", "compensation", "8"];
        assert_eq!(names(amp).unwrap(), expected);
        // Without the line of bars, and with the heading on a line of its own.
        let short = "* connections:\n* ground\n* | output\n.subckt A 1 2";
        assert_eq!(names(short).unwrap(), ["gnd", "out"]);
    }

    /// Whatever does not fit the nodes one by one is left: the pins keep their numbers.
    #[test]
    fn an_unclear_drawing_names_nothing() {
        for (why, text) in [
            ("none", "* an amplifier\n.subckt A 1 2 3"),
            (
                "a label less",
                "* c: input\n* | output\n* | |\n.subckt A 1 2 3",
            ),
            (
                "a label more",
                "* c: input\n* | output\n* | | ground\n.subckt A 1 2",
            ),
            (
                "a line missing",
                "* c: input\n* | | ground\n* | | |\n.subckt A 1 2 3",
            ),
            (
                "from the last to the first",
                "* c: | | ground\n* | output\n* input\n.subckt A 1 2 3",
            ),
            (
                "bars that do not match",
                "* c: input\n* | output\n* | | |\n.subckt A 1 2",
            ),
            (
                "of another circuit",
                "* c: input\n* | output\n* | |\nR1 1 2 1\n.subckt A 1 2",
            ),
            ("names already", "* c: input\n* | output\n.subckt A VI 2"),
            (
                "two of the name",
                "* c: input\n* | output\n.subckt A 1 2\n.ends\n.subckt A 1 2",
            ),
        ] {
            assert_eq!(names(text), None, "{why}");
        }
    }
}
