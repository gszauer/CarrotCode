//! The menus as a `com.canonical.dbusmenu` tree, the layout a global menu bar reads over D-Bus (Moonlighter's menu bar
//! at the top of the screen). This is the pure part, used by the Linux exporter (`global_menu.rs`) and tested
//! everywhere: item ids that stay the same while the menus change, the item properties, and the diff that becomes
//! `LayoutUpdated` / `ItemsPropertiesUpdated`. Adapted from moonui's `dbusmenu.rs` (MoonlighterApps), for the
//! laid-out craft menu bar.
//!
//! Properties follow the dbusmenu spec, and only values other than the defaults are set: a property going back to its
//! default is reported removed. One extra for Moonlighter's shell, prefixed `x-moonui-` as the spec allows:
//! `x-moonui-shortcut-text`, the shortcut as the in-window menus write it (Ctrl+Shift+S).

use craft::menu::{Chord, CommandRef, ItemKind, MenuBar, Node as MenuNode};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    Str(String),
    Bool(bool),
    Int(i32),
    /// `shortcut`: aa(s), e.g. [["Control", "Shift", "s"]].
    Keys(Vec<Vec<String>>),
}

pub type Props = BTreeMap<&'static str, Prop>;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Node {
    pub props: Props,
    pub children: Vec<i32>,
}

/// What a row shows of its command now: the runtime's enabled state and checked state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub enabled: bool,
    pub checked: Option<bool>,
}

/// What changed since the last `update`.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    /// Items were added, removed or moved: `LayoutUpdated(revision, parent)`.
    pub layout: Option<(u32, i32)>,
    /// `ItemsPropertiesUpdated(updated, removed)` for items that were already there.
    pub updated: Vec<(i32, Props)>,
    pub removed: Vec<(i32, Vec<&'static str>)>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.layout.is_none() && self.updated.is_empty() && self.removed.is_empty()
    }
}

/// The exported tree. Item 0 is the root; its children are the top-level menus.
#[derive(Default)]
pub struct Tree {
    /// Stable key → id. Never shrinks, so an item that goes away and comes back gets its old id.
    ids: HashMap<String, i32>,
    next: i32,
    pub nodes: BTreeMap<i32, Node>,
    /// Item id → the command its row runs.
    pub commands: HashMap<i32, CommandRef>,
    pub revision: u32,
}

/// `label` with dbusmenu's mnemonic marks: `_` before `letter` (its first match, any case), and a literal underscore
/// written `__`.
pub fn mnemonic_label(label: &str, letter: Option<char>) -> String {
    let mark = letter.and_then(|l| label.char_indices().find(|(_, c)| c.eq_ignore_ascii_case(&l)).map(|(i, _)| i));
    let mut out = String::with_capacity(label.len() + 1);
    for (i, c) in label.char_indices() {
        if Some(i) == mark {
            out.push('_');
        }
        if c == '_' {
            out.push('_');
        }
        out.push(c);
    }
    out
}

/// The X keysym name of the chord's key, as dbusmenu clients expect it.
fn keysym(chord: &Chord) -> String {
    let name = chord.key.name();
    let sym = match name {
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        "Space" => "space",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        "+" => "plus",
        "-" => "minus",
        "=" => "equal",
        "," => "comma",
        "." => "period",
        "/" => "slash",
        "\\" => "backslash",
        ";" => "semicolon",
        ":" => "colon",
        "'" => "apostrophe",
        "[" => "bracketleft",
        "]" => "bracketright",
        "{" => "braceleft",
        "}" => "braceright",
        "`" => "grave",
        "|" => "bar",
        "?" => "question",
        "!" => "exclam",
        k if k.chars().count() == 1 => return k.to_lowercase(),
        k => k,
    };
    sym.to_owned()
}

/// The chord as dbusmenu's `shortcut`: [["Control", "Shift", "s"]], modifiers in libdbusmenu's order. Off macOS the
/// command modifier is Ctrl.
pub fn shortcut_keys(chord: &Chord) -> Vec<Vec<String>> {
    let m = chord.mods;
    let mut keys: Vec<String> = Vec::new();
    for (on, name) in [(m.cmd || m.ctrl, "Control"), (m.alt, "Alt"), (m.shift, "Shift")] {
        if on {
            keys.push(name.to_owned());
        }
    }
    keys.push(keysym(chord));
    vec![keys]
}

fn label_props(label: &str, letter: Option<char>, enabled: bool) -> Props {
    let mut p = Props::new();
    p.insert("label", Prop::Str(mnemonic_label(label, letter)));
    if !enabled {
        p.insert("enabled", Prop::Bool(false));
    }
    p
}

/// Whether no row of `nodes` can be chosen (a submenu shows greyed then, as in the in-window bar).
fn is_dead(nodes: &[MenuNode], state: &dyn Fn(&CommandRef) -> State) -> bool {
    !nodes.iter().any(|node| match node {
        MenuNode::Item(item) => item.enabled && state(&item.command).enabled,
        MenuNode::Submenu { children, enabled, .. } => *enabled && !is_dead(children, state),
        _ => false,
    })
}

