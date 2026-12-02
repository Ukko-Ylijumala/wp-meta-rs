// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Where things are in a WordPress install, as paths relative to its root
or to its content directory. The content directory itself is not here:
`wp-content` is only its default name, and an install's config may
move it.
*/

/// Core's version file, below the install root.
pub const VERSION_PHP: &str = "wp-includes/version.php";
/// The directories below the root that are core's alone.
pub const CORE_DIRS: &[&str] = &["wp-admin", "wp-includes"];
/// The plugins', the must-use plugins' and the themes' directories, below the content directory.
pub const PLUGINS_DIR: &str = "plugins";
pub const MU_PLUGINS_DIR: &str = "mu-plugins";
pub const THEMES_DIR: &str = "themes";
/// The file of a theme's directory that bears its header.
pub const STYLE_CSS: &str = "style.css";
