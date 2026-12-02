// Copyright (c) 2026 Mikko Tanner. All rights reserved.

/*!
`wp-config.php`: the defines that matter, and resolving the paths they set.

The file is PHP, and a regex over it is wrong as soon as a `//` turns up
inside a URL string or a define sits in a comment. So this is a small
lexer (strings, comments, identifiers, variables, punctuation) and a
statement scanner over the tokens that recognises these shapes:

- `define('NAME', expr)`, Bedrock's `Config::define('NAME', expr)` and
  `const NAME = expr;`;
- `$name = expr;`, for `$table_prefix` and the helper variables that
  Bedrock-style configs build their paths from, with `.=` and `??=`;
  any other assignment operator leaves the variable unknown;
- `require`/`include` of another file, whose path is handed back to the
  caller to read and feed in turn, since this module touches no files.

Expressions are evaluated for the shapes seen in the wild: string
literals, `.` concatenation, `__DIR__`, `__FILE__`, `ABSPATH` and other
constants defined earlier, variables assigned earlier, `dirname()` with
an optional level, `rtrim`/`trim`, `realpath` (as identity), `true`,
`false`, `null` and integers. Anything else leaves the constant
undefined and, for a constant the scanner depends on, lists it in
`unresolved`, so the output can say the content directory was not
resolved rather than claim the site has no plugins. The first define of
a name wins, as it does in PHP, which is also what the
`if (!defined(...))` guards amount to. Every branch is scanned, none
evaluated: a constant first defined in a branch (a block, or the
statement under an `if` or `else`) and defined again to another value
is unresolved, since which of them ran is not known.
*/

use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "db")]
use std::fmt::{self, Debug, Formatter};
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use strum::{Display, EnumString};

use crate::lossy::{lossy_opt_path, lossy_paths};

/*
What an expression may cost. The config is a hostile site's to write,
and one file must not take the whole scan down: past either limit the
expression is left unevaluated, as any shape the evaluator does not know.
*/
/// The constants that make a network without `MULTISITE`, to `is_multisite()`.
const LEGACY_MULTISITE: &[&str] = &["SUBDOMAIN_INSTALL", "VHOST", "SUNRISE"];
/// The keywords under which a statement, with braces or without, may not run.
const BRANCH_KEYWORDS: &[&str] = &["if", "elseif", "else", "while", "for", "foreach", "switch", "case", "default"];
/// The assignment operators of three characters that are not `??=`.
const SHIFT_ASSIGNS: &[&[u8]] = &[b"**=", b"<<=", b">>="];
/// How deep parentheses and calls may nest.
const MAX_EXPR_DEPTH: usize = 64;
/// How long a value may grow by concatenation; no path or credential comes near it.
const MAX_VALUE_BYTES: usize = 64 * 1024;

/// The constants and variables the scanner reads out of the config.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Display,
    EnumString,
    Serialize,
    Deserialize,
)]
pub enum ConfigKey {
    #[strum(serialize = "ABSPATH")]
    #[serde(rename = "ABSPATH")]
    Abspath,
    #[strum(serialize = "WP_CONTENT_DIR")]
    #[serde(rename = "WP_CONTENT_DIR")]
    WpContentDir,
    #[strum(serialize = "WP_PLUGIN_DIR")]
    #[serde(rename = "WP_PLUGIN_DIR")]
    WpPluginDir,
    #[strum(serialize = "WPMU_PLUGIN_DIR")]
    #[serde(rename = "WPMU_PLUGIN_DIR")]
    WpmuPluginDir,
    #[strum(serialize = "MULTISITE")]
    #[serde(rename = "MULTISITE")]
    Multisite,
    #[strum(serialize = "SUBDOMAIN_INSTALL")]
    #[serde(rename = "SUBDOMAIN_INSTALL")]
    SubdomainInstall,
    #[strum(serialize = "DB_NAME")]
    #[serde(rename = "DB_NAME")]
    DbName,
    #[strum(serialize = "DB_USER")]
    #[serde(rename = "DB_USER")]
    DbUser,
    #[strum(serialize = "DB_PASSWORD")]
    #[serde(rename = "DB_PASSWORD")]
    DbPassword,
    #[strum(serialize = "DB_HOST")]
    #[serde(rename = "DB_HOST")]
    DbHost,
    #[strum(serialize = "$table_prefix")]
    #[serde(rename = "$table_prefix")]
    TablePrefix,
}

impl ConfigKey {
    /// A key only phase 3 reads: the credentials and the table prefix. The inventory does not depend on one.
    pub fn is_database(&self) -> bool {
        matches!(
            self,
            ConfigKey::DbName
                | ConfigKey::DbUser
                | ConfigKey::DbPassword
                | ConfigKey::DbHost
                | ConfigKey::TablePrefix
        )
    }
}

/**
What the scanner uses to reach the database in phase 3: the database
and its server, and the login when the config's evaluated (a
`--db-defaults-file` login may stand in for it). Never serialised, and
its `Debug` prints no password.
*/
#[cfg(feature = "db")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbCredentials {
    pub name: String,
    pub host: String,
    pub login: Option<DbLogin>,
}

/// A database user and its password. Never serialised, nor printed (see its `Debug`).
#[cfg(feature = "db")]
#[derive(Clone, Default, PartialEq, Eq)]
pub struct DbLogin {
    pub user: String,
    pub password: String,
}

/// The user but not the password, so that no `{:?}` of a config, in a log or a failed test, prints one.
#[cfg(feature = "db")]
impl Debug for DbLogin {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("DbLogin")
            .field("user", &self.user)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// What `wp-config.php` (and the files it pulls in) said that matters here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WpConfig {
    /// Where the config was found; [None] when the install has none readable.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "lossy_opt_path"
    )]
    pub path: Option<PathBuf>,
    /// `WP_CONTENT_DIR`, when defined and resolved.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "lossy_opt_path"
    )]
    pub content_dir: Option<PathBuf>,
    /// `WP_PLUGIN_DIR`, when defined and resolved.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "lossy_opt_path"
    )]
    pub plugin_dir: Option<PathBuf>,
    /// `WPMU_PLUGIN_DIR`, when defined and resolved.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "lossy_opt_path"
    )]
    pub mu_plugin_dir: Option<PathBuf>,
    /// `$table_prefix`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_prefix: Option<String>,
    /// `MULTISITE` is set and true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub multisite: bool,
    /// `SUBDOMAIN_INSTALL` is set and true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub subdomain_install: bool,
    /// Keys that were set with an expression this module could not evaluate.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<ConfigKey>,
    /// Files the config pulled in that were read and merged.
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "lossy_paths")]
    pub included: Vec<PathBuf>,
    /**
    `require`/`include` targets that were not read: an expression that
    could not be evaluated, as written, or a path outside the config's
    reach (see the scanner's include policy), as resolved.
    */
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unresolved_includes: Vec<String>,
    #[cfg(feature = "db")]
    #[serde(skip)]
    pub db: Option<DbCredentials>,
}

/// A PHP value as far as a config file needs one.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Str(String),
    Bool(bool),
    Int(i64),
    Null,
}

/// A token of the config file, with where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    kind: Tok,
    span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    /// A string literal without interpolation (single-quoted, or double without `$`).
    Str(String),
    /// A double-quoted string with a `$` in it: PHP would interpolate.
    Interp,
    Ident(String),
    /// `$name`, without the `$`.
    Var(String),
    Int(i64),
    Dot,
    Comma,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Semi,
    /// A single `=`.
    Assign,
    /// `.=`
    ConcatAssign,
    /// `??=`
    CoalesceAssign,
    /// Any other operator with an assignment in it (`+=`, `|=`, `<<=`): the value is not followed.
    OpAssign,
    /// `::`
    Scope,
    /// Anything else: an operator this module does not evaluate.
    Other,
}

/// Why an expression has no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Unresolved;