struct Walk<'a> {
    state: &'a dyn Fn(&CommandRef) -> State,
    seen: HashMap<String, usize>,
    nodes: BTreeMap<i32, Node>,
    commands: HashMap<i32, CommandRef>,
}

impl Tree {
    /// An empty menu bar (revision 0), so a client that asks before the first update gets a valid root.
    pub fn new() -> Tree {
        let mut root = Props::new();
        root.insert("children-display", Prop::Str("submenu".into()));
        Tree { next: 1, nodes: BTreeMap::from([(0, Node { props: root, children: vec![] })]), ..Tree::default() }
    }

    fn id_for(&mut self, key: String) -> i32 {
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let id = self.next;
        self.next += 1;
        self.ids.insert(key, id);
        id
    }

    /// Item keys: an item is its command (with its parameters, so each encoding and language row is its own), so it
    /// keeps its id when relabelled or moved; a submenu is its parent's key plus its label, a separator or heading its
    /// parent's key plus which one it is.
    fn walk(&mut self, parent: &str, entries: &[MenuNode], w: &mut Walk<'_>) -> Vec<i32> {
        let mut kids = Vec::new();
        let mut others = 0;
        for entry in entries {
            let base = match entry {
                MenuNode::Item(item) => format!("c:{}", item.command.key()),
                MenuNode::Submenu { label, .. } => format!("{parent}/>{label}"),
                MenuNode::Separator | MenuNode::Heading(_) => {
                    others += 1;
                    format!("{parent}/-{others}")
                }
                // AppKit's own items (Services, …) are macOS only.
                _ => continue,
            };
            // The same command twice gets a second key.
            let n = w.seen.entry(base.clone()).or_insert(0);
            *n += 1;
            let key = if *n > 1 { format!("{base}#{n}") } else { base };
            let id = self.id_for(key.clone());
            let (props, children) = match entry {
                MenuNode::Item(item) => {
                    let now = (w.state)(&item.command);
                    let mut p = label_props(&item.label, None, item.enabled && now.enabled);
                    match item.kind {
                        ItemKind::Check(on) => {
                            p.insert("toggle-type", Prop::Str("checkmark".into()));
                            p.insert("toggle-state", Prop::Int(now.checked.unwrap_or(on) as i32));
                        }
                        ItemKind::Radio(on) => {
                            p.insert("toggle-type", Prop::Str("radio".into()));
                            p.insert("toggle-state", Prop::Int(on as i32));
                        }
                        _ => {}
                    }
                    if let Some(chord) = &item.shortcut {
                        p.insert("shortcut", Prop::Keys(shortcut_keys(chord)));
                        p.insert("x-moonui-shortcut-text", Prop::Str(chord.display(craft::host::target::Os::Linux)));
                    }
                    w.commands.insert(id, item.command.clone());
                    (p, Vec::new())
                }
                MenuNode::Submenu { label, children, enabled, .. } => {
                    let mut p = label_props(label, None, *enabled && !is_dead(children, w.state));
                    p.insert("children-display", Prop::Str("submenu".into()));
                    (p, self.walk(&key, children, w))
                }
                MenuNode::Heading(text) => (label_props(text, None, false), Vec::new()),
                _ => {
                    let mut p = Props::new();
                    p.insert("type", Prop::Str("separator".into()));
                    (p, Vec::new())
                }
            };
            w.nodes.insert(id, Node { props, children });
            kids.push(id);
        }
        kids
    }

