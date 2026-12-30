//! The snippet groups as a tree (issue #348), built from the group path
//! each snippet carries: there is no group row to load, a group exists
//! while some snippet names it or a group inside it. The sidebar tree,
//! the vault's folder cards, the group pickers and the keyboard router
//! all read the same build, so they agree on order and spelling.

use oryxis_core::models::{snippet_group_levels, Snippet, SNIPPET_GROUP_SEPARATOR};

/// One group: its own name, its whole path, the groups inside it and the
/// snippets filed directly in it.
#[derive(Debug, Default)]
pub(crate) struct SnippetGroupNode {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) groups: Vec<SnippetGroupNode>,
    /// Indices into the vault's snippets, in display order.
    pub(crate) snippets: Vec<usize>,
    /// Shown snippets here and below.
    pub(crate) count: usize,
}

impl SnippetGroupNode {
    /// The whole tree under a nameless root, which holds the ungrouped
    /// snippets. `shown` is what the search and the tag filter kept, in
    /// display order; a group with none of them below is left out.
    ///
    /// Names come from every snippet in the vault's order, so narrowing
    /// the list never changes how a group is spelled (first spelling
    /// wins, as it did for flat groups).
    pub(crate) fn build(snippets: &[Snippet], shown: &[usize]) -> Self {
        let mut root = Self::default();
        for snip in snippets {
            if let Some(group) = &snip.group {
                root.descend(group);
            }
        }
        for &idx in shown {
            let node = match snippets.get(idx).map(|s| &s.group) {
                Some(Some(group)) => root.descend(group),
                Some(None) => &mut root,
                None => continue,
            };
            node.snippets.push(idx);
        }
        root.settle();
        root
    }

    /// The node at `path`, made level by level when missing.
    fn descend(&mut self, path: &str) -> &mut Self {
        let mut node = self;
        for level in snippet_group_levels(path) {
            let at = match node.groups.iter().position(|g| g.name.eq_ignore_ascii_case(level)) {
                Some(at) => at,
                None => {
                    let path = if node.path.is_empty() {
                        level.to_string()
                    } else {
                        format!("{}{SNIPPET_GROUP_SEPARATOR}{level}", node.path)
                    };
                    node.groups.push(Self { name: level.to_string(), path, ..Self::default() });
                    node.groups.len() - 1
                }
            };
            node = &mut node.groups[at];
        }
        node
    }

    /// Count, drop the groups with nothing to show, order the rest by
    /// name.
    fn settle(&mut self) {
        for group in &mut self.groups {
            group.settle();
        }
        self.groups.retain(|g| g.count > 0);
        self.groups.sort_by_key(|g| g.name.to_lowercase());
        self.count = self.snippets.len() + self.groups.iter().map(|g| g.count).sum::<usize>();
    }

    /// The group at `path`, if it shows anything.
    pub(crate) fn find(&self, path: &str) -> Option<&Self> {
        snippet_group_levels(path)
            .into_iter()
            .try_fold(self, |node, level| {
                node.groups.iter().find(|g| g.name.eq_ignore_ascii_case(level))
            })
    }

    /// The path of every group below, each before the ones inside it.
    pub(crate) fn paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for group in &self.groups {
            out.push(group.path.clone());
            out.extend(group.paths());
        }
        out
    }
}

/// What the "Move to group" picker is about to move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SnippetMove {
    Snippet(uuid::Uuid),
    /// A group with everything in it, by path.
    Group(String),
}

/// The set key of a group: paths compare without case, sets do not.
pub(crate) fn group_key(path: &str) -> String {
    snippet_group_levels(path).join(SNIPPET_GROUP_SEPARATOR).to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snip(label: &str, group: Option<&str>) -> Snippet {
        let mut s = Snippet::new(label, "true");
        s.group = group.map(str::to_string);
        s
    }

    fn all(snippets: &[Snippet]) -> SnippetGroupNode {
        SnippetGroupNode::build(snippets, &(0..snippets.len()).collect::<Vec<_>>())
    }

    #[test]
    fn a_path_makes_every_level() {
        let tree = all(&[
            snip("stats", Some("MySQL / TiDB / Session")),
            snip("slow", Some("MySQL / TiDB")),
            snip("disk", None),
        ]);
        assert_eq!(tree.paths(), ["MySQL", "MySQL / TiDB", "MySQL / TiDB / Session"]);
        assert_eq!(tree.snippets, [2]);
        assert_eq!(tree.count, 3);
        let tidb = tree.find("mysql / tidb").unwrap();
        assert_eq!((tidb.snippets.as_slice(), tidb.count), ([1].as_slice(), 2));
        assert!(tree.find("TiDB").is_none());
    }

    #[test]
    fn spellings_meet_and_the_first_one_shows() {
        let tree = all(&[snip("a", Some("Db / one")), snip("b", Some("DB / One"))]);
        assert_eq!(tree.paths(), ["Db", "Db / one"]);
        assert_eq!(tree.find("db / one").unwrap().snippets, [0, 1]);
    }

    #[test]
    fn a_flat_name_with_a_slash_stays_one_group() {
        assert_eq!(all(&[snip("a", Some("TCP/IP"))]).paths(), ["TCP/IP"]);
    }

    #[test]
    fn a_filter_hides_empty_groups_and_keeps_the_order_given() {
        let snippets =
            [snip("a", Some("x / y")), snip("b", Some("z")), snip("c", Some("X / y"))];
        let tree = SnippetGroupNode::build(&snippets, &[2, 0]);
        assert_eq!(tree.paths(), ["x", "x / y"]);
        assert_eq!(tree.find("x / y").unwrap().snippets, [2, 0]);
    }

    #[test]
    fn every_snippet_is_somewhere_in_the_tree() {
        fn collect(node: &SnippetGroupNode, out: &mut Vec<usize>) {
            out.extend(&node.snippets);
            node.groups.iter().for_each(|g| collect(g, out));
        }
        let snippets: Vec<Snippet> = ["/", "a / / b", " / a", "a /", "/ /", "a/b"]
            .iter()
            .map(|g| snip("s", Some(g)))
            .chain([snip("s", None), snip("s", Some("  "))])
            .collect();
        let mut seen = Vec::new();
        collect(&all(&snippets), &mut seen);
        seen.sort_unstable();
        assert_eq!(seen, (0..snippets.len()).collect::<Vec<_>>());
    }
}
