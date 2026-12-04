//! The UI files, embedded at compile time. No build step, no CDN.

/// One embedded file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    /// File name, also its URL path without the leading `/`.
    pub name: &'static str,
    pub content_type: &'static str,
    pub body: &'static str,
}

/// The page. The static build replaces [`DATA_MARKER`] with the inlined
/// site data; `serve` leaves it, and the page fetches `site.json` instead.
pub const INDEX: Asset = Asset {
    name: "index.html",
    content_type: "text/html; charset=utf-8",
    body: include_str!("../ui/index.html"),
};

pub const SCRIPT: Asset = Asset {
    name: "app.js",
    content_type: "text/javascript; charset=utf-8",
    body: include_str!("../ui/app.js"),
};

pub const STYLE: Asset = Asset {
    name: "app.css",
    content_type: "text/css; charset=utf-8",
    body: include_str!("../ui/app.css"),
};

/// Every embedded file.
pub const ALL: &[Asset] = &[INDEX, SCRIPT, STYLE];

/// Where the static build puts the inlined data, in `index.html`.
pub const DATA_MARKER: &str = "<!--site-data-->";

/// The embedded file with this name, if any.
pub fn find(name: &str) -> Option<Asset> {
    ALL.iter().find(|asset| asset.name == name).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_has_the_data_marker_and_loads_the_assets() {
        assert_eq!(INDEX.body.matches(DATA_MARKER).count(), 1);
        assert!(INDEX.body.contains("href=\"app.css\""));
        assert!(INDEX.body.contains("src=\"app.js\""));
    }

    #[test]
    fn no_external_urls() {
        for asset in ALL {
            for scheme in ["http://", "https://", "//cdn"] {
                assert!(
                    !asset.body.contains(scheme),
                    "{} references {scheme}",
                    asset.name
                );
            }
        }
    }
}
