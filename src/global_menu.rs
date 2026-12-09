//! Linux: the menus in Moonlighter's menu bar at the top of the screen (its Mac OS X Style), the way global-menu
//! desktops do it. The menus are exported over the session bus as `com.canonical.dbusmenu` at `/MenuBar` (the tree
//! and its diffs are `dbusmenu.rs`), and the window is announced through
//! `com.canonical.AppMenu.Registrar.RegisterWindow(window id, "/MenuBar")`; the registrar knows the bus name from the
//! call's sender. A click comes back as `Event(id, "clicked")` and runs the item's command as a click in the in-window
//! bar does. Adapted from moonui's `global_menu.rs` (MoonlighterApps), the protocol Moonlighter's own apps use.
//!
//! The window id is the process id: Wayland has no window ids, and the shell matches it to the window by its Wayland
//! client's pid. Carrot Code has one window per process.
//!
//! When: `MOONUI_GLOBAL_MENU=0` never exports; `=1` exports and takes the menus out of the window even before a
//! registrar shows up; unset (the default) exports, and the menus leave the window only while a registrar has it.
//! Without a shell that shows menus, or while it restarts, the window keeps its own bar.

use crate::dbusmenu::{Prop, Props, State, Tree};
use craft::menu::{Builtin, CommandRef, MenuBar};
use serde::ser::{Serialize, SerializeStruct, Serializer};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use zbus::blocking::Connection;
use zbus::zvariant::{ObjectPath, OwnedValue, Signature, Type, Value};

pub const REGISTRAR: &str = "com.canonical.AppMenu.Registrar";
pub const REGISTRAR_PATH: &str = "/com/canonical/AppMenu/Registrar";
pub const MENU_PATH: &str = "/MenuBar";
pub const IFACE: &str = "com.canonical.dbusmenu";

fn owned(p: &Prop) -> Option<OwnedValue> {
    let v = match p {
        Prop::Str(s) => Value::from(s.clone()),
        Prop::Bool(b) => Value::from(*b),
        Prop::Int(i) => Value::from(*i),
        Prop::Keys(k) => Value::from(k.clone()),
    };
    // Only file descriptors fail to convert, and menus carry none.
    v.try_to_owned().ok()
}

/// Properties filtered by the names a client asked for (none: all).
fn props_dict(props: &Props, names: &[String]) -> HashMap<String, OwnedValue> {
    props.iter().filter(|(k, _)| names.is_empty() || names.iter().any(|n| n == *k)).filter_map(|(k, v)| Some((k.to_string(), owned(v)?))).collect()
}

/// A layout item, `(ia{sv}av)`: the children are variants holding the same structure.
struct LayoutItem {
    id: i32,
    props: HashMap<String, OwnedValue>,
    children: Vec<LayoutItem>,
}

impl Type for LayoutItem {
    const SIGNATURE: &'static Signature = &Signature::static_structure(&[i32::SIGNATURE, <HashMap<String, OwnedValue>>::SIGNATURE, <Vec<OwnedValue>>::SIGNATURE]);
}

impl Serialize for LayoutItem {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let kids: Vec<zbus::zvariant::SerializeValue<'_, LayoutItem>> = self.children.iter().map(zbus::zvariant::SerializeValue).collect();
        let mut st = s.serialize_struct("LayoutItem", 3)?;
        st.serialize_field("id", &self.id)?;
        st.serialize_field("props", &self.props)?;
        st.serialize_field("children", &kids)?;
        st.end()
    }
}

/// `depth` -1: everything below `id`; 0: the item alone.
fn layout(tree: &Tree, id: i32, depth: i32, names: &[String]) -> Option<LayoutItem> {
    let n = tree.nodes.get(&id)?;
    let children = if depth == 0 { Vec::new() } else { n.children.iter().filter_map(|c| layout(tree, *c, depth - 1, names)).collect() };
    Some(LayoutItem { id, props: props_dict(&n.props, names), children })
}

/// What the D-Bus side shares with the app.
struct Shared {
    tree: Mutex<Tree>,
    clicks: Mutex<Vec<CommandRef>>,
    ctx: egui::Context,
}

