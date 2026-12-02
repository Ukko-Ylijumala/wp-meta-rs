// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Finding installs: the rules a walk of a filesystem applies, without the
walk. What makes a directory a WordPress root ([recognise]), which
directory names hold nothing worth listing ([PRUNED_ANYWHERE],
[PRUNED_IN_WP]), which files of the content directory are drop-ins
([DropInKind]), and how far a root's config is followed
([CONFIG_READ_BYTES], [CONFIG_INCLUDE_LIMIT], [is_core_file]).

A root is recognised from its listing alone: `wp-includes` and
`wp-admin` present as directories (or symlinks) and `wp-load.php` as a
file. Installs nest on shared hosting, and a nested root is recognised
the same way.

Nothing here opens a file or reads a directory: the walker that does
(wp-scanner's, over dirtree) asks these.
*/

use std::path::Path;
use std::str::from_utf8;

use serde::{Deserialize, Serialize};
use strum::{Display, EnumString};

use crate::layout::{WP_ADMIN_DIR, WP_INCLUDES_DIR, WP_LOAD_PHP, WP_SETTINGS_PHP};

/// How much of a config file (or one it includes) is read.
pub const CONFIG_READ_BYTES: usize = 256 * 1024;
/// How many files a config may pull in before the rest are left unread.
pub const CONFIG_INCLUDE_LIMIT: usize = 8;

/// Directory names never walked, wherever they are, unless they are a plugin's or a theme's own.
pub const PRUNED_ANYWHERE: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "vendor",
    "__pycache__",
    ".cache",
    ".npm",
];

/// Directory names pruned anywhere under a WordPress root: core, and bulk that never holds inventory.
pub const PRUNED_IN_WP: &[&str] = &[
    WP_INCLUDES_DIR,
    WP_ADMIN_DIR,
    "uploads",
    "cache",
    "upgrade",
    "upgrade-temp-backup",
    "backup",
    "backups",
    "languages",
    "w3tc-config",
    "et-cache",
];

/// What a directory entry is, as far as recognising a root goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    /// Anything else, and an entry whose type the listing did not give.
    Other,
}

/// How a recognised root has its `wp-includes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoreDir {
    /// A directory of the root's own.
    Real,
    /// A symlink: core is shared, and is not read through the link.
    Linked,
}

/// The drop-in files WordPress loads from the content directory (`_get_dropins()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Display, EnumString, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum DropInKind {
    #[strum(serialize = "advanced-cache.php")]
    AdvancedCache,
    #[strum(serialize = "db.php")]
    Db,
    #[strum(serialize = "db-error.php")]
    DbError,
    #[strum(serialize = "install.php")]
    Install,
    #[strum(serialize = "maintenance.php")]
    Maintenance,
    #[strum(serialize = "object-cache.php")]
    ObjectCache,
    #[strum(serialize = "php-error.php")]
    PhpError,
    #[strum(serialize = "fatal-error-handler.php")]
    FatalErrorHandler,
    /// Multisite only from here on.
    #[strum(serialize = "sunrise.php")]
    Sunrise,
    #[strum(serialize = "blog-deleted.php")]
    BlogDeleted,
    #[strum(serialize = "blog-inactive.php")]
    BlogInactive,
    #[strum(serialize = "blog-suspended.php")]
    BlogSuspended,
}

/**
Whether a directory is a WordPress root, by its listing: `kind_of` says
what the entry of a name is, [None] when there is none. `wp-load.php` a
file, `wp-admin` a directory or a symlink, and `wp-includes` a
directory or a symlink, which of the two is the answer. With or without
a `version.php`: a hollow core is still an install, reported as such.
*/
pub fn recognise(kind_of: impl Fn(&str) -> Option<EntryKind>) -> Option<CoreDir> {
    let (includes, admin, load) = (kind_of(WP_INCLUDES_DIR)?, kind_of(WP_ADMIN_DIR)?, kind_of(WP_LOAD_PHP)?);
    if load != EntryKind::File || !matches!(admin, EntryKind::Dir | EntryKind::Symlink) {
        return None;
    }
    match includes {
        EntryKind::Dir => Some(CoreDir::Real),
        EntryKind::Symlink => Some(CoreDir::Linked),
        _ => None,
    }
}

/// Whether `name` is one of the drop-in file names.
pub fn is_drop_in(name: &[u8]) -> bool {
    from_utf8(name).is_ok_and(|s| s.parse::<DropInKind>().is_ok())
}

/**
Whether `path` is one of core's own files, which a config pulls in and
a scanner must not: `wp-settings.php` wherever it is (a config one
level up names its own `ABSPATH`), or anything in a `wp-includes` or
`wp-admin` directory.
*/
pub fn is_core_file(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == WP_SETTINGS_PHP)
        || path.components().any(|c| {
            let c = c.as_os_str();
            c == WP_INCLUDES_DIR || c == WP_ADMIN_DIR
        })
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    fn listing<'a>(entries: &'a [(&'a str, EntryKind)]) -> impl Fn(&str) -> Option<EntryKind> + 'a {
        move |name| entries.iter().find(|(n, _)| *n == name).map(|(_, kind)| *kind)
    }

    #[test]
    fn a_root_by_its_listing() {
        use EntryKind::{Dir, File, Other, Symlink};
        let root = [("wp-includes", Dir), ("wp-admin", Dir), ("wp-load.php", File), ("index.php", File)];
        assert_eq!(recognise(listing(&root)), Some(CoreDir::Real));
        // a shared core, linked in
        let linked = [("wp-includes", Symlink), ("wp-admin", Symlink), ("wp-load.php", File)];
        assert_eq!(recognise(listing(&linked)), Some(CoreDir::Linked));
        // any of the three missing, or of another kind, is no root
        for missing in 0..3 {
            let mut some = root.to_vec();
            some.remove(missing);
            assert_eq!(recognise(listing(&some)), None, "without {}", root[missing].0);
        }
        for other in [
            [("wp-includes", File), ("wp-admin", Dir), ("wp-load.php", File)],
            [("wp-includes", Dir), ("wp-admin", File), ("wp-load.php", File)],
            [("wp-includes", Dir), ("wp-admin", Dir), ("wp-load.php", Symlink)],
            [("wp-includes", Other), ("wp-admin", Dir), ("wp-load.php", File)],
        ] {
            assert_eq!(recognise(listing(&other)), None, "{other:?}");
        }
    }

    #[test]
    fn drop_ins_and_cores_own_files() {
        assert!(is_drop_in(b"object-cache.php") && is_drop_in(b"sunrise.php"));
        assert!(!is_drop_in(b"object-cache.php.bak") && !is_drop_in(b"hello.php") && !is_drop_in(b"\xff.php"));
        assert_eq!("db.php".parse(), Ok(DropInKind::Db));
        assert_eq!(DropInKind::AdvancedCache.to_string(), "advanced-cache.php");

        assert!(is_core_file(Path::new("/srv/site/wp-settings.php")));
        assert!(is_core_file(Path::new("/srv/site/wp-includes/load.php")));
        assert!(is_core_file(Path::new("/srv/wp-admin/x/y.php")));
        assert!(!is_core_file(Path::new("/srv/site/config/application.php")));
        assert!(!is_core_file(Path::new("/srv/site/wp-includes.php")));
    }
}
