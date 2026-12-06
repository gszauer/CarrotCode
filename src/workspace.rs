//! The open documents and how they are arranged: panes that split the window, each with a row of tabs, as
//! Notepad++'s two views but in any number and direction (the cross dock). Each tab keeps its own scroll; a document
//! that a restored session lists in two panes shares its text and carets between them.

use crate::editor::view::ViewState;
use crate::editor::{DocId, EditorDoc};
use crate::settings::PaneTree;
use std::collections::{BTreeMap, HashMap};

pub type TabId = u64;

/// Where a tab dropped on a pane goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pane {
    Leaf { tabs: Vec<TabId>, active: usize },
    /// `across`: the halves sit side by side (a vertical divider); else one above the other.
    Split { across: bool, ratio: f32, a: Box<Pane>, b: Box<Pane> },
}

impl Pane {
    fn empty() -> Pane {
        Pane::Leaf { tabs: Vec::new(), active: 0 }
    }

    /// Every leaf's tab list, in reading order.
    pub fn leaves(&self) -> Vec<&Vec<TabId>> {
        let mut out = Vec::new();
        self.walk(&mut |p| {
            if let Pane::Leaf { tabs, .. } = p {
                out.push(tabs);
            }
        });
        out
    }

    fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Pane)) {
        f(self);
        if let Pane::Split { a, b, .. } = self {
            a.walk(f);
            b.walk(f);
        }
    }

    fn leaf_with_mut(&mut self, tab: TabId) -> Option<&mut Pane> {
        match self {
            Pane::Leaf { tabs, .. } if tabs.contains(&tab) => Some(self),
            Pane::Leaf { .. } => None,
            Pane::Split { a, b, .. } => {
                if a.contains(tab) {
                    a.leaf_with_mut(tab)
                } else {
                    b.leaf_with_mut(tab)
                }
            }
        }
    }

    pub fn contains(&self, tab: TabId) -> bool {
        match self {
            Pane::Leaf { tabs, .. } => tabs.contains(&tab),
            Pane::Split { a, b, .. } => a.contains(tab) || b.contains(tab),
        }
    }

    /// Removes `tab`, dropping a leaf left empty (unless it is the only one).
    fn remove(&mut self, tab: TabId) {
        if let Some(Pane::Leaf { tabs, active }) = self.leaf_with_mut(tab) {
            if let Some(i) = tabs.iter().position(|t| *t == tab) {
                tabs.remove(i);
                if *active > i || *active >= tabs.len() {
                    *active = active.saturating_sub(1);
                }
            }
        }
        self.prune();
    }

    /// Collapses splits whose half has no tabs.
    fn prune(&mut self) {
        if let Pane::Split { a, b, .. } = self {
            a.prune();
            b.prune();
            let a_empty = matches!(&**a, Pane::Leaf { tabs, .. } if tabs.is_empty());
            let b_empty = matches!(&**b, Pane::Leaf { tabs, .. } if tabs.is_empty());
            if a_empty {
                *self = std::mem::replace(&mut **b, Pane::empty());
            } else if b_empty {
                *self = std::mem::replace(&mut **a, Pane::empty());
            }
        }
    }

    fn to_tree(&self, doc_of: &impl Fn(TabId) -> Option<DocId>) -> PaneTree {
        match self {
            Pane::Leaf { tabs, active } => PaneTree::Tabs { docs: tabs.iter().filter_map(|t| doc_of(*t)).collect(), active: *active },
            Pane::Split { across, ratio, a, b } => {
                PaneTree::Split { horizontal: *across, ratio: *ratio, a: Box::new(a.to_tree(doc_of)), b: Box::new(b.to_tree(doc_of)) }
            }
        }
    }
}

pub struct Workspace {
    pub docs: BTreeMap<DocId, EditorDoc>,
    pub views: HashMap<TabId, ViewState>,
    pub root: Pane,
    /// The tab with the keyboard: its pane is the active pane.
    pub active: Option<TabId>,
    /// Tabs from most to least recently used, for Ctrl+Tab.
    pub mru: Vec<TabId>,
    next_id: u64,
}

impl Default for Workspace {
    fn default() -> Self {
        Workspace { docs: BTreeMap::new(), views: HashMap::new(), root: Pane::empty(), active: None, mru: Vec::new(), next_id: 1 }
    }
}

impl Workspace {
    pub fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Makes ids after `id` the ones handed out (after a session restored its documents).
    pub fn reserve_ids(&mut self, id: u64) {
        self.next_id = self.next_id.max(id + 1);
    }

    pub fn doc_of(&self, tab: TabId) -> Option<DocId> {
        self.views.get(&tab).map(|v| v.doc)
    }

    pub fn active_doc_id(&self) -> Option<DocId> {
        self.active.and_then(|t| self.doc_of(t))
    }

