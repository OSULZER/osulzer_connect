//! The folder tree of a server: which folders are known below which, which rows show, and which
//! folders a drag may drop into. No drawing here.

use crate::ftp::remote::Entry;
use std::collections::{HashMap, HashSet};

/// A server path without doubled or trailing slashes; the root stays "/".
pub fn norm(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    format!("/{}", parts.join("/"))
}

fn child(dir: &str, name: &str) -> String {
    if dir == "/" { format!("/{name}") } else { format!("{dir}/{name}") }
}

/// `path` is `dir` or lies inside it (both normalized).
fn within(path: &str, dir: &str) -> bool {
    dir == "/" || path == dir || path.starts_with(&format!("{dir}/"))
}

/// What is known of one folder's sub-folders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DirNode {
    /// Names of the sub-folders, once read.
    pub dirs: Option<Vec<String>>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Sub-folders per folder, filled by every listing and by unfolding a folder in the tree.
#[derive(Clone, Debug, Default)]
pub struct TreeCache {
    nodes: HashMap<String, DirNode>,
    /// Folders the person unfolded (besides the chain to the open folder, which is always open).
    pub expanded: HashSet<String>,
}

impl TreeCache {
    pub fn fill(&mut self, dir: &str, entries: &[Entry]) {
        let mut dirs: Vec<String> = entries.iter().filter(|e| e.is_dir && !e.is_link && e.name != "." && e.name != "..").map(|e| e.name.clone()).collect();
        dirs.sort_by_key(|n| n.to_lowercase());
        self.nodes.insert(norm(dir), DirNode { dirs: Some(dirs), loading: false, error: None });
    }
    pub fn node(&self, dir: &str) -> Option<&DirNode> {
        self.nodes.get(&norm(dir))
    }
    pub fn set_loading(&mut self, dir: &str) {
        let n = self.nodes.entry(norm(dir)).or_default();
        n.loading = true;
        n.error = None;
    }
    pub fn set_error(&mut self, dir: &str, e: String) {
        let n = self.nodes.entry(norm(dir)).or_default();
        n.loading = false;
        n.error = Some(e);
    }
    /// Forgets what is known of a folder, so it is read again when it shows.
    pub fn forget(&mut self, dir: &str) {
        self.nodes.remove(&norm(dir));
    }
    pub fn clear(&mut self) {
        self.nodes.clear();
    }
    /// Forgets everything but what is known of `keep`.
    pub fn clear_except(&mut self, keep: &str) {
        let keep = norm(keep);
        self.nodes.retain(|k, _| *k == keep);
    }
}

/// One row of the tree as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeRow {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub open: bool,
    pub current: bool,
    pub loading: bool,
    pub error: Option<String>,
}

/// The rows to draw: "/" first, the chain to `current` always open.
pub fn rows(cache: &TreeCache, current: &str, hidden: bool) -> Vec<TreeRow> {
    let current = norm(current);
    let mut out = vec![];
    add_rows(cache, &current, hidden, "/", "/", 0, &mut out);
    out
}

fn add_rows(cache: &TreeCache, current: &str, hidden: bool, path: &str, name: &str, depth: usize, out: &mut Vec<TreeRow>) {
    let on_chain = within(current, path);
    let open = on_chain || cache.expanded.contains(path);
    let node = cache.nodes.get(path);
    out.push(TreeRow {
        path: path.to_string(),
        name: name.to_string(),
        depth,
        open,
        current: path == current,
        loading: node.is_some_and(|n| n.loading),
        error: node.and_then(|n| n.error.clone()),
    });
    if !open {
        return;
    }
    let mut kids: Vec<String> = node.and_then(|n| n.dirs.clone()).unwrap_or_default();
    kids.retain(|k| hidden || !k.starts_with('.'));
    // the next link of the chain shows even before its parent was read (or when hidden)
    if on_chain && path != current {
        let rest = if path == "/" { &current[1..] } else { &current[path.len() + 1..] };
        let next = rest.split('/').next().unwrap_or("").to_string();
        if !next.is_empty() && !kids.contains(&next) {
            kids.push(next);
            kids.sort_by_key(|n| n.to_lowercase());
        }
    }
    for k in kids {
        add_rows(cache, current, hidden, &child(path, &k), &k, depth + 1, out);
    }
}

/// Whether entries at `sources` (full paths) may be moved into `target`.
pub fn move_target_ok(sources: &[String], target: &str) -> bool {
    let target = norm(target);
    if sources.is_empty() {
        return false;
    }
    let srcs: Vec<String> = sources.iter().map(|s| norm(s)).collect();
    if srcs.iter().any(|s| within(&target, s) && s != "/") {
        return false;
    }
    // all already in the target: nothing would move
    !srcs.iter().all(|s| crate::ftp::remote::parent(s) == target)
}

/// Whether `path` is, contains or lies inside one of the `busy` paths.
pub fn in_use(path: &str, busy: &[String]) -> bool {
    let p = norm(path);
    busy.iter().map(|b| norm(b)).any(|b| within(&p, &b) || within(&b, &p))
}