    /// Replace the tree with `bar` (laid out), the menu titles marked with `mnemonic`'s letters and each row's state
    /// from `state`, and say what changed.
    pub fn update(&mut self, bar: &MenuBar, mnemonic: &dyn Fn(&str) -> Option<char>, state: &dyn Fn(&CommandRef) -> State) -> Changes {
        let mut w = Walk { state, seen: HashMap::new(), nodes: BTreeMap::new(), commands: HashMap::new() };
        let mut top = Vec::new();
        for menu in &bar.menus {
            let key = format!("m:{}", menu.title);
            let id = self.id_for(key.clone());
            let children = self.walk(&key, &menu.children, &mut w);
            let mut props = label_props(&menu.title, mnemonic(&menu.title), true);
            props.insert("children-display", Prop::Str("submenu".into()));
            w.nodes.insert(id, Node { props, children });
            top.push(id);
        }
        let mut root = Props::new();
        root.insert("children-display", Prop::Str("submenu".into()));
        w.nodes.insert(0, Node { props: root, children: top });

        let mut changes = Changes::default();
        let mut moved = Vec::new();
        for (id, n) in &w.nodes {
            let Some(old) = self.nodes.get(id) else { continue };
            if old.children != n.children {
                moved.push(*id);
            }
            let updated: Props = n.props.iter().filter(|(k, v)| old.props.get(*k) != Some(*v)).map(|(k, v)| (*k, v.clone())).collect();
            if !updated.is_empty() {
                changes.updated.push((*id, updated));
            }
            let removed: Vec<&'static str> = old.props.keys().filter(|k| !n.props.contains_key(*k)).copied().collect();
            if !removed.is_empty() {
                changes.removed.push((*id, removed));
            }
        }
        if !moved.is_empty() {
            self.revision += 1;
            // One changed submenu: clients reload only that one; otherwise everything.
            let parent = if moved.len() == 1 { moved[0] } else { 0 };
            changes.layout = Some((self.revision, parent));
        }
        self.nodes = w.nodes;
        self.commands = w.commands;
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::menu::{Item, Menu};

    fn bar(wrap: bool, extra: bool) -> MenuBar {
        let ch = |s: &str| s.parse::<Chord>().ok();
        let mut file = vec![
            Node::from(Item::new(CommandRef::new("file.new"), "New").shortcut(ch("Ctrl+N").unwrap())),
            MenuNode::Separator,
            Item::new(CommandRef::new("file.save_as"), "Save As…").shortcut(ch("Ctrl+Shift+S").unwrap()).into(),
        ];
        if extra {
            file.insert(1, Item::new(CommandRef::new("file.open"), "Open…").into());
        }
        let view = vec![
            Item::new(CommandRef::new("view.wrap"), "Word Wrap").check(wrap).into(),
            MenuNode::submenu("Zoom", vec![Item::new(CommandRef::new("view.zoom_in"), "Zoom In").shortcut(ch("Ctrl+=").unwrap()).into()]),
            MenuNode::submenu("Dead", vec![Item::new(CommandRef::new("view.dead"), "Nothing").enabled(false).into()]),
        ];
        MenuBar::new(vec![Menu::new("File", file), Menu::new("View", view)])
    }

    // Shadows the module's `Node` in the builder above: the menu model's node.
    use craft::menu::Node;

    fn update(t: &mut Tree, b: &MenuBar) -> Changes {
        let mnemonic = |title: &str| title.chars().next();
        t.update(b, &mnemonic, &|_| State { enabled: true, checked: None })
    }

    fn find(t: &Tree, id: &str) -> i32 {
        *t.commands.iter().find(|(_, c)| c.id == id).unwrap().0
    }

    #[test]
    fn labels_and_shortcuts() {
        assert_eq!(mnemonic_label("File", Some('F')), "_File");
        assert_eq!(mnemonic_label("Encoding", Some('N')), "E_ncoding");
        assert_eq!(mnemonic_label("Save_As", None), "Save__As");
        let mut t = Tree::new();
        update(&mut t, &bar(false, false));
        let save = &t.nodes[&find(&t, "file.save_as")].props;
        assert_eq!(save.get("shortcut"), Some(&Prop::Keys(vec![vec!["Control".into(), "Shift".into(), "s".into()]])));
        assert_eq!(save.get("x-moonui-shortcut-text"), Some(&Prop::Str("Ctrl+Shift+S".into())));
        let zoom = &t.nodes[&find(&t, "view.zoom_in")].props;
        assert_eq!(zoom.get("shortcut"), Some(&Prop::Keys(vec![vec!["Control".into(), "equal".into()]])));
        let root = &t.nodes[&0];
        assert_eq!(t.nodes[&root.children[0]].props.get("label"), Some(&Prop::Str("_File".into())));
        // A submenu with nothing to choose is greyed.
        let view = &t.nodes[&root.children[1]];
        assert_eq!(t.nodes[&view.children[2]].props.get("enabled"), Some(&Prop::Bool(false)));
        assert_eq!(t.nodes[&view.children[1]].props.get("enabled"), None);
    }

    #[test]
    fn stable_ids_and_diffs() {
        let mut t = Tree::new();
        assert_eq!(update(&mut t, &bar(false, false)).layout, Some((1, 0)));
        let wrap = find(&t, "view.wrap");
        assert_eq!(t.nodes[&wrap].props.get("toggle-state"), Some(&Prop::Int(0)));
        assert!(update(&mut t, &bar(false, false)).is_empty());
        // Checking is a property change of the same item.
        let ch = update(&mut t, &bar(true, false));
        assert_eq!(ch.layout, None);
        assert_eq!(ch.updated, vec![(wrap, Props::from([("toggle-state", Prop::Int(1))]))]);
        // A new item changes the File menu's layout only, and the others keep their ids.
        let save = find(&t, "file.save_as");
        let ch = update(&mut t, &bar(true, true));
        assert_eq!(ch.layout, Some((2, t.nodes[&0].children[0])));
        assert_eq!(find(&t, "file.save_as"), save);
        assert_eq!(find(&t, "view.wrap"), wrap);
        // The runtime's state greys an item.
        let ch = t.update(&bar(true, true), &|_| None, &|c| State { enabled: c.id != "file.new", checked: None });
        let new = find(&t, "file.new");
        assert!(ch.updated.contains(&(new, Props::from([("enabled", Prop::Bool(false))]))));
    }
}
