// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Plugin and theme header parsing: the bounded 8 KB read (what WordPress's
`get_file_data()` reads), a single line scan, and the field label enums.

WordPress runs one anchored, case-insensitive regex per field over the
head of the file and keeps the first match. One pass over the lines with
a generic `Label: value` pattern gives the same answer: a line is a header
line to WordPress only if the text after the comment junk is exactly a
known label followed by a colon, and that is what the label capture plus
the enum lookup checks. The first occurrence of a label wins, even when
its value is empty, as it does in WordPress.
*/

use std::fs::File;
use std::io::{self, Read};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumCount, EnumIter, EnumString, IntoEnumIterator};

/// How much of a plugin or theme file is read, as `get_file_data()` does.
pub const HEADER_READ_BYTES: usize = 8192;

/**
WordPress's per-field regex is an optional `<?php`, then any run of
space, tab, slash, star, hash and at, then the fixed field label, a colon
and the rest of the line (flags `mi`). This is the same line shape with
the label captured instead of fixed. The label is letters and spaces
only, which covers every label WordPress knows; the colon follows it at
once, as it follows WordPress's fixed label (`Plugin Name : x` is no
header there), and the tag is in any case, as the `i` flag has it.
*/
static HEADER_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:[ \t]*(?i:<\?php))?[ \t/*#@]*([A-Za-z][A-Za-z ]*?):(.*)$")
        .expect("valid header regex")
});

/// `_cleanup_header_comment()`: the value ends at a `*/` or `?>`.
static VALUE_END_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*(?:\*/|\?>).*").expect("valid cleanup regex"));

/// The plugin header fields `get_plugin_data()` reads, by their labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumCount, EnumIter, EnumString)]
#[strum(ascii_case_insensitive)]
pub enum PluginField {
    #[strum(serialize = "Plugin Name")]
    Name,
    #[strum(serialize = "Plugin URI")]
    PluginUri,
    #[strum(serialize = "Version")]
    Version,
    #[strum(serialize = "Description")]
    Description,
    #[strum(serialize = "Author")]
    Author,
    #[strum(serialize = "Author URI")]
    AuthorUri,
    #[strum(serialize = "Text Domain")]
    TextDomain,
    #[strum(serialize = "Domain Path")]
    DomainPath,
    #[strum(serialize = "Network")]
    Network,
    #[strum(serialize = "Requires at least")]
    RequiresWp,
    #[strum(serialize = "Requires PHP")]
    RequiresPhp,
    #[strum(serialize = "Update URI")]
    UpdateUri,
    #[strum(serialize = "Requires Plugins")]
    RequiresPlugins,
}

/// The theme header fields `WP_Theme` reads from `style.css`, by their labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumCount, EnumIter, EnumString)]
#[strum(ascii_case_insensitive)]
pub enum ThemeField {
    #[strum(serialize = "Theme Name")]
    Name,
    #[strum(serialize = "Theme URI")]
    ThemeUri,
    #[strum(serialize = "Description")]
    Description,
    #[strum(serialize = "Author")]
    Author,
    #[strum(serialize = "Author URI")]
    AuthorUri,
    #[strum(serialize = "Version")]
    Version,
    #[strum(serialize = "Template")]
    Template,
    #[strum(serialize = "Status")]
    Status,
    #[strum(serialize = "Tags")]
    Tags,
    #[strum(serialize = "Text Domain")]
    TextDomain,
    #[strum(serialize = "Domain Path")]
    DomainPath,
    #[strum(serialize = "Requires at least")]
    RequiresWp,
    #[strum(serialize = "Requires PHP")]
    RequiresPhp,
    #[strum(serialize = "Update URI")]
    UpdateUri,
}

/// The headers of a plugin file (also used for mu-plugins and drop-ins).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginHeaders {
    /// `Plugin Name`, the one field that makes a file a plugin.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_wp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_php: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_plugins: Option<String>,
}

/// The headers of a theme's `style.css`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeHeaders {
    /// `Theme Name`. WordPress takes any `style.css` for a theme, and lists one without a name too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Non-empty names the parent theme's directory: this is a child theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_wp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_php: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_uri: Option<String>,
}

/// The first `limit` bytes of an open file, fewer when the file is shorter.
pub fn read_head(file: &File, limit: usize) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(limit.min(HEADER_READ_BYTES));
    file.take(limit as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

/**
The head of a file as WordPress sees it: cut to [HEADER_READ_BYTES],
converted lossily, every `\r` turned into `\n`.
*/
pub fn header_text(bytes: &[u8]) -> String {
    let head = &bytes[..bytes.len().min(HEADER_READ_BYTES)];
    String::from_utf8_lossy(head).replace('\r', "\n")
}

/// `_cleanup_header_comment()`: strip a trailing comment close and trim.
fn clean_value(raw: &str) -> &str {
    let cut = match VALUE_END_RE.find(raw) {
        Some(m) => &raw[..m.start()],
        None => raw,
    };
    cut.trim()
}

/**
Every `Label: value` line in `text`, in file order, values cleaned. The
caller keeps the first occurrence of each label it knows and ignores the
rest, which is what WordPress's first-match-per-field amounts to.
*/
pub fn header_lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    HEADER_LINE_RE.captures_iter(text).map(|caps| {
        let label = caps.get(1).map_or("", |m| m.as_str());
        let value = caps.get(2).map_or("", |m| m.as_str());
        (label, clean_value(value))
    })
}

/// Set `slot` from `value` on its first sighting, empty or not.
fn first(slot: &mut Option<String>, seen: &mut bool, value: &str) {
    if !*seen {
        *seen = true;
        if !value.is_empty() {
            *slot = Some(value.to_string());
        }
    }
}

impl PluginHeaders {
    /// Parse the head of a file; [None] when there is no `Plugin Name`.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_text(&header_text(bytes))
    }

    /// As [parse](Self::parse), on text already prepared by [header_text].
    pub fn parse_text(text: &str) -> Option<Self> {
        let mut h = Self::default();
        let mut name = None;
        let mut seen = [false; PluginField::COUNT];
        for (label, value) in header_lines(text) {
            let Ok(field) = label.parse::<PluginField>() else {
                continue;
            };
            let slot = match field {
                PluginField::Name => &mut name,
                PluginField::PluginUri => &mut h.plugin_uri,
                PluginField::Version => &mut h.version,
                PluginField::Description => &mut h.description,
                PluginField::Author => &mut h.author,
                PluginField::AuthorUri => &mut h.author_uri,
                PluginField::TextDomain => &mut h.text_domain,
                PluginField::DomainPath => &mut h.domain_path,
                PluginField::Network => &mut h.network,
                PluginField::RequiresWp => &mut h.requires_wp,
                PluginField::RequiresPhp => &mut h.requires_php,
                PluginField::UpdateUri => &mut h.update_uri,
                PluginField::RequiresPlugins => &mut h.requires_plugins,
            };
            first(slot, &mut seen[field as usize], value);
        }
        h.name = name?;
        Some(h)
    }

    /// The fields the file has, by their labels, in the order WordPress lists them.
    pub fn fields(&self) -> Vec<(PluginField, &str)> {
        PluginField::iter()
            .filter_map(|field| {
                let value: Option<&String> = match field {
                    PluginField::Name => Some(&self.name),
                    PluginField::PluginUri => self.plugin_uri.as_ref(),
                    PluginField::Version => self.version.as_ref(),
                    PluginField::Description => self.description.as_ref(),
                    PluginField::Author => self.author.as_ref(),
                    PluginField::AuthorUri => self.author_uri.as_ref(),
                    PluginField::TextDomain => self.text_domain.as_ref(),
                    PluginField::DomainPath => self.domain_path.as_ref(),
                    PluginField::Network => self.network.as_ref(),
                    PluginField::RequiresWp => self.requires_wp.as_ref(),
                    PluginField::RequiresPhp => self.requires_php.as_ref(),
                    PluginField::UpdateUri => self.update_uri.as_ref(),
                    PluginField::RequiresPlugins => self.requires_plugins.as_ref(),
                };
                value.map(|v| (field, v.as_str()))
            })
            .collect()
    }
}

impl ThemeHeaders {
    /// Parse the head of a `style.css`: whatever fields are there, a `Theme Name` or not.
    pub fn parse(bytes: &[u8]) -> Self {
        Self::parse_text(&header_text(bytes))
    }

    /// As [parse](Self::parse), on text already prepared by [header_text].
    pub fn parse_text(text: &str) -> Self {
        let mut h = Self::default();
        let mut name = None;
        let mut seen = [false; ThemeField::COUNT];
        for (label, value) in header_lines(text) {
            let Ok(field) = label.parse::<ThemeField>() else {
                continue;
            };
            let slot = match field {
                ThemeField::Name => &mut name,
                ThemeField::ThemeUri => &mut h.theme_uri,
                ThemeField::Description => &mut h.description,
                ThemeField::Author => &mut h.author,
                ThemeField::AuthorUri => &mut h.author_uri,
                ThemeField::Version => &mut h.version,
                ThemeField::Template => &mut h.template,
                ThemeField::Status => &mut h.status,
                ThemeField::Tags => &mut h.tags,
                ThemeField::TextDomain => &mut h.text_domain,
                ThemeField::DomainPath => &mut h.domain_path,
                ThemeField::RequiresWp => &mut h.requires_wp,
                ThemeField::RequiresPhp => &mut h.requires_php,
                ThemeField::UpdateUri => &mut h.update_uri,
            };
            first(slot, &mut seen[field as usize], value);
        }
        h.name = name;
        h
    }

    /// The fields the `style.css` has, by their labels, in the order WordPress lists them.
    pub fn fields(&self) -> Vec<(ThemeField, &str)> {
        ThemeField::iter()
            .filter_map(|field| {
                let value: Option<&String> = match field {
                    ThemeField::Name => self.name.as_ref(),
                    ThemeField::ThemeUri => self.theme_uri.as_ref(),
                    ThemeField::Description => self.description.as_ref(),
                    ThemeField::Author => self.author.as_ref(),
                    ThemeField::AuthorUri => self.author_uri.as_ref(),
                    ThemeField::Version => self.version.as_ref(),
                    ThemeField::Template => self.template.as_ref(),
                    ThemeField::Status => self.status.as_ref(),
                    ThemeField::Tags => self.tags.as_ref(),
                    ThemeField::TextDomain => self.text_domain.as_ref(),
                    ThemeField::DomainPath => self.domain_path.as_ref(),
                    ThemeField::RequiresWp => self.requires_wp.as_ref(),
                    ThemeField::RequiresPhp => self.requires_php.as_ref(),
                    ThemeField::UpdateUri => self.update_uri.as_ref(),
                };
                value.map(|v| (field, v.as_str()))
            })
            .collect()
    }

    /// A child theme names its parent's directory in `Template`.
    pub fn is_child(&self) -> bool {
        self.template.as_deref().is_some_and(|t| !t.is_empty())
    }
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    const AKISMET: &[u8] = b"<?php
/**
 * @package Akismet
 */
/*
Plugin Name: Akismet Anti-spam: Spam Protection
Plugin URI: https://akismet.com/
Description: Used by millions, Akismet is quite possibly the best way in the world to <strong>protect your blog from spam</strong>.
Version: 5.3.2
Requires at least: 5.8
Requires PHP: 5.6.20
Author: Automattic - Anti-spam Team
Author URI: https://automattic.com/wordpress-plugins/
License: GPLv2 or later
Text Domain: akismet
*/
";

    #[test]
    fn plugin_headers_parse() {
        let h = PluginHeaders::parse(AKISMET).expect("a plugin");
        assert_eq!(h.name, "Akismet Anti-spam: Spam Protection");
        assert_eq!(h.plugin_uri.as_deref(), Some("https://akismet.com/"));
        assert_eq!(h.version.as_deref(), Some("5.3.2"));
        assert_eq!(h.requires_wp.as_deref(), Some("5.8"));
        assert_eq!(h.requires_php.as_deref(), Some("5.6.20"));
        assert_eq!(h.author.as_deref(), Some("Automattic - Anti-spam Team"));
        assert_eq!(h.text_domain.as_deref(), Some("akismet"));
        assert!(
            h.description
                .as_deref()
                .unwrap()
                .starts_with("Used by millions")
        );
        assert_eq!(h.network, None);
        assert_eq!(h.update_uri, None);
    }

    #[test]
    fn docblock_style_and_same_line_php_tag() {
        let src = b"<?php /* Plugin Name: Hello Dolly */\n";
        assert_eq!(PluginHeaders::parse(src).unwrap().name, "Hello Dolly");
        let src = b"<?php\n/**\n * Plugin Name: Doc Block\n * Version: 1.0 */\n";
        let h = PluginHeaders::parse(src).unwrap();
        assert_eq!(h.name, "Doc Block");
        assert_eq!(h.version.as_deref(), Some("1.0"));
        let src = b"# Plugin Name: Hashes\n# Version: 2 ?> trailing\n";
        let h = PluginHeaders::parse(src).unwrap();
        assert_eq!(h.name, "Hashes");
        assert_eq!(h.version.as_deref(), Some("2"));
    }

    #[test]
    fn labels_are_case_insensitive_and_first_wins() {
        let src = b"/*\nplugin name: lower\nVERSION: 3\nVersion: 4\n*/";
        let h = PluginHeaders::parse(src).unwrap();
        assert_eq!(h.name, "lower");
        assert_eq!(h.version.as_deref(), Some("3"));
        let src = b"/*\nPlugin Name: X\nVersion:\nVersion: 4\n*/";
        assert_eq!(PluginHeaders::parse(src).unwrap().version, None, "first (empty) Version wins");
    }

    #[test]
    fn not_a_plugin() {
        assert!(PluginHeaders::parse(b"<?php echo 'hi';").is_none());
        assert!(PluginHeaders::parse(b"/* Plugin Name: */").is_none(), "empty name");
        assert!(PluginHeaders::parse(b"/* Plugin Names: X */").is_none());
        assert!(PluginHeaders::parse(b"/* My Plugin Name: X */").is_none());
        assert!(PluginHeaders::parse(b"/* Note: see Plugin Name: X */").is_none());
        assert!(PluginHeaders::parse(b"").is_none());
        // the colon follows the label at once: WordPress's pattern has it right after the fixed label
        assert!(PluginHeaders::parse(b"/*\nPlugin Name : Spaced\nVersion: 1\n*/").is_none());
        let h = PluginHeaders::parse(b"/*\nPlugin Name: X\nVersion : 1.0\nVersion: 2.0\n*/").unwrap();
        assert_eq!(h.version.as_deref(), Some("2.0"), "the spaced line is no Version to WordPress");
    }

    /// The pattern's `i` flag is the opening tag's too.
    #[test]
    fn the_php_tag_in_any_case() {
        for src in [&b"<?PHP /* Plugin Name: Upper Tag */"[..], b"  <?Php Plugin Name: Upper Tag"] {
            assert_eq!(PluginHeaders::parse(src).map(|h| h.name).as_deref(), Some("Upper Tag"));
        }
        assert!(PluginHeaders::parse(b"<?phpx Plugin Name: Not A Tag").is_none());
    }

    #[test]
    fn crlf_and_lone_cr() {
        let src = b"/*\r\nPlugin Name: CRLF\r\nVersion: 1\r\n*/";
        let h = PluginHeaders::parse(src).unwrap();
        assert_eq!(h.name, "CRLF");
        assert_eq!(h.version.as_deref(), Some("1"));
        let src = b"/*\rPlugin Name: CR\rVersion: 2\r*/";
        assert_eq!(PluginHeaders::parse(src).unwrap().version.as_deref(), Some("2"));
    }

    #[test]
    fn read_is_cut_at_8k() {
        let mut src = vec![b' '; HEADER_READ_BYTES - 20];
        src.extend_from_slice(b"\nPlugin Name: Late Header\n");
        let h = PluginHeaders::parse(&src).unwrap();
        assert_eq!(h.name, "Late H", "the cut lands inside the value");
        let mut src = vec![b' '; HEADER_READ_BYTES];
        src.extend_from_slice(b"\nPlugin Name: Too Late\n");
        assert!(PluginHeaders::parse(&src).is_none());
    }

    #[test]
    fn non_utf8_is_replaced() {
        let h = PluginHeaders::parse(b"/* Plugin Name: Caf\xe9 */").unwrap();
        assert_eq!(h.name, "Caf\u{fffd}");
    }

    #[test]
    fn theme_headers_parse() {
        let src = b"/*\nTheme Name: Twenty Twenty-Four Child\nTheme URI: https://example.com/\nTemplate: twentytwentyfour\nVersion: 1.0.0\nTags: blog, one-column\n*/\n";
        let h = ThemeHeaders::parse(src);
        assert_eq!(h.name.as_deref(), Some("Twenty Twenty-Four Child"));
        assert_eq!(h.template.as_deref(), Some("twentytwentyfour"));
        assert!(h.is_child());
        assert_eq!(h.tags.as_deref(), Some("blog, one-column"));
        let parent = ThemeHeaders::parse(b"/*\nTheme Name: Parent\nTemplate:\n*/");
        assert!(!parent.is_child());
        // no name, but a child all the same, as WordPress reads it
        let nameless = ThemeHeaders::parse(b"/* Template: parent */");
        assert_eq!((nameless.name, nameless.template.as_deref()), (None, Some("parent")));
        assert_eq!(ThemeHeaders::parse(b"").name, None);
    }

    #[test]
    fn header_lines_yield_unknown_labels_too() {
        let lines: Vec<_> = header_lines("/*\n * License: GPL\n * @link https://x\n */").collect();
        assert_eq!(lines, vec![("License", "GPL"), ("link https", "//x")]);
    }

    #[test]
    fn serde_skips_absent_fields() {
        let h = PluginHeaders::parse(b"/* Plugin Name: Tiny */").unwrap();
        assert_eq!(serde_json::to_string(&h).unwrap(), r#"{"name":"Tiny"}"#);
        let back: PluginHeaders = serde_json::from_str(r#"{"name":"Tiny"}"#).unwrap();
        assert_eq!(back, h);
    }
}