/**
The statement scanner's state across the config and the files it
includes. Feed `wp-config.php` first, then whatever [feed](Self::feed)
hands back that the caller is willing to read, then [finish](Self::finish).
*/
#[derive(Debug, Clone)]
pub struct ConfigParser {
    /// The install root, which is `ABSPATH` whatever the config defines (see [ConfigParser::constant]).
    abspath: PathBuf,
    /// Every constant a `define` named, evaluated or not: what PHP's `defined()` would say.
    defined: BTreeSet<String>,
    /// The constants whose first define stands in a branch, which may not have run.
    in_branch: BTreeSet<String>,
    consts: BTreeMap<String, Value>,
    vars: BTreeMap<String, Value>,
    /// The variables assigned something not evaluated: set, to what is not known.
    clouded: BTreeSet<String>,
    unresolved: Vec<ConfigKey>,
    files: Vec<PathBuf>,
    unresolved_includes: Vec<String>,
}

/**
Where the statement scanner stands among a file's blocks: whether a
define met there runs every time the file does. Braces are counted and
a branch keyword governs the one statement after it; the alternative
syntax (`if (…): … endif;`) is not followed, and a define under it
reads as one at the top.
*/
#[derive(Debug, Default)]
struct Position {
    /// How many `{` are open.
    depth: usize,
    /// A branch keyword was met and the statement it governs has not ended.
    under_keyword: bool,
    /// The constant an `if (!defined('NAME'))` guards, the depth the `if` stands at, and whether it is the keyword met last.
    guard: Option<(String, usize, bool)>,
}

impl Position {
    /// A branch keyword: an `if` that guards `guarded` when it is `if (!defined('NAME'))`.
    fn keyword(&mut self, guarded: Option<String>) {
        self.under_keyword = true;
        match guarded {
            Some(name) => self.guard = Some((name, self.depth, true)),
            None => {
                if let Some((_, _, last)) = &mut self.guard {
                    *last = false;
                }
            }
        }
    }

    fn open(&mut self) {
        self.depth += 1;
        self.under_keyword = false;
    }

    fn close(&mut self) {
        self.depth = self.depth.saturating_sub(1);
        if self.guard.as_ref().is_some_and(|(_, depth, _)| *depth >= self.depth) {
            self.guard = None;
        }
    }

    /// A `;`: the statement a keyword without braces governs is over, and so is a guard that had none.
    fn statement_end(&mut self) {
        self.under_keyword = false;
        if self.guard.as_ref().is_some_and(|(_, depth, _)| *depth == self.depth) {
            self.guard = None;
        }
    }

    /**
    Whether a define of `name` here may not run: in a block or under a
    branch keyword, unless that is the guard `if (!defined('name'))`,
    under which the define is the first one whenever none ran before.
    */
    fn in_branch(&self, name: &str) -> bool {
        let guarded: bool = self.guard.as_ref().is_some_and(|(guarded, depth, last)| {
            guarded == name
                && match self.under_keyword {
                    true => *last && self.depth == *depth,
                    false => self.depth == *depth + 1,
                }
        });
        (self.depth > 0 || self.under_keyword) && !guarded
    }
}

/// The evaluator for one expression, over its token slice.
struct Eval<'a> {
    parser: &'a ConfigParser,
    toks: &'a [Token],
    pos: usize,
    /// How many expressions enclose the one being evaluated, up to [MAX_EXPR_DEPTH].
    depth: usize,
    dir: &'a Path,
    file: &'a Path,
}

impl WpConfig {
    /// The content directory: `WP_CONTENT_DIR`, else `<root>/wp-content`.
    pub fn content_dir(&self, root: &Path) -> PathBuf {
        self.content_dir
            .clone()
            .unwrap_or_else(|| root.join("wp-content"))
    }

    /// The plugins directory: `WP_PLUGIN_DIR`, else `<content>/plugins`.
    pub fn plugin_dir(&self, content_dir: &Path) -> PathBuf {
        self.plugin_dir
            .clone()
            .unwrap_or_else(|| content_dir.join("plugins"))
    }

    /// The mu-plugins directory: `WPMU_PLUGIN_DIR`, else `<content>/mu-plugins`.
    pub fn mu_plugin_dir(&self, content_dir: &Path) -> PathBuf {
        self.mu_plugin_dir
            .clone()
            .unwrap_or_else(|| content_dir.join("mu-plugins"))
    }
}

impl Value {
    /// PHP's string conversion, for concatenation.
    fn to_php_string(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Bool(true) => "1".into(),
            Self::Bool(false) | Self::Null => String::new(),
            Self::Int(i) => i.to_string(),
        }
    }

    /// PHP's truthiness.
    fn truthy(&self) -> bool {
        match self {
            Self::Str(s) => !(s.is_empty() || s == "0"),
            Self::Bool(b) => *b,
            Self::Int(i) => *i != 0,
            Self::Null => false,
        }
    }

    fn as_path(&self) -> Option<PathBuf> {
        match self {
            Self::Str(s) if !s.is_empty() => Some(clean_path(s)),
            _ => None,
        }
    }
}

impl ConfigParser {
    /// A parser for the install rooted at `abspath`.
    pub fn new(abspath: &Path) -> Self {
        Self {
            abspath: abspath.to_path_buf(),
            defined: BTreeSet::new(),
            in_branch: BTreeSet::new(),
            consts: BTreeMap::new(),
            vars: BTreeMap::new(),
            clouded: BTreeSet::new(),
            unresolved: Vec::new(),
            files: Vec::new(),
            unresolved_includes: Vec::new(),
        }
    }

    /**
    Scan one PHP file's text. `file` is its path, which `__FILE__` and
    `__DIR__` resolve from. Returns the files it requires or includes
    whose paths could be evaluated, in order; the caller decides which of
    them to read and feed back.
    */
    pub fn feed(&mut self, file: &Path, text: &str) -> Vec<PathBuf> {
        self.files.push(file.to_path_buf());
        let dir = file.parent().unwrap_or(Path::new("/")).to_path_buf();
        let toks = lex(text);
        let mut includes = Vec::new();
        let mut at = Position::default();
        let mut i = 0;
        while i < toks.len() {
            let before: usize = i;
            match &toks[i].kind {
                Tok::Ident(name) if name == "define" && is_call_open(&toks, i + 1) => {
                    i = self.scan_define(&toks, i + 2, &dir, file, &at);
                }
                Tok::Ident(name) if is_include_keyword(name) => {
                    i = self.scan_include(text, &toks, i + 1, &dir, file, &mut includes);
                }
                Tok::Ident(name) if name.eq_ignore_ascii_case("const") => {
                    i = self.scan_const(&toks, i + 1, &dir, file, &at);
                }
                Tok::Ident(name) if is_branch_keyword(name) => {
                    at.keyword(guarded_constant(&toks, i));
                    i += 1;
                }
                Tok::Var(name) => match toks.get(i + 1).map(|t| &t.kind) {
                    Some(how @ (Tok::Assign | Tok::ConcatAssign | Tok::CoalesceAssign | Tok::OpAssign)) => {
                        i = self.scan_assign(&toks, i + 2, &dir, file, name.clone(), how);
                    }
                    _ => i += 1,
                },
                Tok::LBrace => {
                    at.open();
                    i += 1;
                }
                Tok::RBrace => {
                    at.close();
                    i += 1;
                }
                _ => i += 1,
            }
            // a statement read through its `;`, or a `;` alone, ends what a keyword without braces governs
            if toks[before..i].last().is_some_and(|t| t.kind == Tok::Semi) {
                at.statement_end();
            }
        }
        includes
    }

    /// Record an include whose path was evaluated but which the caller did not read.
    pub fn skip_include(&mut self, path: &Path) {
        self.unresolved_includes
            .push(path.to_string_lossy().into_owned());
    }