struct DbusMenu(Arc<Shared>);

fn lock_error() -> zbus::fdo::Error {
    zbus::fdo::Error::Failed("menu lock".into())
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    fn get_layout(&self, parent_id: i32, recursion_depth: i32, property_names: Vec<String>) -> zbus::fdo::Result<(u32, LayoutItem)> {
        let t = self.0.tree.lock().map_err(|_| lock_error())?;
        let l = layout(&t, parent_id, recursion_depth, &property_names).ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no menu item {parent_id}")))?;
        Ok((t.revision, l))
    }

    fn get_group_properties(&self, ids: Vec<i32>, property_names: Vec<String>) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let Ok(t) = self.0.tree.lock() else { return Vec::new() };
        // No ids: every item.
        let ids: Vec<i32> = if ids.is_empty() { t.nodes.keys().copied().collect() } else { ids };
        ids.iter().filter_map(|id| t.nodes.get(id).map(|n| (*id, props_dict(&n.props, &property_names)))).collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let t = self.0.tree.lock().map_err(|_| lock_error())?;
        t.nodes.get(&id).and_then(|n| n.props.get(name.as_str())).and_then(owned).ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no property {name} on {id}")))
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) -> zbus::fdo::Result<()> {
        if self.click(id, &event_id) { Ok(()) } else { Err(zbus::fdo::Error::InvalidArgs(format!("no menu item {id}"))) }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        events.iter().filter(|(id, event, _, _)| !self.click(*id, event)).map(|e| e.0).collect()
    }

    /// The tree is kept current every frame, so there is nothing to refresh.
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        let Ok(t) = self.0.tree.lock() else { return (Vec::new(), ids) };
        (Vec::new(), ids.into_iter().filter(|i| !t.nodes.contains_key(i)).collect())
    }

    #[zbus(signal)]
    async fn layout_updated(e: &zbus::object_server::SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn items_properties_updated(
        e: &zbus::object_server::SignalEmitter<'_>,
        updated_props: Vec<(i32, HashMap<String, OwnedValue>)>,
        removed_props: Vec<(i32, Vec<String>)>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn item_activation_requested(e: &zbus::object_server::SignalEmitter<'_>, id: i32, timestamp: u32) -> zbus::Result<()>;

    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn text_direction(&self) -> String {
        "ltr".into()
    }
    #[zbus(property)]
    fn status(&self) -> String {
        "normal".into()
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }
}

impl DbusMenu {
    /// A click on an enabled item queues its command and wakes the app; other events ("opened", "hovered") do nothing.
    fn click(&self, id: i32, event: &str) -> bool {
        let Ok(t) = self.0.tree.lock() else { return false };
        let Some(n) = t.nodes.get(&id) else { return false };
        if event == "clicked"
            && n.props.get("enabled") != Some(&Prop::Bool(false))
            && let Some(command) = t.commands.get(&id)
        {
            if let Ok(mut clicks) = self.0.clicks.lock() {
                clicks.push(command.clone());
            }
            self.0.ctx.request_repaint();
        }
        true
    }
}

/// The menus exported to the shell's menu bar.
pub struct GlobalMenu {
    conn: Connection,
    shared: Arc<Shared>,
    /// A registrar has the window: the shell shows its menus.
    registered: Arc<AtomicBool>,
    /// `MOONUI_GLOBAL_MENU=1`: the menus leave the window without a registrar.
    forced: bool,
}

/// Whether the menus are exported (`MOONUI_GLOBAL_MENU`): `None` off, `Some(true)` forced out of the window.
fn mode() -> Option<bool> {
    match std::env::var("MOONUI_GLOBAL_MENU").as_deref() {
        Ok("0") => None,
        Ok("1") => Some(true),
        _ => Some(false),
    }
}

fn register(conn: &Connection, window_id: u32) -> bool {
    let path = ObjectPath::from_static_str_unchecked(MENU_PATH);
    conn.call_method(Some(REGISTRAR), REGISTRAR_PATH, Some(REGISTRAR), "RegisterWindow", &(window_id, path)).is_ok()
}

fn registrar_present(conn: &Connection) -> bool {
    zbus::blocking::fdo::DBusProxy::new(conn).ok().and_then(|d| d.name_has_owner(REGISTRAR.try_into().ok()?).ok()).unwrap_or(false)
}

impl GlobalMenu {
    /// Exports the menus and announces the window, now and whenever a registrar appears later (the shell starting or
    /// restarting). `None` when turned off or without a session bus.
    pub fn start(ctx: &egui::Context) -> Option<GlobalMenu> {
        let forced = mode()?;
        let shared = Arc::new(Shared { tree: Mutex::new(Tree::new()), clicks: Mutex::new(Vec::new()), ctx: ctx.clone() });
        let conn = zbus::blocking::connection::Builder::session().ok()?.serve_at(MENU_PATH, DbusMenu(shared.clone())).ok()?.build().ok()?;
        let registered = Arc::new(AtomicBool::new(false));
        let window_id = std::process::id();
        // Watch the registrar's name before asking, so one that starts in between isn't missed.
        let changes = zbus::blocking::fdo::DBusProxy::new(&conn).and_then(|d| d.receive_name_owner_changed_with_args(&[(0, REGISTRAR)]));
        if let Ok(changes) = changes {
            let (conn, registered, ctx) = (conn.clone(), registered.clone(), ctx.clone());
            let _ = std::thread::Builder::new().name("carrot-global-menu".into()).spawn(move || {
                for signal in changes {
                    let Ok(args) = signal.args() else { continue };
                    let up = args.new_owner().is_some() && register(&conn, window_id);
                    registered.store(up, Ordering::SeqCst);
                    // The title bar shows or hides the in-window menus.
                    ctx.request_repaint();
                }
            });
        }
        registered.store(registrar_present(&conn) && register(&conn, window_id), Ordering::SeqCst);
        Some(GlobalMenu { conn, shared, registered, forced })
    }

    /// Whether the shell shows the menus, so the window leaves them out.
    pub fn shown(&self) -> bool {
        self.forced || self.registered.load(Ordering::SeqCst)
    }

    /// The commands clicked in the shell's menus since the last call, oldest first.
    pub fn take_clicks(&self) -> Vec<CommandRef> {
        self.shared.clicks.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default()
    }

    /// Brings the export up to date with `bar` (laid out for Linux); the changes go out as signals.
    pub fn sync(&self, bar: &MenuBar, mnemonic: &dyn Fn(&str) -> Option<char>, state: &dyn Fn(&CommandRef) -> State) {
        let changes = match self.shared.tree.lock() {
            Ok(mut t) => t.update(bar, mnemonic, state),
            Err(_) => return,
        };
        if changes.is_empty() {
            return;
        }
        if !changes.updated.is_empty() || !changes.removed.is_empty() {
            let updated: Vec<(i32, HashMap<String, OwnedValue>)> = changes.updated.iter().map(|(id, p)| (*id, props_dict(p, &[]))).collect();
            let removed: Vec<(i32, Vec<String>)> = changes.removed.iter().map(|(id, r)| (*id, r.iter().map(|s| s.to_string()).collect())).collect();
            let _ = self.conn.emit_signal(None::<&str>, MENU_PATH, IFACE, "ItemsPropertiesUpdated", &(updated, removed));
        }
        if let Some((revision, parent)) = changes.layout {
            let _ = self.conn.emit_signal(None::<&str>, MENU_PATH, IFACE, "LayoutUpdated", &(revision, parent));
        }
    }
}

/// Runs a command chosen in the shell's menus as the in-window bar runs it: the built-in Quit and Minimize act on the
/// window, everything else is fired as a menu command.
pub fn run(ctx: &egui::Context, command: CommandRef) {
    use craft::ui::runtime::commands::{FireSource, fire};
    use craft::ui::runtime::windows::{WindowAction, WindowHost};
    match Builtin::of(&command) {
        Some(Builtin::Quit) => WindowHost::of(ctx).act(egui::ViewportId::ROOT, WindowAction::Close),
        Some(Builtin::Minimize) => WindowHost::of(ctx).act(egui::ViewportId::ROOT, WindowAction::Minimize),
        _ => fire(ctx, command, FireSource::Menu),
    };
}
