// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
wp-meta: what WordPress says about itself in its own files, read the
way WordPress reads it. The headers of a plugin file and of a theme's
`style.css` ([PluginHeaders], [ThemeHeaders]: `get_file_data()`'s
8 KB, its line pattern, the first match of a field wins), core's
`wp-includes/version.php` ([VersionPhp]), versions ordered as PHP's
`version_compare()` orders them ([Version]), `wp-config.php` lexed
and evaluated as far as its paths and its database go
([ConfigParser]), where these files are in an install ([layout]), and
the rules a walk finds installs by ([discover]).

No network and no database: bytes in, values out. A scanner of
installs and a reader of release archives share it, so both name a
component by the same reading of the same header.

```
use wp_meta::{PluginHeaders, Version, VersionPhp};

let plugin = PluginHeaders::parse(b"<?php\n/*\nPlugin Name: Demo\nVersion: 1.2-beta\n*/").unwrap();
assert_eq!(plugin.name, "Demo");
let version = Version::parse(plugin.version.as_deref().unwrap()).unwrap();
assert!(version < Version::parse("1.2").unwrap());

let core = VersionPhp::parse(b"$wp_version = '6.5.2';\n$wp_local_package = 'fi';\n");
assert_eq!(core.local_package.as_deref(), Some("fi"));
```
*/

pub mod config;
pub mod discover;
pub mod headers;
pub mod layout;
pub mod lossy;
pub mod version;

pub use config::{ConfigKey, ConfigParser, WpConfig};
pub use headers::{HEADER_READ_BYTES, PluginField, PluginHeaders, ThemeField, ThemeHeaders};
pub use version::{VERSION_PHP_READ_BYTES, Version, VersionPhp};