    /// The typed result. The first file fed is the config's path.
    pub fn finish(self) -> WpConfig {
        let path_of = |key: ConfigKey| self.consts.get(&key.to_string()).and_then(Value::as_path);
        let truth_of =
            |key: ConfigKey| self.consts.get(&key.to_string()).is_some_and(Value::truthy);
        #[cfg(feature = "db")]
        let db = {
            let s = |key: ConfigKey| self.consts.get(&key.to_string()).map(Value::to_php_string);
            s(ConfigKey::DbName).map(|name| DbCredentials {
                name,
                host: s(ConfigKey::DbHost).unwrap_or_else(|| "localhost".into()),
                login: match (s(ConfigKey::DbUser), s(ConfigKey::DbPassword)) {
                    (Some(user), Some(password)) => Some(DbLogin { user, password }),
                    _ => None,
                },
            })
        };
        let multisite: bool = self.is_multisite();
        let mut unresolved = self.unresolved;
        unresolved.sort();
        unresolved.dedup();
        let mut files = self.files.into_iter();
        WpConfig {
            path: files.next(),
            content_dir: path_of(ConfigKey::WpContentDir),
            plugin_dir: path_of(ConfigKey::WpPluginDir),
            mu_plugin_dir: path_of(ConfigKey::WpmuPluginDir),
            table_prefix: match self.vars.get("table_prefix") {
                Some(v @ Value::Str(_)) => Some(v.to_php_string()),
                _ => None,
            },
            multisite,
            subdomain_install: truth_of(ConfigKey::SubdomainInstall),
            unresolved,
            included: files.collect(),
            unresolved_includes: self.unresolved_includes,
            #[cfg(feature = "db")]
            db,
        }
    }

    /**
    WordPress's `is_multisite()`: `MULTISITE` when it is defined, else
    whether any of the constants of the networks that predate it is,
    whatever its value. A `MULTISITE` not evaluated is listed as such
    and counts as off.
    */
    fn is_multisite(&self) -> bool {
        let multisite: String = ConfigKey::Multisite.to_string();
        match self.consts.get(&multisite) {
            Some(value) => value.truthy(),
            None if self.defined.contains(&multisite) => false,
            None => LEGACY_MULTISITE.iter().any(|name| self.defined.contains(*name)),
        }
    }

    /// `define('NAME', expr)`: `at` is the token after the opening paren.
    fn scan_define(&mut self, toks: &[Token], at: usize, dir: &Path, file: &Path, pos: &Position) -> usize {
        let Some(Tok::Str(name)) = toks.get(at).map(|t| &t.kind) else {
            return at;
        };
        if !matches!(toks.get(at + 1).map(|t| &t.kind), Some(Tok::Comma)) {
            return at + 1;
        }
        let name = name.clone();
        let (end, value) = self.eval_until(toks, at + 2, dir, file);
        let in_branch: bool = pos.in_branch(&name);
        self.define(name, value, in_branch);
        end
    }

    /// `const NAME = expr, OTHER = expr;`, which defines as `define()` does: `at` is the token after the keyword.
    fn scan_const(&mut self, toks: &[Token], mut at: usize, dir: &Path, file: &Path, pos: &Position) -> usize {
        loop {
            let (Some(Tok::Ident(name)), Some(Tok::Assign)) = (toks.get(at).map(|t| &t.kind), toks.get(at + 1).map(|t| &t.kind)) else {
                return at;
            };
            let (end, value) = self.eval_until(toks, at + 2, dir, file);
            self.define(name.clone(), value, pos.in_branch(name));
            match toks.get(end).map(|t| &t.kind) {
                Some(Tok::Comma) => at = end + 1,
                _ => return end,
            }
        }
    }

    /**
    The constant `name` defined as `value`: the first definition is the
    one PHP keeps, when it ran. One standing `in_branch` may not have:
    a later define of the name to another value, or to one not
    evaluated, is then as likely the one in force, and the constant is
    left unresolved instead of guessed.
    */
    fn define(&mut self, name: String, value: Result<Value, Unresolved>, in_branch: bool) {
        if !self.defined.insert(name.clone()) {
            let first: Option<&Value> = self.consts.get(&name).filter(|_| self.in_branch.contains(&name));
            if first.is_some_and(|first| value.as_ref() != Ok(first)) {
                self.consts.remove(&name);
                if let Ok(key) = name.parse::<ConfigKey>() {
                    self.unresolved.push(key);
                }
            }
            return;
        }
        if in_branch {
            self.in_branch.insert(name.clone());
        }
        match value {
            Ok(v) => {
                self.consts.insert(name, v);
            }
            Err(Unresolved) => {
                if let Ok(key) = name.parse::<ConfigKey>() {
                    self.unresolved.push(key);
                }
            }
        }
    }

    /**
    `$name = expr;`, or with `how` another assignment: `.=` joins onto
    what the variable holds, `??=` assigns one not set (or null), any
    other operator leaves it with a value not followed. `at` is the
    token after the operator.
    */
    fn scan_assign(
        &mut self,
        toks: &[Token],
        at: usize,
        dir: &Path,
        file: &Path,
        name: String,
        how: &Tok,
    ) -> usize {
        let (end, value) = self.eval_until(toks, at, dir, file);
        let held: Option<&Value> = self.vars.get(&name);
        let clouded: bool = self.clouded.contains(&name);
        let value: Result<Value, Unresolved> = match how {
            Tok::Assign => value,
            Tok::ConcatAssign if !clouded => value.and_then(|v| {
                let joined: String = held.map(Value::to_php_string).unwrap_or_default() + &v.to_php_string();
                (joined.len() <= MAX_VALUE_BYTES).then_some(Value::Str(joined)).ok_or(Unresolved)
            }),
            Tok::CoalesceAssign if !clouded => match held {
                Some(v) if *v != Value::Null => Ok(v.clone()),
                _ => value,
            },
            _ => Err(Unresolved),
        };
        match value {
            Ok(v) => {
                self.clouded.remove(&name);
                self.vars.insert(name, v);
            }
            Err(Unresolved) => {
                self.vars.remove(&name);
                if name == "table_prefix" {
                    self.unresolved.push(ConfigKey::TablePrefix);
                }
                self.clouded.insert(name);
            }
        }
        end
    }

    /// `require_once expr;` and friends: `at` is the token after the keyword.
    fn scan_include(
        &mut self,
        src: &str,
        toks: &[Token],
        at: usize,
        dir: &Path,
        file: &Path,
        includes: &mut Vec<PathBuf>,
    ) -> usize {
        let (end, value) = self.eval_until(toks, at, dir, file);
        match value.as_ref().ok().and_then(Value::as_path) {
            Some(path) => includes.push(path),
            None => {
                let start = toks.get(at).map_or(src.len(), |t| t.span.start);
                let stop = toks.get(end).map_or(src.len(), |t| t.span.start);
                let text = src[start..stop].trim().trim_end_matches(';').trim();
                self.unresolved_includes.push(one_line(text));
            }
        }
        end
    }

    /**
    Evaluate the expression starting at `at`, up to the `;`, `,` or
    unbalanced `)` that ends it. Returns the index of the token after the
    expression (past a `;`, at a `,` or `)`) and its value.
    */
    fn eval_until(
        &self,
        toks: &[Token],
        at: usize,
        dir: &Path,
        file: &Path,
    ) -> (usize, Result<Value, Unresolved>) {
        let mut depth = 0usize;
        let mut end = at;
        while let Some(t) = toks.get(end) {
            match t.kind {
                Tok::LParen => depth += 1,
                Tok::RParen if depth == 0 => break,
                Tok::RParen => depth -= 1,
                Tok::Comma if depth == 0 => break,
                Tok::Semi => break,
                _ => {}
            }
            end += 1;
        }
        let mut eval = Eval {
            parser: self,
            toks: &toks[at..end],
            pos: 0,
            depth: 0,
            dir,
            file,
        };
        let value = eval.concat().and_then(|v| {
            if eval.pos == eval.toks.len() {
                Ok(v)
            } else {
                Err(Unresolved)
            }
        });
        let next = if matches!(toks.get(end).map(|t| &t.kind), Some(Tok::Semi)) {
            end + 1
        } else {
            end
        };
        (next, value)
    }

