# wp-meta

What WordPress says about itself in its own files, read the way
WordPress reads it. Bytes in, values out: no network, no database, no
async.

- **Plugin and theme headers**: `PluginHeaders::parse` and
  `ThemeHeaders::parse` read the head of a plugin file or a theme's
  `style.css` as `get_file_data()` does: the first 8 KB, one
  `Label: value` line per field after any comment junk (and an opening
  `<?php` on the same line), labels in any case, the value cut at the
  first `*/` or `?>`, and the first occurrence of a field wins even when
  it is empty. A file without a `Plugin Name` is no plugin.
- **`version.php`**: `VersionPhp::parse` reads `$wp_version`,
  `$wp_db_version`, the required PHP and MySQL versions and
  `$wp_local_package` (the locale of a localized build) from the head of
  `wp-includes/version.php`.
- **Versions**: `Version` orders as PHP's `version_compare()` does
  (`1.0-beta < 1.0RC1 < 1.0 < 1.0pl1`), keeps the string as written for
  display, and serializes as that string. A leading `v` is dropped.
- **`wp-config.php`**: `ConfigParser` is a small PHP lexer and a
  statement scanner, not a regex: `define()`, `const` and Bedrock's
  `Config::define()`, variables, `.` concatenation, `__DIR__`,
  `dirname()` and the like, as far as the content, plugin and mu-plugin
  directories, the table prefix and multisite go. A constant it cannot
  evaluate is listed as unresolved, not guessed. It touches no files:
  an `include` is handed back for the caller to read and feed in turn.
  With the feature `db`, the database credentials too.
- **Finding installs**: `discover` has the rules a walk applies, without
  the walk: what makes a directory a root (`recognise`), the directory
  names that hold no inventory, the drop-in file names (`DropInKind`)
  and how far a config's includes are followed.
- **Layout**: `layout` names the files and directories above
  (`wp-includes/version.php`, `wp-config.php`, `style.css`, `plugins`,
  `mu-plugins`, `themes`).

```rust
use wp_meta::{PluginHeaders, Version, VersionPhp};

let plugin = PluginHeaders::parse(b"<?php\n/*\nPlugin Name: Demo\nVersion: 1.2-beta\n*/").unwrap();
assert_eq!(plugin.name, "Demo");
let version = Version::parse(plugin.version.as_deref().unwrap()).unwrap();
assert!(version < Version::parse("1.2").unwrap());

let core = VersionPhp::parse(b"$wp_version = '6.5.2';\n$wp_local_package = 'fi';\n");
assert_eq!(core.local_package.as_deref(), Some("fi"));
```

## Installation

```toml
[dependencies.wp-meta]
git = "https://github.com/Ukko-Ylijumala/wp-meta-rs"
version = "0.1.1"
```

Its dependencies are regex, serde and strum.

## Version History

- 0.1.1: `config` (the `wp-config.php` parser, credentials behind the
  feature `db`), `discover` (root recognition, pruned names, drop-ins)
  and `lossy` (paths serialized lossily), also out of wp-scanner; more
  names in `layout`
- 0.1.0: the header, `version.php` and version code of wp-scanner, as a
  crate of its own for knownfiles to share
