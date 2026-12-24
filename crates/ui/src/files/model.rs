use std::collections::{HashMap, HashSet};

use zuse_protocol::{
    WorkspaceDirectoryPage, WorkspaceEntry, WorkspaceEntryKind, WorkspaceFileSearchMatch,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryLoadState {
    Unloaded,
    Loading {
        cursor: Option<String>,
    },
    Loaded {
        next_cursor: Option<String>,
    },
    Error {
        message: String,
        cursor: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct TreeNode {
    pub entry: WorkspaceEntry,
    pub children: Vec<String>,
    pub load: DirectoryLoadState,
    pub stale: bool,
    pub has_loaded: bool,
    /// Where the last listing stopped, kept while the folder reloads.
    pub next_cursor: Option<String>,
    /// The next page was asked for while the folder reloads.
    more_wanted: bool,
}

impl TreeNode {
    fn new(entry: WorkspaceEntry) -> Self {
        let load = if entry.kind == WorkspaceEntryKind::Directory {
            DirectoryLoadState::Unloaded
        } else {
            DirectoryLoadState::Loaded { next_cursor: None }
        };
        Self {
            entry,
            children: Vec::new(),
            load,
            stale: false,
            has_loaded: false,
            next_cursor: None,
            more_wanted: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisibleRowKind {
    Entry,
    Loading { directory: String },
    Empty { directory: String },
    Error { directory: String, message: String },
    LoadMore { directory: String, cursor: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleTreeRow {
    pub path: String,
    pub depth: usize,
    pub kind: VisibleRowKind,
}

impl VisibleTreeRow {
    pub fn selectable(&self) -> bool {
        matches!(
            self.kind,
            VisibleRowKind::Entry | VisibleRowKind::LoadMore { .. }
        )
    }
}

#[derive(Debug, Clone)]
pub struct FileTreeModel {
    nodes: HashMap<String, TreeNode>,
    expanded: HashSet<String>,
    /// Open folders a listing no longer had. Builds delete a folder and write it again;
    /// it comes back open.
    reopen: HashSet<String>,
    visible_rows: Vec<VisibleTreeRow>,
    /// The keyboard cursor; it need not be part of `selection`.
    selected: Option<String>,
    selection: HashSet<String>,
    /// Where Shift ranges start; follows plain and Ctrl/Cmd clicks.
    anchor: Option<String>,
    include_ignored: bool,
    generation: u64,
}

impl Default for FileTreeModel {
    fn default() -> Self {
        Self::new()
    }
}

impl FileTreeModel {
    pub fn new() -> Self {
        Self::with_include_ignored(false)
    }

    pub fn with_include_ignored(include_ignored: bool) -> Self {
        let mut nodes = HashMap::new();
        nodes.insert(String::new(), TreeNode::new(root_entry()));
        Self {
            nodes,
            expanded: HashSet::from([String::new()]),
            reopen: HashSet::new(),
            visible_rows: Vec::new(),
            selected: None,
            selection: HashSet::new(),
            anchor: None,
            include_ignored,
            generation: 0,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn include_ignored(&self) -> bool {
        self.include_ignored
    }

    pub fn visible_rows(&self) -> &[VisibleTreeRow] {
        &self.visible_rows
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn is_selected(&self, path: &str) -> bool {
        self.selection.contains(path)
    }

    pub fn selection_len(&self) -> usize {
        self.selection.len()
    }

    /// Selected entries in visible order.
    pub fn selected_paths(&self) -> Vec<String> {
        self.visible_rows
            .iter()
            .filter(|row| row.kind == VisibleRowKind::Entry && self.selection.contains(&row.path))
            .map(|row| row.path.clone())
            .collect()
    }

    /// Selected entries without those already covered by a selected ancestor.
    /// Rows call this while rendering, so it checks each path's ancestors
    /// rather than comparing every pair in a large selection.
    pub fn selection_roots(&self) -> Vec<String> {
        self.selected_paths()
            .into_iter()
            .filter(|path| {
                !path
                    .match_indices('/')
                    .any(|(end, _)| self.selection.contains(&path[..end]))
            })
            .collect()
    }

    pub fn node(&self, path: &str) -> Option<&TreeNode> {
        self.nodes.get(path)
    }

    pub fn is_expanded(&self, path: &str) -> bool {
        self.expanded.contains(path)
    }

    pub fn expanded_directories(&self) -> Vec<String> {
        let mut paths = self
            .expanded
            .iter()
            .filter(|path| !path.is_empty())
            .cloned()
            .collect::<Vec<_>>();
        paths.sort_by_key(|path| (path.matches('/').count(), path.clone()));
        paths
    }

    /// Folders in `directory` that came back open and have no listing yet.
    pub fn open_without_listing(&self, directory: &str) -> Vec<String> {
        let children = self.nodes.get(directory).map(|node| &node.children);
        children
            .into_iter()
            .flatten()
            .filter(|path| {
                self.expanded.contains(*path)
                    && self
                        .nodes
                        .get(*path)
                        .is_some_and(|node| node.load == DirectoryLoadState::Unloaded)
            })
            .cloned()
            .collect()
    }

    pub fn is_directory_loaded(&self, path: &str) -> bool {
        self.nodes.get(path).is_some_and(|node| {
            node.entry.kind == WorkspaceEntryKind::Directory
                && matches!(node.load, DirectoryLoadState::Loaded { .. })
        })
    }

    pub fn reset(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.nodes.clear();
        self.nodes
            .insert(String::new(), TreeNode::new(root_entry()));
        self.expanded.clear();
        self.expanded.insert(String::new());
        self.reopen.clear();
        self.visible_rows.clear();
        self.set_single(None);
        self.generation
    }

    pub fn set_include_ignored(&mut self, include_ignored: bool) -> bool {
        if self.include_ignored == include_ignored {
            return false;
        }
        self.include_ignored = include_ignored;
        self.reset();
        true
    }

    pub fn begin_load(&mut self, directory: &str, cursor: Option<String>, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        let Some(node) = self.nodes.get_mut(directory) else {
            return false;
        };
        if let DirectoryLoadState::Loading { cursor: loading } = &node.load {
            node.more_wanted |= cursor.is_some() && loading.is_none();
            return false;
        }
        node.load = DirectoryLoadState::Loading { cursor };
        node.stale = false;
        self.rebuild_visible_rows();
        true
    }

    pub fn fail_load(
        &mut self,
        directory: &str,
        cursor: Option<String>,
        message: impl Into<String>,
        generation: u64,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let Some(node) = self.nodes.get_mut(directory) else {
            return false;
        };
        node.load = DirectoryLoadState::Error {
            message: message.into(),
            cursor,
        };
        self.rebuild_visible_rows();
        true
    }

    /// Ask for the next page once the folder has a listing again.
    pub fn want_more(&mut self, directory: &str) {
        if let Some(node) = self.nodes.get_mut(directory) {
            node.more_wanted = true;
        }
    }

    /// Whether a page asked for earlier is still to come.
    pub fn wants_more(&self, directory: &str) -> bool {
        (self.nodes.get(directory)).is_some_and(|node| node.more_wanted)
    }

    /// The listing on the way brings the page that was asked for.
    pub fn more_listed(&mut self, directory: &str) {
        if let Some(node) = self.nodes.get_mut(directory) {
            node.more_wanted = false;
        }
    }

    /// The cursor of a page that was asked for while the folder could not load it.
    pub fn take_wanted_page(&mut self, directory: &str) -> Option<String> {
        let node = self.nodes.get_mut(directory)?;
        match &node.load {
            DirectoryLoadState::Loaded { next_cursor } if std::mem::take(&mut node.more_wanted) => {
                next_cursor.clone()
            }
            DirectoryLoadState::Error { .. } => {
                node.more_wanted = false;
                None
            }
            _ => None,
        }
    }

    /// Install a listing from the folder's start. Rows it does not have are gone, or
    /// moved behind "Load more".
    pub fn apply_page(&mut self, page: WorkspaceDirectoryPage, generation: u64) -> bool {
        self.install_page(page, false, generation)
    }

    /// Add the page after the ones already listed.
    pub fn append_page(&mut self, page: WorkspaceDirectoryPage, generation: u64) -> bool {
        self.install_page(page, true, generation)
    }

    fn install_page(
        &mut self,
        page: WorkspaceDirectoryPage,
        append: bool,
        generation: u64,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let directory = page.directory;
        let Some(parent) = self.nodes.get(&directory) else {
            return false;
        };
        if parent.entry.kind != WorkspaceEntryKind::Directory {
            return false;
        }
        let parent_ignored = parent.entry.ignored;
        let next_cursor = page.next_cursor;

        if !append {
            let listed = page
                .entries
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<HashSet<_>>();
            let (kept, gone): (Vec<_>, Vec<_>) = parent
                .children
                .iter()
                .cloned()
                .partition(|child| listed.contains(child.as_str()));
            for child in gone {
                let open = self.expanded.iter().filter(|path| contains(&child, path));
                self.reopen.extend(open.cloned());
                self.remove_subtree(&child);
                self.move_selection_out_of(&child);
            }
            self.nodes.get_mut(&directory).unwrap().children = kept;
        }

        let mut known_children = self
            .nodes
            .get(&directory)
            .map(|node| node.children.iter().cloned().collect::<HashSet<_>>())
            .unwrap_or_default();
        for mut entry in page.entries {
            if !is_direct_child(&entry.path, &directory) {
                continue;
            }
            entry.ignored |= parent_ignored;
            let path = entry.path.clone();
            if self
                .nodes
                .get(&path)
                .is_some_and(|node| node.entry.kind != entry.kind)
            {
                self.remove_subtree(&path);
            }
            if self.reopen.remove(&path) && entry.kind == WorkspaceEntryKind::Directory {
                self.expanded.insert(path.clone());
            }
            self.nodes
                .entry(path.clone())
                .and_modify(|node| node.entry = entry.clone())
                .or_insert_with(|| TreeNode::new(entry));
            if let Some(parent) = self.nodes.get_mut(&directory)
                && known_children.insert(path.clone())
            {
                parent.children.push(path);
            }
        }

        let mut children = self
            .nodes
            .get(&directory)
            .map(|node| node.children.clone())
            .unwrap_or_default();
        children.sort_by(|left, right| compare_paths(&self.nodes, left, right));
        if let Some(parent) = self.nodes.get_mut(&directory) {
            parent.children = children;
            parent.next_cursor = next_cursor.clone();
            parent.load = DirectoryLoadState::Loaded { next_cursor };
            parent.stale = false;
            parent.has_loaded = true;
        }
        self.rebuild_visible_rows();
        true
    }

    pub fn toggle_expanded(&mut self, path: &str) -> bool {
        let Some(node) = self.nodes.get(path) else {
            return false;
        };
        if node.entry.kind != WorkspaceEntryKind::Directory {
            return false;
        }
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_string());
        } else if let Some(cursor) = self
            .selected
            .clone()
            .filter(|selected| is_descendant(selected, path))
        {
            // The folder replaces a selected cursor; a deselected cursor must
            // not pull the folder into the selection.
            let folder = (!path.is_empty()).then(|| path.to_string());
            if let Some(folder) = &folder
                && self.selection.contains(&cursor)
            {
                self.selection.insert(folder.clone());
            }
            self.selected = folder;
        }
        self.rebuild_visible_rows();
        true
    }

    pub fn expand(&mut self, path: &str) -> bool {
        if self
            .nodes
            .get(path)
            .is_none_or(|node| node.entry.kind != WorkspaceEntryKind::Directory)
        {
            return false;
        }
        let changed = self.expanded.insert(path.to_string());
        if changed {
            self.rebuild_visible_rows();
        }
        changed
    }

    pub fn select(&mut self, path: impl Into<String>) -> bool {
        let path = path.into();
        if !self.nodes.contains_key(&path) {
            return false;
        }
        self.set_single(Some(path));
        true
    }

    /// Ctrl/Cmd+click: flip one entry without disturbing the rest.
    pub fn toggle_selected(&mut self, path: impl Into<String>) -> bool {
        let path = path.into();
        if path.is_empty() || !self.nodes.contains_key(&path) {
            return false;
        }
        if !self.selection.remove(&path) {
            self.selection.insert(path.clone());
        }
        self.anchor = Some(path.clone());
        self.selected = Some(path);
        true
    }

    /// Shift+click: select the visible entries between the anchor and `path`.
    pub fn select_range_to(&mut self, path: &str, additive: bool) -> bool {
        let entries = self
            .visible_rows
            .iter()
            .filter(|row| row.kind == VisibleRowKind::Entry)
            .map(|row| row.path.as_str())
            .collect::<Vec<_>>();
        let Some(end) = entries.iter().position(|candidate| *candidate == path) else {
            return false;
        };
        let start = self
            .anchor
            .as_deref()
            .or(self.selected.as_deref())
            .and_then(|anchor| entries.iter().position(|candidate| *candidate == anchor))
            .unwrap_or(end);
        let range = entries[start.min(end)..=start.max(end)]
            .iter()
            .map(|path| path.to_string())
            .collect::<Vec<_>>();
        if !additive {
            self.selection.clear();
        }
        self.selection.extend(range);
        self.anchor = Some(entries[start].to_string());
        self.selected = Some(path.to_string());
        true
    }

    /// Shift+arrow: move the cursor to the next entry and extend the range.
    pub fn extend_selection(&mut self, delta: isize) -> Option<&str> {
        let entries = self
            .visible_rows
            .iter()
            .filter(|row| row.kind == VisibleRowKind::Entry)
            .map(|row| row.path.clone())
            .collect::<Vec<_>>();
        let current = self
            .selected
            .as_deref()
            .and_then(|path| entries.iter().position(|candidate| candidate == path));
        let next = match current {
            Some(index) => index
                .saturating_add_signed(delta)
                .min(entries.len().checked_sub(1)?),
            None if delta.is_negative() => entries.len().checked_sub(1)?,
            None => 0,
        };
        let target = entries.get(next)?.clone();
        if self.anchor.is_none() {
            self.anchor = Some(entries[current.unwrap_or(next)].clone());
        }
        self.select_range_to(&target, false);
        self.selected.as_deref()
    }

    /// A click on empty space: nothing stays selected. The cursor goes too,
    /// so Delete or F2 cannot act on a row that no longer looks selected.
    pub fn clear_selection(&mut self) -> bool {
        if self.selection.is_empty() && self.selected.is_none() {
            return false;
        }
        self.set_single(None);
        true
    }

    /// Escape: keep only the cursor.
    pub fn collapse_selection(&mut self) -> bool {
        if self.selection.len() <= 1
            && self
                .selected
                .as_ref()
                .is_none_or(|path| self.selection.contains(path))
        {
            return false;
        }
        self.set_single(self.selected.clone());
        true
    }

    pub fn select_next(&mut self) -> Option<&str> {
        self.move_selection(1)
    }

    pub fn select_previous(&mut self) -> Option<&str> {
        self.move_selection(-1)
    }

    pub fn select_parent(&mut self) -> Option<&str> {
        let selected = self.selected.clone()?;
        let parent = parent_path(&selected)?;
        if parent.is_empty() {
            return self.selected.as_deref();
        }
        self.set_single(Some(parent));
        self.selected.as_deref()
    }

    pub fn select_first_child(&mut self) -> Option<&str> {
        let selected = self.selected.clone()?;
        let first = self.nodes.get(&selected)?.children.first()?.clone();
        self.set_single(Some(first));
        self.selected.as_deref()
    }

    pub fn invalidate_directory(&mut self, directory: &str) -> bool {
        let Some(node) = self.nodes.get_mut(directory) else {
            return false;
        };
        if node.entry.kind != WorkspaceEntryKind::Directory {
            return false;
        }
        node.stale = true;
        true
    }

    pub fn invalidate_all_directories(&mut self) {
        for node in self.nodes.values_mut() {
            if node.entry.kind == WorkspaceEntryKind::Directory {
                node.stale = true;
            }
        }
    }

    /// Re-key a confirmed move without throwing away expansion or selection.
    pub fn relocate_subtree(
        &mut self,
        old: &str,
        new: &str,
        entry: Option<WorkspaceEntry>,
    ) -> bool {
        if old.is_empty() || old == new || is_descendant(new, old) {
            return false;
        }
        let remap = |path: &str| -> String {
            if path == old {
                new.to_string()
            } else if is_descendant(path, old) {
                format!("{new}{}", &path[old.len()..])
            } else {
                path.to_string()
            }
        };
        if !self.nodes.contains_key(old) {
            return false;
        }
        let old_parent = parent_path(old).unwrap();
        let new_parent = parent_path(new).unwrap();
        if let Some(parent) = self.nodes.get_mut(&old_parent) {
            parent.children.retain(|p| p != old);
        }
        let nodes = std::mem::take(&mut self.nodes);
        for (path, mut node) in nodes {
            let next = remap(&path);
            node.entry.path = next.clone();
            if path == old {
                node.entry.name = new.rsplit('/').next().unwrap_or(new).into();
            }
            node.children = node.children.iter().map(|p| remap(p)).collect();
            if is_descendant(&path, old) || path == old {
                node.stale = true;
                if node.entry.kind == WorkspaceEntryKind::Directory {
                    node.load = DirectoryLoadState::Unloaded;
                }
            }
            self.nodes.insert(next, node);
        }
        if let Some(entry) = entry {
            if let Some(node) = self.nodes.get_mut(new) {
                node.entry = entry;
            }
        }
        self.expanded = self.expanded.iter().map(|p| remap(p)).collect();
        self.selected = self.selected.as_deref().map(remap);
        self.selection = self.selection.iter().map(|p| remap(p)).collect();
        self.anchor = self.anchor.as_deref().map(remap);
        if let Some(parent) = self.nodes.get_mut(&new_parent) {
            if !parent.children.iter().any(|p| p == new) {
                parent.children.push(new.into());
            }
        }
        for parent in [&old_parent, &new_parent] {
            if let Some(node) = self.nodes.get_mut(parent) {
                node.stale = true;
                node.load = DirectoryLoadState::Unloaded;
                let mut children = std::mem::take(&mut node.children);
                children.sort_by(|a, b| compare_paths(&self.nodes, a, b));
                self.nodes.get_mut(parent).unwrap().children = children;
            }
        }
        self.rebuild_visible_rows();
        true
    }

    /// Open every folder above `path`.
    pub fn expand_ancestors(&mut self, path: &str) {
        let mut ancestor = parent_path(path);
        while let Some(path) = ancestor {
            self.expanded.insert(path.clone());
            ancestor = parent_path(&path);
        }
        self.rebuild_visible_rows();
    }

    /// Invalidate asynchronous listings without resetting the visible tree.
    pub fn invalidate_loads(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for node in self.nodes.values_mut() {
            if matches!(node.load, DirectoryLoadState::Loading { .. }) {
                node.load = DirectoryLoadState::Unloaded;
                node.stale = true;
            }
        }
    }

    pub fn remove(&mut self, path: &str) -> bool {
        if path.is_empty() || !self.nodes.contains_key(path) {
            return false;
        }
        if let Some(parent) = parent_path(path).and_then(|path| self.nodes.get_mut(&path)) {
            parent.children.retain(|child| child != path);
        }
        self.remove_subtree(path);
        self.move_selection_out_of(path);
        self.rebuild_visible_rows();
        true
    }

    /// A cursor on or inside a removed entry falls back to its folder.
    fn move_selection_out_of(&mut self, path: &str) {
        if self
            .selected
            .as_deref()
            .is_some_and(|selected| selected == path || is_descendant(selected, path))
        {
            let parent = parent_path(path).filter(|parent| !parent.is_empty());
            self.selected = parent.clone();
            if let Some(parent) = parent
                && self
                    .selection
                    .iter()
                    .all(|selected| contains(path, selected))
            {
                self.selection.insert(parent);
            }
        }
    }

    pub fn reveal_search_match(&mut self, result: &WorkspaceFileSearchMatch) -> Vec<String> {
        let mut ancestors = Vec::new();
        let mut current = parent_path(&result.path);
        while let Some(path) = current {
            if path.is_empty() {
                break;
            }
            ancestors.push(path.clone());
            current = parent_path(&path);
        }
        ancestors.reverse();
        ancestors
    }

    fn move_selection(&mut self, delta: isize) -> Option<&str> {
        let selectable = self
            .visible_rows
            .iter()
            .filter(|row| row.selectable())
            .map(|row| row.path.as_str())
            .collect::<Vec<_>>();
        if selectable.is_empty() {
            self.set_single(None);
            return None;
        }
        let current = self
            .selected
            .as_deref()
            .and_then(|path| selectable.iter().position(|candidate| *candidate == path));
        let next = match (current, delta.is_negative()) {
            (Some(index), true) => index.saturating_sub(delta.unsigned_abs()),
            (Some(index), false) => (index + delta as usize).min(selectable.len() - 1),
            (None, true) => selectable.len() - 1,
            (None, false) => 0,
        };
        self.set_single(Some(selectable[next].to_string()));
        self.selected.as_deref()
    }

    fn set_single(&mut self, path: Option<String>) {
        self.selection.clear();
        self.selection.extend(path.clone());
        self.anchor = path.clone();
        self.selected = path;
    }

    fn remove_subtree(&mut self, path: &str) {
        let children = self
            .nodes
            .get(path)
            .map(|node| node.children.clone())
            .unwrap_or_default();
        for child in children {
            self.remove_subtree(&child);
        }
        self.nodes.remove(path);
        self.expanded.remove(path);
    }

    fn rebuild_visible_rows(&mut self) {
        let mut rows = Vec::new();
        let mut visited = HashSet::from([String::new()]);
        self.append_directory_rows("", 0, &mut rows, &mut visited);
        self.visible_rows = rows;
        if self
            .selected
            .as_deref()
            .is_some_and(|selected| !self.visible_rows.iter().any(|row| row.path == selected))
        {
            self.selected = None;
        }
        // Like VS Code, entries hidden by a collapse or removal leave the selection.
        let visible = self
            .visible_rows
            .iter()
            .filter(|row| row.kind == VisibleRowKind::Entry)
            .map(|row| row.path.as_str())
            .collect::<HashSet<_>>();
        self.selection
            .retain(|path| visible.contains(path.as_str()));
        if self
            .anchor
            .as_deref()
            .is_some_and(|anchor| !visible.contains(anchor))
        {
            self.anchor = None;
        }
    }

    fn append_directory_rows(
        &self,
        directory: &str,
        depth: usize,
        rows: &mut Vec<VisibleTreeRow>,
        visited: &mut HashSet<String>,
    ) {
        let Some(node) = self.nodes.get(directory) else {
            return;
        };
        for child_path in &node.children {
            if !visited.insert(child_path.clone()) {
                continue;
            }
            let Some(child) = self.nodes.get(child_path) else {
                continue;
            };
            rows.push(VisibleTreeRow {
                path: child_path.clone(),
                depth,
                kind: VisibleRowKind::Entry,
            });
            if child.entry.kind == WorkspaceEntryKind::Directory
                && self.expanded.contains(child_path)
            {
                self.append_directory_rows(child_path, depth + 1, rows, visited);
            }
        }

        if !self.expanded.contains(directory) {
            return;
        }
        match &node.load {
            DirectoryLoadState::Unloaded => {}
            // A reload keeps what the last listing showed.
            DirectoryLoadState::Loaded { .. } | DirectoryLoadState::Loading { cursor: None }
                if node.has_loaded =>
            {
                if node.children.is_empty() {
                    rows.push(VisibleTreeRow {
                        path: synthetic_path(directory, "empty"),
                        depth,
                        kind: VisibleRowKind::Empty {
                            directory: directory.to_string(),
                        },
                    });
                }
                if let Some(cursor) = &node.next_cursor {
                    rows.push(VisibleTreeRow {
                        path: synthetic_path(directory, "more"),
                        depth,
                        kind: VisibleRowKind::LoadMore {
                            directory: directory.to_string(),
                            cursor: cursor.clone(),
                        },
                    });
                }
            }
            DirectoryLoadState::Loaded { .. } => {}
            DirectoryLoadState::Loading { .. } => rows.push(VisibleTreeRow {
                path: synthetic_path(directory, "loading"),
                depth,
                kind: VisibleRowKind::Loading {
                    directory: directory.to_string(),
                },
            }),
            DirectoryLoadState::Error { message, .. } => rows.push(VisibleTreeRow {
                path: synthetic_path(directory, "error"),
                depth,
                kind: VisibleRowKind::Error {
                    directory: directory.to_string(),
                    message: message.clone(),
                },
            }),
        }
    }
}

fn root_entry() -> WorkspaceEntry {
    WorkspaceEntry {
        mutation_revision: None,
        path: String::new(),
        name: String::new(),
        kind: WorkspaceEntryKind::Directory,
        size: None,
        modified_at: None,
        ignored: false,
        read_only: false,
    }
}

fn compare_paths(nodes: &HashMap<String, TreeNode>, left: &str, right: &str) -> std::cmp::Ordering {
    let left = &nodes[left].entry;
    let right = &nodes[right].entry;
    entry_rank(left.kind)
        .cmp(&entry_rank(right.kind))
        .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        .then_with(|| left.path.cmp(&right.path))
}

fn entry_rank(kind: WorkspaceEntryKind) -> u8 {
    match kind {
        WorkspaceEntryKind::Directory => 0,
        WorkspaceEntryKind::File => 1,
        WorkspaceEntryKind::Symlink => 2,
    }
}

pub fn parent_path(path: &str) -> Option<String> {
    path.rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .or_else(|| (!path.is_empty()).then(String::new))
}

fn is_descendant(candidate: &str, ancestor: &str) -> bool {
    if ancestor.is_empty() {
        return !candidate.is_empty();
    }
    candidate
        .strip_prefix(ancestor)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

fn contains(ancestor: &str, path: &str) -> bool {
    path == ancestor || is_descendant(path, ancestor)
}

fn is_direct_child(candidate: &str, directory: &str) -> bool {
    parent_path(candidate).as_deref() == Some(directory)
}

fn synthetic_path(directory: &str, kind: &str) -> String {
    format!("{directory}\0{kind}")
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;

    fn entry(path: &str, kind: WorkspaceEntryKind) -> WorkspaceEntry {
        WorkspaceEntry {
            mutation_revision: None,
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            kind,
            size: (kind == WorkspaceEntryKind::File).then_some(12),
            modified_at: Some(Utc::now()),
            ignored: false,
            read_only: kind == WorkspaceEntryKind::Symlink,
        }
    }

    #[test]
    fn visible_rows_stop_at_cycles_in_a_corrupted_model() {
        let mut tree = FileTreeModel::new();
        tree.nodes.insert(
            "loop".into(),
            TreeNode::new(entry("loop", WorkspaceEntryKind::Directory)),
        );
        tree.nodes.get_mut("").unwrap().children.push("loop".into());
        tree.nodes
            .get_mut("loop")
            .unwrap()
            .children
            .push("loop".into());
        tree.expanded.insert("loop".into());

        tree.rebuild_visible_rows();

        assert_eq!(
            tree.visible_rows()
                .iter()
                .filter(|row| matches!(row.kind, VisibleRowKind::Entry))
                .map(|row| row.path.as_str())
                .collect::<Vec<_>>(),
            ["loop"]
        );
    }

    fn list(tree: &mut FileTreeModel, directory: &str, names: &[&str], next_cursor: Option<&str>) {
        let entries = names
            .iter()
            .map(|path| match path.strip_suffix('/') {
                Some(path) => entry(path, WorkspaceEntryKind::Directory),
                None => entry(path, WorkspaceEntryKind::File),
            })
            .collect();
        tree.apply_page(
            WorkspaceDirectoryPage {
                checkout_id: None,
                mutation_capabilities: None,
                directory: directory.into(),
                entries,
                next_cursor: next_cursor.map(Into::into),
                truncated: next_cursor.is_some(),
            },
            tree.generation(),
        );
    }

    #[test]
    fn a_reload_drops_deleted_rows_while_more_remain_unlisted() {
        let mut tree = FileTreeModel::new();
        list(&mut tree, "", &["a.txt", "b.txt"], Some("page-2"));
        list(&mut tree, "", &["b.txt", "c.txt"], Some("page-2"));
        let paths = tree.node("").unwrap().children.clone();
        assert_eq!(paths, ["b.txt", "c.txt"]);
    }

    #[test]
    fn more_asked_for_during_a_reload_loads_after_it() {
        let mut tree = FileTreeModel::new();
        list(&mut tree, "", &["a.txt"], Some("old"));
        let generation = tree.generation();
        assert_eq!(tree.take_wanted_page(""), None);
        assert!(tree.begin_load("", None, generation));
        assert!(!tree.begin_load("", Some("old".into()), generation));
        assert_eq!(
            tree.take_wanted_page(""),
            None,
            "not before the reload settles"
        );
        list(&mut tree, "", &["a.txt"], Some("new"));
        assert_eq!(tree.take_wanted_page(""), Some("new".into()));
        assert_eq!(tree.take_wanted_page(""), None, "once");
    }

    #[test]
    fn reloading_a_partly_listed_folder_keeps_every_row() {
        let mut tree = FileTreeModel::new();
        list(&mut tree, "", &["a.txt", "b.txt"], Some("page-2"));
        let rows = tree.visible_rows().to_vec();
        assert!(matches!(
            rows.last().unwrap().kind,
            VisibleRowKind::LoadMore { .. }
        ));
        assert!(tree.begin_load("", None, tree.generation()));
        assert_eq!(tree.visible_rows(), rows);
        list(&mut tree, "", &["a.txt", "b.txt"], Some("page-2"));
        assert_eq!(tree.visible_rows(), rows);
    }

    #[test]
    fn a_listing_without_the_selected_file_selects_its_folder() {
        let mut tree = FileTreeModel::new();
        list(&mut tree, "", &["src/"], None);
        list(&mut tree, "src", &["src/a.rs", "src/b.rs"], None);
        tree.expand("src");
        tree.select("src/a.rs");
        list(&mut tree, "src", &["src/b.rs"], None);
        assert_eq!(tree.selected(), Some("src"));
        assert!(tree.is_selected("src"));
    }

    #[test]
    fn a_folder_that_is_deleted_and_written_again_comes_back_open() {
        let mut tree = FileTreeModel::new();
        list(&mut tree, "", &["dist/", "src/"], None);
        list(&mut tree, "dist", &["dist/js/"], None);
        list(&mut tree, "dist/js", &["dist/js/a.js"], None);
        tree.expand("dist");
        tree.expand("dist/js");
        let rows = tree.visible_rows().to_vec();
        list(&mut tree, "", &["src/"], None);
        assert!(!tree.is_expanded("dist"));

        list(&mut tree, "", &["dist/", "src/"], None);
        assert_eq!(tree.open_without_listing(""), ["dist"]);
        list(&mut tree, "dist", &["dist/js/"], None);
        assert_eq!(tree.open_without_listing("dist"), ["dist/js"]);
        list(&mut tree, "dist/js", &["dist/js/a.js"], None);
        assert_eq!(tree.visible_rows(), rows);

        // One the user closed or deleted stays that way.
        tree.toggle_expanded("dist");
        list(&mut tree, "", &["src/"], None);
        list(&mut tree, "", &["dist/", "src/"], None);
        assert!(!tree.is_expanded("dist"));
    }

    #[test]
    fn a_rename_seen_on_disk_leaves_a_closed_folder_closed() {
        let mut tree = FileTreeModel::new();
        list(&mut tree, "", &["src/", "z.txt"], None);
        list(&mut tree, "src", &["src/a.rs"], None);
        let rows = tree.visible_rows().to_vec();
        assert!(tree.relocate_subtree("src/a.rs", "src/b.rs", None));
        assert!(!tree.is_expanded("src"));
        assert_eq!(tree.visible_rows(), rows);
    }
}
