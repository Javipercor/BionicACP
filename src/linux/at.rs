// Small synchronous binding to the Ubuntu AT-SPI 2 ABI. All object operations
// run on a single thread, and all owned references are released on drop.
use super::*;
use std::ffi::{c_char, c_void, CStr};
type Ptr = *mut c_void;
const NIL: Ptr = std::ptr::null_mut();
#[repr(C)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
#[link(name = "libatspi.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn atspi_init() -> i32;
    fn atspi_get_desktop(i: i32) -> Ptr;
    fn atspi_accessible_get_process_id(o: Ptr, e: Ptr) -> u32;
    fn atspi_accessible_get_child_count(o: Ptr, e: Ptr) -> i32;
    fn atspi_accessible_get_child_at_index(o: Ptr, i: i32, e: Ptr) -> Ptr;
    fn atspi_accessible_get_role(o: Ptr, e: Ptr) -> i32;
    fn atspi_accessible_get_name(o: Ptr, e: Ptr) -> *mut c_char;
    fn atspi_accessible_get_state_set(o: Ptr) -> Ptr;
    fn atspi_state_set_contains(o: Ptr, s: i32) -> i32;
    fn atspi_accessible_get_component_iface(o: Ptr) -> Ptr;
    fn atspi_component_grab_focus(o: Ptr, e: Ptr) -> i32;
    fn atspi_component_get_extents(o: Ptr, coord: i32, e: Ptr) -> *mut Rect;
    fn atspi_component_scroll_to(o: Ptr, how: i32, e: Ptr) -> i32;
    fn atspi_accessible_get_text_iface(o: Ptr) -> Ptr;
    fn atspi_text_get_text(o: Ptr, start: i32, end: i32, e: Ptr) -> *mut c_char;
    fn atspi_accessible_get_action_iface(o: Ptr) -> Ptr;
    fn atspi_action_get_n_actions(o: Ptr, e: Ptr) -> i32;
    fn atspi_action_get_action_name(o: Ptr, i: i32, e: Ptr) -> *mut c_char;
    fn atspi_action_do_action(o: Ptr, i: i32, e: Ptr) -> i32;
}
#[link(name = "libglib-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn g_free(p: Ptr);
    fn g_main_context_iteration(c: Ptr, block: i32) -> i32;
}
#[link(name = "libgobject-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn g_object_unref(o: Ptr);
}
struct Obj(Ptr);
impl Drop for Obj {
    fn drop(&mut self) {
        unsafe { g_object_unref(self.0) }
    }
}
fn own(p: Ptr) -> Option<Obj> {
    if p.is_null() {
        None
    } else {
        Some(Obj(p))
    }
}
unsafe fn string(p: *mut c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = CStr::from_ptr(p).to_string_lossy().into_owned();
    g_free(p.cast());
    s
}
pub fn wait(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    loop {
        for _ in 0..128 {
            if unsafe { g_main_context_iteration(NIL, 0) } == 0 {
                break;
            }
        }
        if Instant::now() >= until {
            break;
        }
        sleep(Duration::from_millis(12))
    }
}
pub const PAGE_TAB: i32 = 37;
pub const PANEL: i32 = 39;
pub const SECTION: i32 = 85;
pub const ENTRY: i32 = 79;
pub const ARTICLE: i32 = 109;
pub const STATIC: i32 = 116;
pub const EDIT: i32 = 7;
pub const ENABLED: i32 = 8;
pub const EXPANDED: i32 = 10;
pub const FOCUSED: i32 = 12;
pub const SELECTED: i32 = 23;
pub const SHOW: i32 = 25;
pub const BUTTON: i32 = 43;
pub const COMBO: i32 = 11;
pub const TOGGLE: i32 = 62;
pub const MENU_ITEM: i32 = 35;
pub struct Node {
    obj: Obj,
    pub role: i32,
    pub name: String,
    pub end: usize,
}
impl Node {
    pub fn control(&self) -> bool {
        matches!(self.role, BUTTON | COMBO | TOGGLE | MENU_ITEM | 32 | 45 | 8)
    }
    pub fn has(&self, s: i32) -> bool {
        unsafe {
            own(atspi_accessible_get_state_set(self.obj.0))
                .is_some_and(|o| atspi_state_set_contains(o.0, s) != 0)
        }
    }
    pub fn text(&self) -> Option<String> {
        unsafe {
            let o = own(atspi_accessible_get_text_iface(self.obj.0))?;
            let p = atspi_text_get_text(o.0, 0, -1, NIL);
            if p.is_null() {
                None
            } else {
                Some(string(p))
            }
        }
    }
    fn component(&self) -> Result<Obj> {
        own(unsafe { atspi_accessible_get_component_iface(self.obj.0) })
            .context("Missing AT-SPI component")
    }
    pub fn focus(&self) -> Result<()> {
        ensure!(
            unsafe { atspi_component_grab_focus(self.component()?.0, NIL) } != 0,
            "Could not focus component"
        );
        wait(200);
        Ok(())
    }
    pub fn scroll(&self) -> Result<()> {
        unsafe { atspi_component_scroll_to(self.component()?.0, 6, NIL) };
        wait(280);
        Ok(())
    }
    pub fn point(&self) -> Result<(i32, i32)> {
        unsafe {
            let p = atspi_component_get_extents(self.component()?.0, 0, NIL);
            ensure!(!p.is_null(), "Missing coordinates");
            let Rect { x, y, w, h } = p.read();
            g_free(p.cast());
            ensure!(
                x >= 0 && y >= 0 && (5..=600).contains(&w) && (5..=100).contains(&h),
                "Invalid label position or size"
            );
            Ok((x + w / 2, y + h / 2))
        }
    }
    pub fn click(&self, pid: u32) -> Result<()> {
        active(pid)?;
        ensure!(self.has(ENABLED), "Control disabled");
        unsafe {
            let a = own(atspi_accessible_get_action_iface(self.obj.0))
                .context("Missing Action interface")?;
            for i in 0..atspi_action_get_n_actions(a.0, NIL) {
                let s = string(atspi_action_get_action_name(a.0, i, NIL)).to_lowercase();
                if matches!(
                    s.as_str(),
                    "click" | "press" | "activate" | "check" | "open" | "showmenu"
                ) {
                    ensure!(
                        atspi_action_do_action(a.0, i, NIL) != 0,
                        "Action not confirmed"
                    );
                    return Ok(());
                }
            }
        }
        bail!("No clickable action")
    }
}
// Keep preorder and exclusive subtree ends without recursion or a fixed tree size.
fn visit(root: Obj) -> Result<Vec<Node>> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut active = std::collections::HashSet::new();
    let mut stack = Vec::new();
    let mut next = Some(root);
    unsafe {
        loop {
            if let Some(obj) = next.take() {
                let p = obj.0;
                ensure!(active.insert(p), "Cycle in accessibility tree");
                stack.push((nodes.len(), 0, atspi_accessible_get_child_count(p, NIL)));
                nodes.push(Node {
                    obj,
                    role: atspi_accessible_get_role(p, NIL),
                    name: string(atspi_accessible_get_name(p, NIL)),
                    end: 0,
                });
            }
            let Some((index, child, count)) = stack.last_mut() else {
                break;
            };
            let p = nodes[*index].obj.0;
            if *child < *count {
                next = own(atspi_accessible_get_child_at_index(p, *child, NIL));
                *child += 1;
            } else {
                nodes[*index].end = nodes.len();
                active.remove(&p);
                stack.pop();
            }
        }
    }
    Ok(nodes)
}
pub fn tree(pid: u32) -> Result<Vec<Node>> {
    unsafe {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            atspi_init();
        });
        wait(0);
        let desk = own(atspi_get_desktop(0)).context("AT-SPI desktop not found")?;
        for i in 0..atspi_accessible_get_child_count(desk.0, NIL) {
            if let Some(app) = own(atspi_accessible_get_child_at_index(desk.0, i, NIL)) {
                if atspi_accessible_get_process_id(app.0, NIL) == pid {
                    return visit(app);
                }
            }
        }
    }
    bail!("Bionic not found on the virtual AT-SPI bus")
}