    /**
    A constant's value: the install root for `ABSPATH`, else as defined
    earlier. `wp-load.php` defines `ABSPATH` as its own directory before
    it loads the config, so the config's define of it (guarded or not,
    and `__DIR__` is the parent's in a config one level up) never takes.
    */
    fn constant(&self, name: &str) -> Result<Value, Unresolved> {
        if name == ConfigKey::Abspath.to_string() {
            let mut s = self.abspath.to_string_lossy().into_owned();
            if !s.ends_with('/') {
                s.push('/');
            }
            return Ok(Value::Str(s));
        }
        self.consts.get(name).cloned().ok_or(Unresolved)
    }
}

impl Eval<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.kind)
    }

    fn next(&mut self) -> Option<&Tok> {
        let t = self.toks.get(self.pos).map(|t| &t.kind);
        self.pos += 1;
        t
    }

    fn expect(&mut self, want: Tok) -> Result<(), Unresolved> {
        match self.next() {
            Some(t) if *t == want => Ok(()),
            _ => Err(Unresolved),
        }
    }

    /// `term ('.' term)*`, no deeper than [MAX_EXPR_DEPTH] and no longer than [MAX_VALUE_BYTES].
    fn concat(&mut self) -> Result<Value, Unresolved> {
        if self.depth >= MAX_EXPR_DEPTH {
            return Err(Unresolved);
        }
        self.depth += 1;
        let value = self.concat_terms();
        self.depth -= 1;
        value
    }

    fn concat_terms(&mut self) -> Result<Value, Unresolved> {
        let mut value = self.term()?;
        while self.peek() == Some(&Tok::Dot) {
            self.pos += 1;
            let rhs = self.term()?;
            let joined: String = value.to_php_string() + &rhs.to_php_string();
            if joined.len() > MAX_VALUE_BYTES {
                return Err(Unresolved);
            }
            value = Value::Str(joined);
        }
        Ok(value)
    }

    fn term(&mut self) -> Result<Value, Unresolved> {
        let tok = self.next().ok_or(Unresolved)?.clone();
        match tok {
            Tok::Str(s) => Ok(Value::Str(s)),
            Tok::Int(i) => Ok(Value::Int(i)),
            Tok::Var(name) => self.parser.vars.get(&name).cloned().ok_or(Unresolved),
            Tok::LParen => {
                let v = self.concat()?;
                self.expect(Tok::RParen)?;
                Ok(v)
            }
            Tok::Ident(name) if name == "Config" && self.peek() == Some(&Tok::Scope) => {
                self.config_get()
            }
            Tok::Ident(name) => self.ident(&name),
            Tok::Interp
            | Tok::Dot
            | Tok::Comma
            | Tok::RParen
            | Tok::LBrace
            | Tok::RBrace
            | Tok::Semi
            | Tok::Assign
            | Tok::ConcatAssign
            | Tok::CoalesceAssign
            | Tok::OpAssign
            | Tok::Scope
            | Tok::Other => Err(Unresolved),
        }
    }

    /// Bedrock's `Config::get('NAME')`, the `Config` consumed: the constant defined so far.
    fn config_get(&mut self) -> Result<Value, Unresolved> {
        self.expect(Tok::Scope)?;
        match self.next() {
            Some(Tok::Ident(f)) if f == "get" => {}
            _ => return Err(Unresolved),
        }
        self.expect(Tok::LParen)?;
        let name = match self.next() {
            Some(Tok::Str(name)) => name.clone(),
            _ => return Err(Unresolved),
        };
        self.expect(Tok::RParen)?;
        self.parser.constant(&name)
    }

    /// A bare word: a magic constant, a keyword literal, a function call, or a constant.
    fn ident(&mut self, name: &str) -> Result<Value, Unresolved> {
        match name {
            "__DIR__" => return Ok(Value::Str(self.dir.to_string_lossy().into_owned())),
            "__FILE__" => return Ok(Value::Str(self.file.to_string_lossy().into_owned())),
            _ => {}
        }
        match name.to_ascii_lowercase().as_str() {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "null" => return Ok(Value::Null),
            _ => {}
        }
        if self.peek() == Some(&Tok::LParen) {
            self.pos += 1;
            return self.call(name);
        }
        self.parser.constant(name)
    }

    /// `name(args)`, with the opening paren consumed.
    fn call(&mut self, name: &str) -> Result<Value, Unresolved> {
        let first = self.concat()?;
        let second = if self.peek() == Some(&Tok::Comma) {
            self.pos += 1;
            Some(self.concat()?)
        } else {
            None
        };
        self.expect(Tok::RParen)?;
        let s = first.to_php_string();
        let out = match name {
            "dirname" => {
                let levels = match second {
                    None => 1,
                    Some(Value::Int(n)) if n >= 1 => n,
                    Some(_) => return Err(Unresolved),
                };
                // as PHP: a path that has no parent left is its own, however many levels are asked
                let mut p = s;
                for _ in 0..levels {
                    let up: String = php_dirname(&p);
                    if up == p {
                        break;
                    }
                    p = up;
                }
                p
            }
            "realpath" => s,
            "rtrim" | "trim" | "ltrim" | "untrailingslashit" => {
                let chars: Vec<char> = match &second {
                    Some(v) => v.to_php_string().chars().collect(),
                    None if name == "untrailingslashit" => vec!['/', '\\'],
                    None => vec![' ', '\t', '\n', '\r', '\0', '\x0b'],
                };
                let f = |c: char| chars.contains(&c);
                match name {
                    "ltrim" => s.trim_start_matches(f).to_string(),
                    "trim" => s.trim_matches(f).to_string(),
                    _ => s.trim_end_matches(f).to_string(),
                }
            }
            _ => return Err(Unresolved),
        };
        Ok(Value::Str(out))
    }
}

/// The expression as written, on one line and no longer than a report line.
fn one_line(text: &str) -> String {
    const MAX: usize = 100;
    let joined: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= MAX {
        return joined;
    }
    let cut: String = joined.chars().take(MAX - 1).collect();
    format!("{cut}\u{2026}")
}

/// PHP's `dirname()`: the parent, `/` for a top-level path, `.` for a bare name.
fn php_dirname(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.starts_with('/') {
            "/".into()
        } else {
            ".".into()
        };
    }
    match trimmed.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => trimmed[..i].trim_end_matches('/').to_string(),
        None => ".".into(),
    }
}

/**
A path string as PHP concatenation leaves it, tidied: repeated slashes
and `.` components dropped, `..` popped lexically (no symlink awareness,
which is the same approximation `dirname(__DIR__) . '/../x'` makes).
*/
fn clean_path(s: &str) -> PathBuf {
    let absolute = s.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for comp in s.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            c => parts.push(c),
        }
    }
    let joined = parts.join("/");
    PathBuf::from(if absolute {
        format!("/{joined}")
    } else {
        joined
    })
}

fn is_call_open(toks: &[Token], at: usize) -> bool {
    matches!(toks.get(at).map(|t| &t.kind), Some(Tok::LParen))
}

/// A keyword whose statement or block runs only sometimes.
fn is_branch_keyword(name: &str) -> bool {
    BRANCH_KEYWORDS.iter().any(|keyword| name.eq_ignore_ascii_case(keyword))
}

/// `NAME` when the tokens at `at` are `if ( ! defined ( 'NAME' ) )`.
fn guarded_constant(toks: &[Token], at: usize) -> Option<String> {
    let kinds: Vec<&Tok> = toks.get(at..at + 8)?.iter().map(|t| &t.kind).collect();
    match kinds.as_slice() {
        [Tok::Ident(keyword), Tok::LParen, Tok::Other, Tok::Ident(function), Tok::LParen, Tok::Str(name), Tok::RParen, Tok::RParen]
            if keyword.eq_ignore_ascii_case("if") && function.eq_ignore_ascii_case("defined") =>
        {
            Some(name.clone())
        }
        _ => None,
    }
}

