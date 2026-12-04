//! A small line diff for showing why an `equals` failed on an object or
//! array. Written in-house (PLAN.md dependency policy).
//!
//! Both values are pretty-printed in canonical form and compared line by
//! line with a longest-common-subsequence table. Each output line starts
//! with `-` (only in the expected value), `+` (only in the actual value) or
//! a space (in both). Long runs of unchanged lines are shortened to
//! [`CONTEXT`] lines around each change, with `  …` in between.

use serde_json::Value;

use crate::json::to_canonical_string;

/// Unchanged lines kept before and after each change.
const CONTEXT: usize = 2;

/// Inputs longer than this many lines aren't diffed (the table is
/// quadratic); the caller shows `expected` and `found` instead.
const MAX_LINES: usize = 400;

/// A line diff from `expected` to `actual`, or an empty list when either
/// is too long, or when the two print the same.
pub fn json_diff(expected: &Value, actual: &Value) -> Vec<String> {
    let expected_text = to_canonical_string(expected);
    let actual_text = to_canonical_string(actual);
    let old: Vec<&str> = expected_text.lines().collect();
    let new: Vec<&str> = actual_text.lines().collect();
    if old.len() > MAX_LINES || new.len() > MAX_LINES || old == new {
        return Vec::new();
    }
    let lines = diff_lines(&old, &new);
    shorten_unchanged(lines)
}

/// One diff line before shortening: its marker and its text.
type Line = (char, String);

/// The full diff, from a longest-common-subsequence table.
fn diff_lines(old: &[&str], new: &[&str]) -> Vec<Line> {
    let table = lcs_table(old, new);
    let mut lines = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            lines.push((' ', old[i].to_string()));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            lines.push(('-', old[i].to_string()));
            i += 1;
        } else {
            lines.push(('+', new[j].to_string()));
            j += 1;
        }
    }
    for line in &old[i..] {
        lines.push(('-', line.to_string()));
    }
    for line in &new[j..] {
        lines.push(('+', line.to_string()));
    }
    lines
}

/// `table[i][j]` is the length of the longest common subsequence of
/// `old[i..]` and `new[j..]`.
fn lcs_table(old: &[&str], new: &[&str]) -> Vec<Vec<usize>> {
    let mut table = vec![vec![0; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            table[i][j] = if old[i] == new[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    table
}

/// Keeps changed lines plus [`CONTEXT`] unchanged lines around them.
fn shorten_unchanged(lines: Vec<Line>) -> Vec<String> {
    let keep: Vec<bool> = (0..lines.len())
        .map(|index| is_near_change(&lines, index))
        .collect();
    let mut out = Vec::new();
    let mut skipped = false;
    for (index, (marker, text)) in lines.into_iter().enumerate() {
        if keep[index] {
            out.push(format!("{marker}{text}"));
            skipped = false;
        } else if !skipped {
            out.push("  …".to_string());
            skipped = true;
        }
    }
    out
}

/// True if line `index` is a change, or within [`CONTEXT`] lines of one.
fn is_near_change(lines: &[Line], index: usize) -> bool {
    let start = index.saturating_sub(CONTEXT);
    let end = (index + CONTEXT + 1).min(lines.len());
    lines[start..end].iter().any(|(marker, _)| *marker != ' ')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn marks_changed_lines() {
        let diff = json_diff(&json!({"a": 1, "b": 2}), &json!({"a": 1, "b": 3}));
        assert_eq!(
            diff,
            [" {", "   \"a\": 1,", "-  \"b\": 2", "+  \"b\": 3", " }"]
        );
    }

    #[test]
    fn shortens_long_unchanged_runs() {
        let expected = json!([1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let actual = json!([1, 2, 3, 4, 5, 6, 7, 8, 10]);
        let diff = json_diff(&expected, &actual);
        assert_eq!(diff[0], "  …");
        assert!(diff.contains(&"-  9".to_string()));
        assert!(diff.contains(&"+  10".to_string()));
        assert_eq!(diff.last().unwrap(), " ]");
    }

    #[test]
    fn identical_values_have_no_diff() {
        assert!(json_diff(&json!({"a": [1]}), &json!({"a": [1]})).is_empty());
    }

    #[test]
    fn added_and_removed_lines() {
        let diff = json_diff(&json!(["a"]), &json!(["a", "b"]));
        assert_eq!(diff, [" [", "-  \"a\"", "+  \"a\",", "+  \"b\"", " ]"]);
    }
}