    pub fn active_doc(&self) -> Option<&EditorDoc> {
        self.docs.get(&self.active_doc_id()?)
    }

    pub fn active_doc_mut(&mut self) -> Option<&mut EditorDoc> {
        let id = self.active_doc_id()?;
        self.docs.get_mut(&id)
    }

    /// The active document and its view.
    pub fn active_pair(&mut self) -> Option<(&mut EditorDoc, &mut ViewState)> {
        let tab = self.active?;
        let view = self.views.get_mut(&tab)?;
        let doc = self.docs.get_mut(&view.doc)?;
        Some((doc, view))
    }

    /// The tabs that show `doc`.
    pub fn tabs_of(&self, doc: DocId) -> Vec<TabId> {
        let mut tabs: Vec<TabId> = self.views.iter().filter(|(_, v)| v.doc == doc).map(|(t, _)| *t).collect();
        tabs.sort_unstable();
        tabs
    }

    /// The tabs of the pane that holds `tab` (else the first pane).
    pub fn pane_tabs(&self, tab: Option<TabId>) -> Vec<TabId> {
        let leaves = self.root.leaves();
        tab.and_then(|t| leaves.iter().find(|l| l.contains(&t)).map(|l| (*l).clone())).or_else(|| leaves.first().map(|l| (*l).clone())).unwrap_or_default()
    }

    /// Every tab in reading order.
    pub fn all_tabs(&self) -> Vec<TabId> {
        self.root.leaves().into_iter().flatten().copied().collect()
    }

    /// Adds a tab for `doc` after the active tab of the active pane and makes it active.
    pub fn add_tab(&mut self, doc: DocId) -> TabId {
        let tab = self.next_id();
        self.views.insert(tab, ViewState::new(doc));
        let after = self.active;
        match after.and_then(|a| self.root.leaf_with_mut(a)) {
            Some(Pane::Leaf { tabs, active }) => {
                let at = after.and_then(|a| tabs.iter().position(|t| *t == a)).map_or(tabs.len(), |i| i + 1);
                tabs.insert(at, tab);
                *active = at;
            }
            _ => {
                // The first leaf.
                let mut root = &mut self.root;
                loop {
                    match root {
                        Pane::Leaf { tabs, active } => {
                            tabs.push(tab);
                            *active = tabs.len() - 1;
                            break;
                        }
                        Pane::Split { a, .. } => root = a,
                    }
                }
            }
        }
        self.activate(tab);
        tab
    }

    pub fn activate(&mut self, tab: TabId) {
        if !self.views.contains_key(&tab) {
            return;
        }
        if let Some(Pane::Leaf { tabs, active }) = self.root.leaf_with_mut(tab)
            && let Some(i) = tabs.iter().position(|t| *t == tab)
        {
            *active = i;
        }
        self.active = Some(tab);
        self.mru.retain(|t| *t != tab);
        self.mru.insert(0, tab);
    }

    /// The tab each pane shows.
    pub fn shown_tabs(&self) -> Vec<TabId> {
        let mut out = Vec::new();
        self.root.walk(&mut |p| {
            if let Pane::Leaf { tabs, active } = p
                && let Some(t) = tabs.get(*active)
            {
                out.push(*t);
            }
        });
        out
    }