fn is_include_keyword(name: &str) -> bool {
    matches!(name, "require" | "require_once" | "include" | "include_once")
}

/* ===== lexer ===== */

/// Tokenise PHP source, dropping whitespace, open/close tags and comments.
fn lex(src: &str) -> Vec<Token> {
    let bytes = src.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        let kind = match c {
            b' ' | b'\t' | b'\n' | b'\r' => {
                i += 1;
                continue;
            }
            b'<' if src[i..].starts_with("<?php") => {
                i += 5;
                continue;
            }
            b'<' if src[i..].starts_with("<?=") => {
                i += 3;
                continue;
            }
            b'<' if src[i..].starts_with("<?") => {
                i += 2;
                continue;
            }
            b'?' if src[i..].starts_with("?>") => {
                i += 2;
                continue;
            }
            b'#' => {
                i = line_end(src, i);
                continue;
            }
            b'/' if src[i..].starts_with("//") => {
                i = line_end(src, i);
                continue;
            }
            b'/' if src[i..].starts_with("/*") => {
                i = src[i + 2..].find("*/").map_or(src.len(), |n| i + 2 + n + 2);
                continue;
            }
            b'\'' => {
                let (s, end) = lex_single(src, i + 1);
                i = end;
                Tok::Str(s)
            }
            b'"' => {
                let (s, end) = lex_double(src, i + 1);
                i = end;
                match s {
                    Some(s) => Tok::Str(s),
                    None => Tok::Interp,
                }
            }
            b'$' if bytes.get(i + 1).is_some_and(|b| is_ident_start(*b)) => {
                let end = ident_end(bytes, i + 1);
                let name = src[i + 1..end].to_string();
                i = end;
                Tok::Var(name)
            }
            b'\\' if bytes.get(i + 1).is_some_and(|b| is_ident_start(*b)) => {
                // a leading namespace separator: `\dirname(...)` is `dirname(...)`
                i += 1;
                continue;
            }
            _ if is_ident_start(c) => {
                let end = ident_end(bytes, i);
                let name = src[i..end].to_string();
                i = end;
                Tok::Ident(name)
            }
            b'0'..=b'9' => {
                let mut end = i;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                let kind = src[i..end].parse().map_or(Tok::Other, Tok::Int);
                i = end;
                kind
            }
            b'.' => {
                i += 1;
                if bytes.get(i) == Some(&b'=') {
                    i += 1;
                    Tok::ConcatAssign
                } else {
                    Tok::Dot
                }
            }
            b'?' if bytes[i..].starts_with(b"??=") => {
                i += 3;
                Tok::CoalesceAssign
            }
            // `**=`, `<<=` and `>>=` before the one-character operators, and before `<=` and `>=`
            _ if SHIFT_ASSIGNS.iter().any(|op| bytes[i..].starts_with(op)) => {
                i += 3;
                Tok::OpAssign
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'&' | b'|' if bytes.get(i + 1) == Some(&b'=') => {
                i += 2;
                Tok::OpAssign
            }
            b',' => {
                i += 1;
                Tok::Comma
            }
            b'(' => {
                i += 1;
                Tok::LParen
            }
            b')' => {
                i += 1;
                Tok::RParen
            }
            b'{' => {
                i += 1;
                Tok::LBrace
            }
            b'}' => {
                i += 1;
                Tok::RBrace
            }            b';' => {
                i += 1;
                Tok::Semi
            }
            b':' if bytes.get(i + 1) == Some(&b':') => {
                i += 2;
                Tok::Scope
            }
            b'=' => {
                i += 1;
                if matches!(bytes.get(i), Some(b'=' | b'>')) {
                    i += 1;
                    while bytes.get(i) == Some(&b'=') {
                        i += 1;
                    }
                    Tok::Other
                } else {
                    Tok::Assign
                }
            }
            b'!' | b'<' | b'>' if bytes.get(i + 1) == Some(&b'=') => {
                i += 2;
                while bytes.get(i) == Some(&b'=') {
                    i += 1;
                }
                Tok::Other
            }
            _ => {
                i += src[i..].chars().next().map_or(1, char::len_utf8);
                Tok::Other
            }
        };
        toks.push(Token {
            kind,
            span: start..i,
        });
    }
    toks
}

fn line_end(src: &str, from: usize) -> usize {
    src[from..]
        .find(['\n', '\r'])
        .map_or(src.len(), |n| from + n)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn ident_end(bytes: &[u8], from: usize) -> usize {
    let mut end = from;
    while end < bytes.len()
        && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] >= 0x80)
    {
        end += 1;
    }
    end
}

/// A single-quoted string body from `from`: only `\'` and `\\` are escapes.
fn lex_single(src: &str, from: usize) -> (String, usize) {
    let mut out = String::new();
    let mut chars = src[from..].char_indices();
    while let Some((off, c)) = chars.next() {
        match c {
            '\'' => return (out, from + off + 1),
            '\\' => match chars.next() {
                Some((_, '\'')) => out.push('\''),
                Some((_, '\\')) => out.push('\\'),
                Some((_, other)) => {
                    out.push('\\');
                    out.push(other);
                }
                None => break,
            },
            c => out.push(c),
        }
    }
    (out, src.len())
}

/**
A double-quoted string body from `from`, its escapes read as PHP reads
them. [None] when it interpolates a variable, which this module does not
evaluate: at a `$` before a name's first character or a `{`, and at
`{$`. Any other `$` is itself, as in a password. An octal or hex escape
past ASCII is a byte to PHP and the character of that number here,
which is all a string can hold.
*/
fn lex_double(src: &str, from: usize) -> (Option<String>, usize) {
    let mut out = String::new();
    let mut interpolates = false;
    let mut chars = src[from..].char_indices().peekable();
    while let Some((off, c)) = chars.next() {
        let next: Option<char> = chars.peek().map(|&(_, c)| c);
        match c {
            '"' => return ((!interpolates).then_some(out), from + off + 1),
            '$' => {
                interpolates |= next.is_some_and(|n| n == '{' || n == '_' || n.is_ascii_alphabetic() || !n.is_ascii());
                out.push(c);
            }
            '{' => {
                interpolates |= next == Some('$');
                out.push(c);
            }
            '\\' => match chars.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push('\t'),
                Some((_, 'r')) => out.push('\r'),
                Some((_, 'v')) => out.push('\x0b'),
                Some((_, 'e')) => out.push('\x1b'),
                Some((_, 'f')) => out.push('\x0c'),
                Some((_, other @ ('\\' | '"' | '$'))) => out.push(other),
                Some((_, first @ '0'..='7')) => {
                    // up to three octal digits, the value taken as a byte
                    let mut value: u32 = first.to_digit(8).unwrap_or(0);
                    for _ in 0..2 {
                        match chars.peek().and_then(|&(_, c)| c.to_digit(8)) {
                            Some(digit) => {
                                value = value * 8 + digit;
                                chars.next();
                            }
                            None => break,
                        }
                    }
                    out.push(char::from((value & 0xff) as u8));
                }
                Some((_, 'x')) => {
                    // one or two hex digits; none, and the backslash and the x are themselves
                    let mut value: Option<u32> = None;
                    for _ in 0..2 {
                        match chars.peek().and_then(|&(_, c)| c.to_digit(16)) {
                            Some(digit) => {
                                value = Some(value.unwrap_or(0) * 16 + digit);
                                chars.next();
                            }
                            None => break,
                        }
                    }
                    match value {
                        Some(value) => out.push(char::from(value as u8)),
                        None => out.push_str("\\x"),
                    }
                }
                Some((at, 'u')) => match unicode_escape(&src[from + at + 1..]) {
                    Some((c, len)) => {
                        out.push(c);
                        // the braces and the digits between them
                        for _ in 0..len {
                            chars.next();
                        }
                    }
                    None => out.push_str("\\u"),
                },
                Some((_, other)) => {
                    out.push('\\');
                    out.push(other);
                }
                None => break,
            },
            c => out.push(c),
        }
    }
    ((!interpolates).then_some(out), src.len())
}

