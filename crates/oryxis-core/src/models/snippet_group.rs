//! Snippet groups inside groups (issue #348).
//!
//! A snippet's group is a name, not an entity (see
//! [`Snippet::group`](super::Snippet::group)), and nesting keeps it so:
//! the name holds the whole path, written the way host groups show theirs
//! (`MySQL / TiDB / Session`). Nothing new to store, sync or export, and
//! a build that knows no nesting shows the path as the name of one group.
//!
//! The separator is a slash with a space on each side: `TCP/IP` is one
//! name. Names compare ASCII case-insensitively, as flat groups always
//! did, so `mysql / tidb` and `MySQL / TiDB` are the same group.

/// What stands between two levels, the one `Group::path_of` writes.
pub const SNIPPET_GROUP_SEPARATOR: &str = " / ";

/// The levels of `path`, outermost first. Never empty for a non-blank
/// path: one made of nothing but separators reads as a single odd name,
/// so its snippets stay reachable.
pub fn snippet_group_levels(path: &str) -> Vec<&str> {
    let path = path.trim();
    let mut levels: Vec<&str> = Vec::new();
    for part in path.split(SNIPPET_GROUP_SEPARATOR) {
        let mut part = part.trim();
        // What is left of doubled and dangling separators ("a / / b",
        // "a /", "/ a").
        while let Some(rest) = part.strip_prefix("/ ") {
            part = rest.trim_start();
        }
        while let Some(rest) = part.strip_suffix(" /") {
            part = rest.trim_end();
        }
        if !part.is_empty() && part != "/" {
            levels.push(part);
        }
    }
    if levels.is_empty() && !path.is_empty() {
        levels.push(path);
    }
    levels
}

/// `path` with one clean separator between levels; `None` when blank.
/// What the editor saves.
pub fn normalize_snippet_group(path: &str) -> Option<String> {
    let levels = snippet_group_levels(path);
    (!levels.is_empty()).then(|| levels.join(SNIPPET_GROUP_SEPARATOR))
}

/// The innermost level's own name.
pub fn snippet_group_name(path: &str) -> &str {
    snippet_group_levels(path).last().copied().unwrap_or_default()
}

/// The path of the group `path` sits in, `None` at the top level.
pub fn snippet_group_parent(path: &str) -> Option<String> {
    let levels = snippet_group_levels(path);
    (levels.len() > 1).then(|| levels[..levels.len() - 1].join(SNIPPET_GROUP_SEPARATOR))
}

/// Whether `path` is the group `of` or one inside it.
pub fn snippet_group_within(path: &str, of: &str) -> bool {
    let (path, of) = (snippet_group_levels(path), snippet_group_levels(of));
    !of.is_empty()
        && path.len() >= of.len()
        && path.iter().zip(&of).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// `path` after the group `from` became `to` (a rename or a move): the
/// levels below `from` follow it. `None` when `path` is not in `from`, or
/// `to` is blank.
pub fn rebase_snippet_group(path: &str, from: &str, to: &str) -> Option<String> {
    if !snippet_group_within(path, from) {
        return None;
    }
    let mut levels = snippet_group_levels(to);
    if levels.is_empty() {
        return None;
    }
    levels.extend(snippet_group_levels(path).into_iter().skip(snippet_group_levels(from).len()));
    Some(levels.join(SNIPPET_GROUP_SEPARATOR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_splits_on_the_spaced_slash_only() {
        assert_eq!(snippet_group_levels("MySQL / TiDB / Session"), ["MySQL", "TiDB", "Session"]);
        assert_eq!(snippet_group_levels("TCP/IP"), ["TCP/IP"]);
        assert_eq!(snippet_group_levels("Net / TCP/IP"), ["Net", "TCP/IP"]);
        assert!(snippet_group_levels("   ").is_empty());
    }

    #[test]
    fn doubled_and_dangling_separators_are_dropped() {
        for typed in ["a / b", "  a /  b ", "a / b /", "/ a / b", "a / / b", "a / b / / "] {
            assert_eq!(normalize_snippet_group(typed).as_deref(), Some("a / b"), "{typed:?}");
        }
        assert_eq!(normalize_snippet_group(" "), None);
        // Odd, but a snippet filed there must not vanish.
        assert_eq!(normalize_snippet_group("/").as_deref(), Some("/"));
    }

    #[test]
    fn normalizing_twice_changes_nothing() {
        for path in ["a / / b", "/", "/ /", "a/b", "x / y/ / z"] {
            let once = normalize_snippet_group(path).unwrap();
            assert_eq!(normalize_snippet_group(&once), Some(once.clone()), "{path:?}");
        }
    }

    #[test]
    fn name_and_parent() {
        assert_eq!(snippet_group_name("MySQL / TiDB"), "TiDB");
        assert_eq!(snippet_group_parent("MySQL / TiDB / Session").as_deref(), Some("MySQL / TiDB"));
        assert_eq!(snippet_group_parent("MySQL"), None);
    }

    #[test]
    fn within_compares_whole_levels() {
        assert!(snippet_group_within("MySQL / TiDB", "mysql"));
        assert!(snippet_group_within("MySQL", "MySQL"));
        assert!(!snippet_group_within("MySQL 8 / TiDB", "MySQL"));
        assert!(!snippet_group_within("MySQL", "MySQL / TiDB"));
        assert!(!snippet_group_within("MySQL", ""));
    }

    #[test]
    fn rebase_carries_the_levels_below() {
        let moved = |p, from, to| rebase_snippet_group(p, from, to);
        assert_eq!(moved("a / b / c", "a / b", "x").as_deref(), Some("x / c"));
        assert_eq!(moved("A / B", "a / b", "x / y").as_deref(), Some("x / y"));
        assert_eq!(moved("a / bc", "a / b", "x"), None);
        assert_eq!(moved("a / b", "a", " "), None);
    }
}
