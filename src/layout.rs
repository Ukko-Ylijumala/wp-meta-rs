// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
Where things are in a WordPress install, as paths relative to its root
or to its content directory. `wp-content` is only the content
directory's default name: an install's config may move it.
*/

/// The directories below the root that are core's alone.
pub const WP_ADMIN_DIR: &str = "wp-admin";
pub const WP_INCLUDES_DIR: &str = "wp-includes";
pub const CORE_DIRS: &[&str] = &[WP_ADMIN_DIR, WP_INCLUDES_DIR];
/// Core's version file, below the install root.
pub const VERSION_PHP: &str = "wp-includes/version.php";
/// The root's own files a walk goes by: the loader, the settings and the site's config.
pub const WP_LOAD_PHP: &str = "wp-load.php";
pub const WP_SETTINGS_PHP: &str = "wp-settings.php";
pub const WP_CONFIG_PHP: &str = "wp-config.php";
/// The content directory's name unless the config moves it.
pub const DEFAULT_CONTENT_DIR: &str = "wp-content";
/// The plugins', the must-use plugins' and the themes' directories, below the content directory.
pub const PLUGINS_DIR: &str = "plugins";
pub const MU_PLUGINS_DIR: &str = "mu-plugins";
pub const THEMES_DIR: &str = "themes";
/// The file of a theme's directory that bears its header.
pub const STYLE_CSS: &str = "style.css";