/// The `{hex}` of a `\u{hex}` escape at the start of `rest`: the character, and how many characters it took.
fn unicode_escape(rest: &str) -> Option<(char, usize)> {
    let digits: &str = rest.strip_prefix('{')?.split_once('}')?.0;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let c: char = char::from_u32(u32::from_str_radix(digits, 16).ok()?)?;
    Some((c, digits.len() + 2))
}

/* ===== tests ===== */

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/srv/site";

    fn parse(text: &str) -> (WpConfig, Vec<PathBuf>) {
        let mut p = ConfigParser::new(Path::new(ROOT));
        let includes = p.feed(Path::new("/srv/site/wp-config.php"), text);
        (p.finish(), includes)
    }

    #[test]
    fn stock_config() {
        let text = r#"<?php
/** The name of the database for WordPress */
define( 'DB_NAME', 'wp_db' );
define( 'DB_USER', 'wp' );
define( 'DB_PASSWORD', 'p@ss;word' );
define( 'DB_HOST', 'localhost' );
$table_prefix = 'wp_';
define( 'WP_DEBUG', false );
/* That's all, stop editing! Happy publishing. */
if ( ! defined( 'ABSPATH' ) ) {
	define( 'ABSPATH', __DIR__ . '/' );
}
require_once ABSPATH . 'wp-settings.php';
"#;
        let (cfg, includes) = parse(text);
        assert_eq!(cfg.path.as_deref(), Some(Path::new("/srv/site/wp-config.php")));
        assert_eq!(cfg.table_prefix.as_deref(), Some("wp_"));
        assert_eq!(cfg.content_dir, None);
        assert!(!cfg.multisite);
        assert!(cfg.unresolved.is_empty());
        assert!(cfg.unresolved_includes.is_empty());
        assert_eq!(includes, vec![PathBuf::from("/srv/site/wp-settings.php")]);
        assert_eq!(cfg.content_dir(Path::new(ROOT)), Path::new("/srv/site/wp-content"));
        #[cfg(feature = "db")]
        {
            let db = cfg.db.expect("credentials");
            assert_eq!(db.login.as_ref().expect("a login").password, "p@ss;word");
            assert_eq!(db.host, "localhost");
            assert!(!format!("{db:?}").contains("p@ss"), "{db:?}");
        }
    }

    /// The database's name is kept without the login: a `--db-defaults-file` login may stand in for it.
    #[cfg(feature = "db")]
    #[test]
    fn a_name_without_a_login() {
        let (cfg, _) = parse("define('DB_NAME', 'shop');\ndefine('DB_USER', 'shop');\ndefine('DB_PASSWORD', getenv('PW'));");
        let db = cfg.db.expect("the database");
        assert_eq!((db.name.as_str(), db.host.as_str(), db.login), ("shop", "localhost", None));
        assert_eq!(cfg.unresolved, [ConfigKey::DbPassword]);
        let (cfg, _) = parse("define('DB_USER', 'shop');\ndefine('DB_PASSWORD', 'pw');");
        assert_eq!(cfg.db, None, "no name, no database");
    }

    #[test]
    fn relocated_content_and_plugins() {
        let text = r#"
define('WP_CONTENT_DIR', dirname(__FILE__) . '/content');
define('WP_PLUGIN_DIR', WP_CONTENT_DIR . '/plugins');
define('WPMU_PLUGIN_DIR', ABSPATH . 'mu');
define('WP_CONTENT_DIR', '/ignored/second/define');
"#;
        let (cfg, _) = parse(text);
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/site/content")));
        assert_eq!(cfg.plugin_dir.as_deref(), Some(Path::new("/srv/site/content/plugins")));
        assert_eq!(cfg.mu_plugin_dir.as_deref(), Some(Path::new("/srv/site/mu")));
        assert_eq!(cfg.plugin_dir(Path::new("/x")), Path::new("/srv/site/content/plugins"));
    }

    /// `wp-load.php` has defined `ABSPATH` by the time the config runs: the config's own define never takes.
    #[test]
    fn abspath_is_the_root_whatever_the_file_defines() {
        let text = r#"
define('ABSPATH', '/elsewhere/wp/');
define('WP_CONTENT_DIR', ABSPATH . 'wp-content');
"#;
        let (cfg, _) = parse(text);
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/site/wp-content")));
        // the stock lines in a config one level up, where `__DIR__` is the parent's
        let mut p = ConfigParser::new(Path::new("/srv/site/public"));
        p.feed(
            Path::new("/srv/site/wp-config.php"),
            "if ( ! defined( 'ABSPATH' ) ) {\n\tdefine( 'ABSPATH', __DIR__ . '/' );\n}\ndefine('WP_CONTENT_DIR', ABSPATH . 'wp-content');",
        );
        assert_eq!(p.finish().content_dir.as_deref(), Some(Path::new("/srv/site/public/wp-content")));
    }

    #[test]
    fn bedrock_two_files() {
        let mut p = ConfigParser::new(Path::new("/srv/site/web/wp"));
        let wp_config = r#"<?php
require_once dirname(__DIR__) . '/config/application.php';
require_once ABSPATH . 'wp-settings.php';
"#;
        let includes = p.feed(Path::new("/srv/site/web/wp-config.php"), wp_config);
        assert_eq!(
            includes,
            vec![
                PathBuf::from("/srv/site/config/application.php"),
                PathBuf::from("/srv/site/web/wp/wp-settings.php")
            ]
        );
        let application = r#"<?php
use Roots\WPConfig\Config;
use function Env\env;

$root_dir = dirname(__DIR__);
$webroot_dir = $root_dir . '/web';
Env::$options |= Env::USE_ENV_ARRAY;
$dotenv = Dotenv\Dotenv::createUnsafeImmutable($root_dir);
define('WP_ENV', env('WP_ENV') ?: 'production');
Config::define('WP_HOME', env('WP_HOME'));
Config::define('WP_SITEURL', env('WP_SITEURL') ?: Config::get('WP_HOME') . '/wp');
Config::define('CONTENT_DIR', '/app');
Config::define('WP_CONTENT_DIR', $webroot_dir . Config::get('CONTENT_DIR'));
Config::define('WP_CONTENT_URL', Config::get('WP_HOME') . Config::get('CONTENT_DIR'));
Config::define('DB_NAME', env('DB_NAME'));
$table_prefix = env('DB_PREFIX') ?: 'wp_';
if (file_exists($env_config = __DIR__ . '/environments/' . WP_ENV . '.php')) {
    require_once $env_config;
}
Config::apply();
if (!defined('ABSPATH')) {
    define('ABSPATH', $webroot_dir . '/wp/');
}
"#;
        let includes = p.feed(Path::new("/srv/site/config/application.php"), application);
        assert!(includes.is_empty());
        let cfg = p.finish();
        assert_eq!(cfg.path.as_deref(), Some(Path::new("/srv/site/web/wp-config.php")));
        assert_eq!(cfg.included, vec![PathBuf::from("/srv/site/config/application.php")]);
        assert_eq!(
            cfg.content_dir.as_deref(),
            Some(Path::new("/srv/site/web/app")),
            "Config::get('CONTENT_DIR') reads the constant defined just before"
        );
        assert_eq!(cfg.unresolved, vec![ConfigKey::DbName, ConfigKey::TablePrefix]);
        assert_eq!(cfg.unresolved_includes, vec!["$env_config"]);
    }

    #[test]
    fn bedrock_with_plain_variables_resolves() {
        let mut p = ConfigParser::new(Path::new("/srv/site/web/wp"));
        let application = r#"
$root_dir = dirname(__DIR__);
$webroot_dir = $root_dir . '/web';
Config::define('WP_CONTENT_DIR', $webroot_dir . '/app');
"#;
        p.feed(Path::new("/srv/site/config/application.php"), application);
        assert_eq!(p.finish().content_dir.as_deref(), Some(Path::new("/srv/site/web/app")));
    }

    #[test]
    fn debian_layout_include_is_reported() {
        let text = r#"<?php
$debian_server = $_SERVER['HTTP_HOST'];
$debian_file = '/etc/wordpress/config-'.strtolower($debian_server).'.php';
if (file_exists($debian_file)) {
	require_once($debian_file);
} else {
	echo "Neither $debian_file nor the default config exists.";
	exit(1);
}
require_once(ABSPATH . 'wp-settings.php');
"#;
        let (cfg, includes) = parse(text);
        assert_eq!(cfg.unresolved_includes, vec!["($debian_file)"]);
        assert_eq!(includes, vec![PathBuf::from("/srv/site/wp-settings.php")]);
        assert!(cfg.unresolved.is_empty());
    }

    #[test]
    fn comments_and_urls_do_not_confuse() {
        let text = r#"
// define('WP_CONTENT_DIR', '/commented/out');
# define('WP_CONTENT_DIR', '/hash/comment');
/* define('WP_CONTENT_DIR', '/block/comment'); */
define('WP_HOME', 'http://example.com'); // trailing comment
define("WP_SITEURL", "https://example.com/wp");
define('WP_CONTENT_DIR', __DIR__ . '/real');
"#;
        let (cfg, _) = parse(text);
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/site/real")));
    }

    #[test]
    fn booleans_and_multisite() {
        let (cfg, _) = parse("define('MULTISITE', true);\ndefine('SUBDOMAIN_INSTALL', false);");
        assert!(cfg.multisite && !cfg.subdomain_install);
        let (cfg, _) = parse("define('MULTISITE', 'true');\ndefine('SUBDOMAIN_INSTALL', 0);");
        assert!(cfg.multisite && !cfg.subdomain_install);
        let (cfg, _) = parse("define('MULTISITE', TRUE);");
        assert!(cfg.multisite);
        // is_multisite(): the constants of the networks older than MULTISITE make one, whatever they hold
        for legacy in ["define('VHOST', 'no');", "define('SUNRISE', getenv('S'));", "define('SUBDOMAIN_INSTALL', false);"] {
            assert!(parse(legacy).0.multisite, "{legacy}");
        }
        // and MULTISITE, where it is defined, decides alone
        assert!(!parse("define('MULTISITE', false);\ndefine('SUNRISE', 'on');").0.multisite);
        let (cfg, _) = parse("define('MULTISITE', getenv('M'));\ndefine('SUNRISE', 'on');");
        assert_eq!((cfg.multisite, cfg.unresolved), (false, vec![ConfigKey::Multisite]));
        assert!(!parse("define('WP_DEBUG', true);").0.multisite);
    }

    #[test]
    fn unresolvable_expressions_are_listed() {
        let (cfg, _) = parse("define('WP_CONTENT_DIR', getenv('CONTENT'));");
        assert_eq!(cfg.content_dir, None);
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse("define('WP_CONTENT_DIR', $_SERVER['DOCUMENT_ROOT'] . '/content');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse("define('WP_CONTENT_DIR', \"$root/content\");");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse("define('WP_CONTENT_DIR', $undefined . '/content');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse("define('WP_CONTENT_DIR', UNKNOWN_CONST . '/content');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse("define('WP_CONTENT_DIR', Config::get('NOPE') . '/content');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse(
            "require_once\n\t$x . 'a very long expression that keeps going on and on and on and on and on and on and on and on and on and on';",
        );
        assert_eq!(cfg.unresolved_includes[0].chars().count(), 100);
        assert!(!cfg.unresolved_includes[0].contains('\n'));
        let (cfg, _) = parse("define('WP_CONTENT_DIR', __DIR__ . '/a' ?: '/b');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse("define('WP_CONTENT_DIR', '');");
        assert_eq!(cfg.content_dir, None, "an empty path is no path");
        assert!(cfg.unresolved.is_empty());
    }

    #[test]
    fn functions_and_path_cleaning() {
        let (cfg, _) =
            parse("define('WP_CONTENT_DIR', rtrim(__DIR__, '/') . '/../shared//content/./');");
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/shared/content")));
        let (cfg, _) = parse("define('WP_CONTENT_DIR', dirname(__DIR__, 2) . '/content');");
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/content")));
        let (cfg, _) =
            parse("define('WP_CONTENT_DIR', realpath(dirname(dirname(__FILE__))) . '/content');");
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/content")));
        let (cfg, _) = parse("define('WP_CONTENT_DIR', untrailingslashit(__DIR__ . '/') . '/c');");
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/site/c")));
        let (cfg, _) = parse("define('WP_CONTENT_DIR', \\dirname(__DIR__) . \"/c\\t\");");
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/c\t")));
    }

    /// A config written to exhaust the scanner is one more expression it does not evaluate.
    #[test]
    fn hostile_expressions_are_left_unevaluated() {
        // parentheses as deep as the read cap allows
        let deep = format!("define('WP_CONTENT_DIR', {}'/c'{});", "(".repeat(100_000), ")".repeat(100_000));
        let (cfg, _) = parse(&deep);
        assert_eq!((cfg.content_dir, cfg.unresolved), (None, vec![ConfigKey::WpContentDir]));
        let calls = format!("define('WP_CONTENT_DIR', {}__DIR__{});", "dirname(".repeat(1_000), ")".repeat(1_000));
        assert_eq!(parse(&calls).0.unresolved, vec![ConfigKey::WpContentDir]);
        // within the limit they are what they were
        let nested = format!("define('WP_CONTENT_DIR', {}'/c'{});", "(".repeat(40), ")".repeat(40));
        assert_eq!(parse(&nested).0.content_dir.as_deref(), Some(Path::new("/c")));

        // more levels than the path has: PHP stops at the top, at once
        let (cfg, _) = parse("define('WP_CONTENT_DIR', dirname(__DIR__, 9223372036854775807) . 'c');");
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/c")));

        // a value doubled line after line
        let mut doubling = String::from("$a = 'xxxxxxxxxxxxxxxx';\n");
        doubling.push_str(&"$a = $a . $a . $a . $a . $a . $a . $a . $a;\n".repeat(40));
        doubling.push_str("define('WP_CONTENT_DIR', '/c' . $a);\n$table_prefix = 'wp_';");
        let (cfg, _) = parse(&doubling);
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        assert_eq!(cfg.table_prefix.as_deref(), Some("wp_"), "the rest of the file is still read");
    }

    #[test]
    fn string_escapes() {
        assert_eq!(lex_single(r"it\'s\\ x' rest", 0).0, r"it's\ x");
        assert_eq!(lex_single(r"a\nb'", 0).0, r"a\nb");
        assert_eq!(lex_double(r#"a\"b\\c\$d\n" rest"#, 0).0.as_deref(), Some("a\"b\\c$d\n"));
        assert_eq!(lex_double(r#"$var/x""#, 0).0, None);
        assert_eq!(lex_double(r#"{$var}""#, 0).0, None);
        assert_eq!(lex_double(r#"${var}""#, 0).0, None);
        assert_eq!(lex_double(r#"a $_x""#, 0).0, None);
        // a `$` PHP does not take for a variable is itself: a password's
        for literal in [r#"pa$5w0rd$"#, r#"cost: $ 5"#, r#"a{b}$"#, r#"$$"#, r#"{ $"#] {
            assert_eq!(lex_double(&format!("{literal}\""), 0).0.as_deref(), Some(literal), "{literal}");
        }
        // the escapes of a double-quoted string
        assert_eq!(lex_double(r#"\x41\101\u{e9}\e\v\f\0\x4g\xg\u{}\8""#, 0).0.as_deref(), Some("AA\u{e9}\x1b\x0b\x0c\0\x04g\\xg\\u{}\\8"));
    }

    #[test]
    fn php_dirname_matches_php() {
        assert_eq!(php_dirname("/srv/site/web"), "/srv/site");
        assert_eq!(php_dirname("/srv/site/web/"), "/srv/site");
        assert_eq!(php_dirname("/srv"), "/");
        assert_eq!(php_dirname("/"), "/");
        assert_eq!(php_dirname("file.php"), ".");
        assert_eq!(php_dirname(""), ".");
    }

    #[test]
    fn clean_path_cases() {
        assert_eq!(clean_path("/a//b/./c/"), Path::new("/a/b/c"));
        assert_eq!(clean_path("/a/b/../c"), Path::new("/a/c"));
        assert_eq!(clean_path("/../a"), Path::new("/a"));
        assert_eq!(clean_path("a/../../b"), Path::new("../b"));
        assert_eq!(clean_path("/"), Path::new("/"));
    }

    /// A constant defined to two values in two branches is not the first one's: which branch ran is not known.
    #[test]
    fn defines_in_branches_that_disagree() {
        let content = |src: &str| {
            let (cfg, _) = parse(src);
            (cfg.content_dir.map(|p| p.to_string_lossy().into_owned()), cfg.unresolved)
        };
        let unresolved = (None, vec![ConfigKey::WpContentDir]);
        for src in [
            "if (getenv('STAGE')) { define('WP_CONTENT_DIR', '/a'); } else { define('WP_CONTENT_DIR', '/b'); }",
            "if (getenv('STAGE')) define('WP_CONTENT_DIR', '/a'); else define('WP_CONTENT_DIR', '/b');",
            "if (getenv('STAGE')) {\n define('WP_CONTENT_DIR', '/a');\n}\ndefine('WP_CONTENT_DIR', '/b');",
            "switch ($env) { case 'a': define('WP_CONTENT_DIR', '/a'); break; default: define('WP_CONTENT_DIR', getenv('C')); }",
            "function f() { define('WP_CONTENT_DIR', '/a'); }\nconst WP_CONTENT_DIR = '/b';",
        ] {
            assert_eq!(content(src), unresolved, "{src}");
        }
        let first = |path: &str| (Some(path.to_string()), vec![]);
        for (src, kept) in [
            // one define in a branch, or the same value in each, is that value
            ("if (getenv('STAGE')) { define('WP_CONTENT_DIR', '/a'); }", "/a"),
            ("if ($x) { define('WP_CONTENT_DIR', '/a'); } else { define('WP_CONTENT_DIR', '/a'); }", "/a"),
            // the first at the top always ran: what comes after never takes
            ("define('WP_CONTENT_DIR', '/a');\nif ($x) { define('WP_CONTENT_DIR', '/b'); }", "/a"),
            // the guard is no branch for the constant it guards, with braces or without
            ("if (!defined('WP_CONTENT_DIR')) { define('WP_CONTENT_DIR', '/a'); }\ndefine('WP_CONTENT_DIR', '/b');", "/a"),
            ("if ( ! defined( 'WP_CONTENT_DIR' ) )\n\tdefine( 'WP_CONTENT_DIR', '/a' );\ndefine('WP_CONTENT_DIR', '/b');", "/a"),
            ("defined('WP_CONTENT_DIR') || define('WP_CONTENT_DIR', '/a');\ndefine('WP_CONTENT_DIR', '/b');", "/a"),
            // a keyword's statement ends at its `;`: the next one is at the top again
            ("if ($x) $y = 1;\ndefine('WP_CONTENT_DIR', '/a');\ndefine('WP_CONTENT_DIR', '/b');", "/a"),
            ("if ($x) { $y = 1; }\ndefine('WP_CONTENT_DIR', '/a');\nif ($z) { define('WP_CONTENT_DIR', '/b'); }", "/a"),
        ] {
            assert_eq!(content(src), first(kept), "{src}");
        }
        // a guard for another constant, or a branch inside the guard, is a branch
        let (cfg, _) = parse("if (!defined('OTHER')) { define('WP_CONTENT_DIR', '/a'); }\ndefine('WP_CONTENT_DIR', '/b');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
        let (cfg, _) = parse("if (!defined('WP_CONTENT_DIR')) { if ($x) define('WP_CONTENT_DIR', '/a'); }\ndefine('WP_CONTENT_DIR', '/b');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::WpContentDir]);
    }

    #[test]
    fn the_other_assignments() {
        let prefix = |src: &str| parse(src).0.table_prefix;
        assert_eq!(prefix("$table_prefix ??= 'wp_';").as_deref(), Some("wp_"));
        assert_eq!(prefix("$table_prefix = 'a_';\n$table_prefix ??= 'b_';").as_deref(), Some("a_"));
        assert_eq!(prefix("$table_prefix = null;\n$table_prefix ??= 'b_';").as_deref(), Some("b_"));
        // onto a value not evaluated nothing is known, joined or kept
        for src in ["$table_prefix = getenv('P');\n$table_prefix .= 'x';", "$table_prefix = getenv('P');\n$table_prefix ??= 'x';"] {
            assert_eq!(prefix(src), None, "{src}");
        }
        // an operator not followed leaves the variable unknown, not at its old value
        for op in ["+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "<<=", ">>=", "**="] {
            let (cfg, _) = parse(&format!("$table_prefix = 'wp_';\n$table_prefix {op} 1;"));
            assert_eq!((cfg.table_prefix, cfg.unresolved), (None, vec![ConfigKey::TablePrefix]), "{op}");
        }
        // and none of them is a comparison or an arrow
        let (cfg, _) = parse("if ($a <= 1 || $a >= 2 || $a != 3) {}\n$x = ['k' => 'v'];\n$table_prefix = 'wp_';");
        assert_eq!(cfg.table_prefix.as_deref(), Some("wp_"));
    }

    #[test]
    fn const_defines_as_define_does() {
        let (cfg, _) = parse("const DB_NAME = 'wp', DB_USER = 'u';\nCONST DB_PASSWORD = 'p' . 'w';\nconst WP_CONTENT_DIR = __DIR__ . '/c';\ndefine('DB_NAME', 'late');");
        assert_eq!(cfg.content_dir.as_deref(), Some(Path::new("/srv/site/c")));
        #[cfg(feature = "db")]
        {
            let db = cfg.db.expect("the credentials");
            let login = db.login.as_ref().map(|l| (l.user.as_str(), l.password.as_str()));
            assert_eq!((db.name.as_str(), login), ("wp", Some(("u", "pw"))), "the first define of DB_NAME");
        }
        let (cfg, _) = parse("const DB_NAME = getenv('N');");
        assert_eq!(cfg.unresolved, vec![ConfigKey::DbName]);
    }

    #[test]
    fn assignment_is_not_comparison() {
        let (cfg, _) = parse(
            "if ($table_prefix == 'x') {}\n$table_prefix = 'real_';\n$table_prefix .= 'more';",
        );
        assert_eq!(cfg.table_prefix.as_deref(), Some("real_more"), "joined on, not replaced");
        let (cfg, _) = parse("$table_prefix = getenv('P');");
        assert_eq!(cfg.table_prefix, None);
        assert_eq!(cfg.unresolved, vec![ConfigKey::TablePrefix]);
    }

    #[test]
    fn serde_shape() {
        let (cfg, _) = parse("define('WP_CONTENT_DIR', getenv('X'));\n$table_prefix = 'wp_';");
        let json = serde_json::to_string(&cfg).unwrap();
        assert_eq!(
            json,
            r#"{"path":"/srv/site/wp-config.php","table_prefix":"wp_","unresolved":["WP_CONTENT_DIR"]}"#
        );
        let back: WpConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(serde_json::to_string(&WpConfig::default()).unwrap(), "{}");
    }
}
