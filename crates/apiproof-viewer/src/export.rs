//! `apiproof build` (docs/SPEC.md §15.2): a static copy of the viewer with
//! the site data inlined, so it works from `file://` and on GitHub Pages.
//!
//! The output is deterministic: building twice gives the same bytes. Files
//! already in the output directory are overwritten only if they have the
//! same names; nothing else is touched.

use std::path::Path;

use apiproof_core::diagnostic::{Diagnostic, codes, spec};
use apiproof_core::json::to_canonical_string;
use apiproof_core::lint::display_path;
use apiproof_core::site::SiteData;
use serde::Serialize;

use crate::assets::{self, DATA_MARKER};

/// The tag in `ui/index.html` that marks a page as written by apiproof.
const GENERATOR_TAG: &str = "<meta name=\"generator\" content=\"apiproof\">";

/// What `build` wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuildReport {
    /// The output directory, with `/` separators.
    pub out: String,
    /// The files written, relative to `out`.
    pub files: Vec<String>,
}

/// Writes `index.html` (data inlined), `app.js`, `app.css` and an empty
/// `.nojekyll` (so GitHub Pages serves the files as they are) into `out`,
/// creating it if needed. Refuses, writing nothing, if `out` holds an
/// `index.html`, `app.js` or `app.css` that an earlier build didn't write.
pub fn build_static(data: &SiteData, out: &Path) -> Result<BuildReport, Vec<Diagnostic>> {
    let conflicts = overwrite_conflicts(out);
    if !conflicts.is_empty() {
        return Err(conflicts);
    }
    if let Err(error) = std::fs::create_dir_all(out) {
        return Err(vec![write_error(out, &error)]);
    }
    let files = [
        (assets::INDEX.name, index_with_data(data)),
        (assets::SCRIPT.name, assets::SCRIPT.body.to_string()),
        (assets::STYLE.name, assets::STYLE.body.to_string()),
        (".nojekyll", String::new()),
    ];
    let mut written = Vec::new();
    for (name, contents) in files {
        let path = out.join(name);
        if let Err(error) = std::fs::write(&path, contents) {
            return Err(vec![write_error(&path, &error)]);
        }
        written.push(name.to_string());
    }
    Ok(BuildReport {
        out: display_path(out),
        files: written,
    })
}

/// One diagnostic per page file in `out` that `build` would overwrite but
/// didn't write itself. Files from an earlier build are fine: their
/// `index.html` carries the apiproof generator tag.
fn overwrite_conflicts(out: &Path) -> Vec<Diagnostic> {
    if is_earlier_build(out) {
        return Vec::new();
    }
    let mut conflicts = Vec::new();
    for asset in assets::ALL {
        let path = out.join(asset.name);
        if path.exists() {
            conflicts.push(overwrite_error(&path, out));
        }
    }
    conflicts
}

/// True when `out/index.html` was written by `apiproof build`.
fn is_earlier_build(out: &Path) -> bool {
    match std::fs::read_to_string(out.join(assets::INDEX.name)) {
        Ok(text) => text.contains(GENERATOR_TAG),
        Err(_) => false,
    }
}

/// `index.html` with the site data in a `<script type="application/json">`
/// element where the data marker was.
pub fn index_with_data(data: &SiteData) -> String {
    let value = serde_json::to_value(data).expect("site data serializes");
    let script = format!(
        "<script type=\"application/json\" id=\"site-data\">{}</script>",
        script_safe_json(&to_canonical_string(&value))
    );
    assets::INDEX.body.replacen(DATA_MARKER, &script, 1)
}

/// JSON that can't end its `<script>` element early: every `<` becomes
/// `\u003c`. In JSON a `<` can only appear inside a string, where the
/// escape means the same character.
fn script_safe_json(json: &str) -> String {
    json.trim_end().replace('<', "\\u003c")
}

fn write_error(path: &Path, error: &std::io::Error) -> Diagnostic {
    let file = display_path(path);
    Diagnostic::error(codes::FILE_WRITE, format!("can't write {file}: {error}"))
        .file(file)
        .expected("a writable output directory")
        .hint("choose another directory with `--out site`, or check its permissions")
        .spec(spec::VIEWER)
}

fn overwrite_error(path: &Path, out: &Path) -> Diagnostic {
    let file = display_path(path);
    Diagnostic::error(
        codes::BUILD_WOULD_OVERWRITE,
        format!("{file} exists and wasn't written by apiproof build, so nothing was written"),
    )
    .file(file)
    .expected("an empty directory, or the output of an earlier `apiproof build`")
    .found_str(&display_path(out))
    .hint("choose another directory with `--out site`, or move the file out of the way")
    .spec(spec::VIEWER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_carries_the_generator_tag() {
        assert!(assets::INDEX.body.contains(GENERATOR_TAG));
    }

    #[test]
    fn script_safe_json_escapes_every_angle_bracket() {
        let json = r#"{"a": "</script><b>", "b": "\\<"}"#;
        let safe = script_safe_json(json);
        assert!(!safe.contains('<'));
        let parsed: serde_json::Value = serde_json::from_str(&safe).unwrap();
        assert_eq!(parsed["a"], "</script><b>");
        assert_eq!(parsed["b"], "\\<");
    }
}