/// Whether `target` (a drop folder) is a busy path or lies inside one: a folder being deleted or
/// filled by a transfer of a whole folder. Folders above busy paths are fine targets.
pub fn target_in_use(target: &str, busy: &[String]) -> bool {
    let t = norm(target);
    busy.iter().map(|b| norm(b)).any(|b| within(&t, &b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, is_dir: bool) -> Entry {
        Entry { name: name.into(), is_dir, ..Default::default() }
    }

    fn paths(r: &[TreeRow]) -> Vec<&str> {
        r.iter().map(|r| r.path.as_str()).collect()
    }

    #[test]
    fn norm_cleans_slashes() {
        assert_eq!(norm("/a//b/"), "/a/b");
        assert_eq!(norm("/"), "/");
        assert_eq!(norm(""), "/");
        assert_eq!(norm("//"), "/");
    }

    #[test]
    fn rows_show_the_chain_to_the_current_folder() {
        let r = rows(&TreeCache::default(), "/var/www/html", true);
        assert_eq!(paths(&r), ["/", "/var", "/var/www", "/var/www/html"]);
        assert_eq!(r.iter().map(|r| r.depth).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert_eq!(r.iter().filter(|r| r.current).map(|r| r.path.as_str()).collect::<Vec<_>>(), ["/var/www/html"]);
        assert_eq!(r[1].name, "var");
    }

    #[test]
    fn filled_folders_show_their_subfolders_and_skip_files_links_and_hidden() {
        let mut c = TreeCache::default();
        let mut link = e("link", true);
        link.is_link = true;
        c.fill("/var/www/html", &[e("css", true), e("assets", true), e(".git", true), link, e("a.txt", false), e("..", true)]);
        let r = rows(&c, "/var/www/html", false);
        assert_eq!(&paths(&r)[4..], ["/var/www/html/assets", "/var/www/html/css"]);
        assert!(r[4..].iter().all(|r| r.depth == 4 && !r.open));
        let r = rows(&c, "/var/www/html", true);
        assert_eq!(&paths(&r)[4..], ["/var/www/html/.git", "/var/www/html/assets", "/var/www/html/css"]);
    }

    #[test]
    fn an_expanded_folder_off_the_chain_shows_its_loaded_children() {
        let mut c = TreeCache::default();
        c.fill("/", &[e("var", true), e("srv", true)]);
        c.fill("/srv", &[e("data", true)]);
        let r = rows(&c, "/var", true);
        assert_eq!(paths(&r), ["/", "/srv", "/var"]);
        c.expanded.insert("/srv".into());
        let r = rows(&c, "/var", true);
        assert_eq!(paths(&r), ["/", "/srv", "/srv/data", "/var"]);
        assert!(r[1].open);
    }

    #[test]
    fn loading_and_errors_show_on_the_row_and_forget_clears_them() {
        let mut c = TreeCache::default();
        c.expanded.insert("/srv".into());
        c.fill("/", &[e("srv", true)]);
        c.set_loading("/srv");
        assert!(rows(&c, "/", true)[1].loading);
        c.set_error("/srv", "denied".into());
        let r = rows(&c, "/", true);
        assert!(!r[1].loading);
        assert_eq!(r[1].error.as_deref(), Some("denied"));
        c.forget("/srv");
        assert_eq!(c.node("/srv"), None);
        c.clear();
        assert_eq!(c.node("/"), None);
    }

    #[test]
    fn clearing_can_keep_one_folder() {
        let mut c = TreeCache::default();
        c.fill("/", &[e("C:", true)]);
        c.fill("/C:", &[e("Users", true)]);
        c.clear_except("/");
        assert!(c.node("/").is_some());
        assert!(c.node("/C:").is_none());
    }

    #[test]
    fn move_targets() {
        let src = vec!["/a/x".to_string(), "/a/f.txt".to_string()];
        assert!(!move_target_ok(&src, "/a/x"));
        assert!(!move_target_ok(&src, "/a/x/y"));
        assert!(!move_target_ok(&src, "/a/x/"));
        assert!(!move_target_ok(&src, "/a"));
        assert!(move_target_ok(&src, "/b"));
        assert!(move_target_ok(&src, "/a/xy"));
        assert!(move_target_ok(&src, "/"));
        assert!(!move_target_ok(&[], "/b"));
    }

    #[test]
    fn in_use_matches_ancestors_and_descendants() {
        let busy = vec!["/a/b/c.txt".to_string()];
        assert!(in_use("/a/b", &busy));
        assert!(in_use("/a/b/c.txt", &busy));
        assert!(!in_use("/a/bc", &busy));
        assert!(in_use("/a/b/c", &["/a".to_string()]));
        assert!(!in_use("/x", &busy));
    }

    #[test]
    fn a_folder_above_a_busy_path_is_still_a_target() {
        let busy = vec!["/a/b".to_string()];
        assert!(!target_in_use("/a", &busy));
        assert!(!target_in_use("/", &busy));
        assert!(target_in_use("/a/b", &busy));
        assert!(target_in_use("/a/b/c", &busy));
        assert!(!target_in_use("/a/bc", &busy));
    }
}