    /// Removes a tab; the document goes too when no other tab shows it. Returns the document if it went.
    pub fn close_tab(&mut self, tab: TabId) -> Option<EditorDoc> {
        let doc = self.doc_of(tab)?;
        // The neighbour in the same pane takes over.
        let pane = self.pane_tabs(Some(tab));
        let i = pane.iter().position(|t| *t == tab).unwrap_or(0);
        let neighbour = pane.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| pane.get(j))).copied();
        self.root.remove(tab);
        self.views.remove(&tab);
        self.mru.retain(|t| *t != tab);
        if self.active == Some(tab) {
            self.active = neighbour.or_else(|| self.mru.first().copied()).or_else(|| self.all_tabs().first().copied());
            if let Some(t) = self.active {
                self.activate(t);
            }
        }
        if self.tabs_of(doc).is_empty() { self.docs.remove(&doc) } else { None }
    }

    /// Moves `tab` beside `anchor`: into its pane at `index` (`Center`), or into a new pane split off on `side`.
    pub fn move_tab(&mut self, tab: TabId, anchor: TabId, side: Side, index: Option<usize>) -> bool {
        if tab == anchor && side != Side::Center {
            // Splitting a pane off itself needs another tab to stay behind.
            if self.pane_tabs(Some(tab)).len() < 2 {
                return false;
            }
        }
        let anchor_pane = self.pane_tabs(Some(anchor));
        let staying = anchor_pane.iter().copied().find(|t| *t != tab);
        let anchor = if anchor == tab {
            match staying {
                Some(t) => t,
                None => return false,
            }
        } else {
            anchor
        };
        if side == Side::Center && anchor_pane.contains(&tab) {
            // A reorder within the pane.
            if let (Some(Pane::Leaf { tabs, active }), Some(index)) = (self.root.leaf_with_mut(tab), index) {
                let from = tabs.iter().position(|t| *t == tab).unwrap_or(0);
                tabs.remove(from);
                let to = if index > from { index - 1 } else { index }.min(tabs.len());
                tabs.insert(to, tab);
                *active = to;
            }
            self.activate(tab);
            return true;
        }
        self.root.remove(tab);
        let Some(leaf) = self.root.leaf_with_mut(anchor) else { return false };
        match side {
            Side::Center => {
                if let Pane::Leaf { tabs, active } = leaf {
                    let at = index.unwrap_or(tabs.len()).min(tabs.len());
                    tabs.insert(at, tab);
                    *active = at;
                }
            }
            _ => {
                let old = std::mem::replace(leaf, Pane::empty());
                let new = Pane::Leaf { tabs: vec![tab], active: 0 };
                let across = matches!(side, Side::Left | Side::Right);
                let (a, b) = if matches!(side, Side::Left | Side::Top) { (new, old) } else { (old, new) };
                *leaf = Pane::Split { across, ratio: 0.5, a: Box::new(a), b: Box::new(b) };
            }
        }
        self.activate(tab);
        true
    }

    /// Sets the share of the split whose first half holds `first` and second half holds `second`.
    pub fn set_ratio(&mut self, path: &[bool], ratio: f32) {
        let mut node = &mut self.root;
        for &second in path {
            match node {
                Pane::Split { a, b, .. } => node = if second { b } else { a },
                Pane::Leaf { .. } => return,
            }
        }
        if let Pane::Split { ratio: r, .. } = node {
            *r = ratio.clamp(0.08, 0.92);
        }
    }

    pub fn to_tree(&self) -> PaneTree {
        self.root.to_tree(&|t| self.doc_of(t))
    }

    /// Rebuilds the panes from a saved tree, one new tab per listed document that is open.
    pub fn restore_tree(&mut self, tree: &PaneTree) {
        fn build(ws: &mut Workspace, tree: &PaneTree) -> Pane {
            match tree {
                PaneTree::Tabs { docs, active } => {
                    let mut tabs = Vec::new();
                    for doc in docs {
                        if ws.docs.contains_key(doc) {
                            let tab = ws.next_id();
                            ws.views.insert(tab, ViewState::new(*doc));
                            tabs.push(tab);
                        }
                    }
                    let active = (*active).min(tabs.len().saturating_sub(1));
                    Pane::Leaf { tabs, active }
                }
                PaneTree::Split { horizontal, ratio, a, b } => {
                    Pane::Split { across: *horizontal, ratio: *ratio, a: Box::new(build(ws, a)), b: Box::new(build(ws, b)) }
                }
            }
        }
        self.root = build(self, tree);
        self.root.prune();
        // Documents the tree left out get a tab in the first pane.
        let shown: Vec<DocId> = self.views.values().map(|v| v.doc).collect();
        let missing: Vec<DocId> = self.docs.keys().copied().filter(|d| !shown.contains(d)).collect();
        for doc in missing {
            self.add_tab(doc);
        }
        if self.active.is_none() {
            self.active = self.shown_tabs().first().copied();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carrot_core::SyntaxSet;
    use std::sync::Arc;

    fn ws_with(n: usize) -> (Workspace, Vec<TabId>) {
        let mut ws = Workspace::default();
        let set = Arc::new(SyntaxSet::built_in());
        let mut tabs = Vec::new();
        for _ in 0..n {
            let id = ws.next_id();
            ws.docs.insert(id, EditorDoc::new(id, "", set.clone(), 0));
            tabs.push(ws.add_tab(id));
        }
        (ws, tabs)
    }

    #[test]
    fn splitting_and_closing_keeps_panes_tidy() {
        let (mut ws, tabs) = ws_with(3);
        assert!(ws.move_tab(tabs[2], tabs[0], Side::Right, None));
        assert_eq!(ws.root.leaves().len(), 2);
        assert_eq!(ws.active, Some(tabs[2]));
        ws.close_tab(tabs[2]);
        assert_eq!(ws.root.leaves().len(), 1);
        assert!(ws.active.is_some());
    }

    #[test]
    fn a_lone_tab_cannot_split_off_its_own_pane() {
        let (mut ws, tabs) = ws_with(1);
        assert!(!ws.move_tab(tabs[0], tabs[0], Side::Left, None));
        assert_eq!(ws.root.leaves().len(), 1);
    }

    #[test]
    fn reordering_within_a_pane() {
        let (mut ws, tabs) = ws_with(3);
        ws.move_tab(tabs[0], tabs[1], Side::Center, Some(3));
        assert_eq!(ws.root.leaves()[0], &vec![tabs[1], tabs[2], tabs[0]]);
    }
}
