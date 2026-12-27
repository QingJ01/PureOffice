//! The data-driven Ribbon every component shares: tabs → groups → controls,
//! each control bound to a [`Cmd`]. Two layouts, like Office: classic (three
//! rows of controls with group labels) and simplified (one row). When the
//! window narrows, groups shrink from the right: big buttons become small
//! ones, small ones lose their labels, and finally a group folds into one
//! dropdown button.

use crate::fluent;
use crate::ui::TipExt;
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::Family;
use std::rc::Rc;

/// A command body; the `usize` is the click count (2 = double click).
pub type Run<V> = Rc<dyn Fn(&mut V, usize, &mut Window, &mut Context<V>)>;
pub type Check<V> = Rc<dyn Fn(&V) -> bool>;

pub struct Cmd<V> {
    pub id: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    pub icon: &'static str,
    pub keys: Option<&'static str>,
    pub run: Run<V>,
    pub on: Option<Check<V>>,
    pub enabled: Option<Check<V>>,
}

impl<V> Clone for Cmd<V> {
    fn clone(&self) -> Self {
        Cmd { id: self.id, zh: self.zh, en: self.en, icon: self.icon, keys: self.keys, run: self.run.clone(), on: self.on.clone(), enabled: self.enabled.clone() }
    }
}

impl<V: 'static> Cmd<V> {
    pub fn new(id: &'static str, zh: &'static str, en: &'static str, icon: &'static str, run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        Cmd { id, zh, en, icon, keys: None, run: Rc::new(move |v, _, w, cx| run(v, w, cx)), on: None, enabled: None }
    }
    /// A command that needs the click (double-click for sticky 格式刷).
    pub fn click(id: &'static str, zh: &'static str, en: &'static str, icon: &'static str, run: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static) -> Self {
        Cmd { id, zh, en, icon, keys: None, run: Rc::new(run), on: None, enabled: None }
    }
    pub fn keys(mut self, k: &'static str) -> Self {
        self.keys = Some(crate::shortcuts::keys(k));
        self
    }
    pub fn on(mut self, f: impl Fn(&V) -> bool + 'static) -> Self {
        self.on = Some(Rc::new(f));
        self
    }
    pub fn enabled(mut self, f: impl Fn(&V) -> bool + 'static) -> Self {
        self.enabled = Some(Rc::new(f));
        self
    }
    pub fn label(&self) -> &'static str {
        crate::settings::tr(self.zh, self.en)
    }
}

pub enum Ctl<V> {
    /// Icon over label, full height.
    Big(Cmd<V>),
    /// Icon and label on one line.
    Small(Cmd<V>),
    /// Icon only (B / I / U …).
    Icon(Cmd<V>),
    /// Up to three controls stacked.
    Col(Vec<Ctl<V>>),
    /// Controls side by side on one line.
    Row(Vec<Ctl<V>>),
    /// Anything else (font box, style gallery); `width` in classic layout.
    /// `shows` is what `render` reads from the view.
    Custom { width: f32, shows: Rc<dyn Fn(&V) -> String>, render: Rc<dyn Fn(&V, &mut Window, &mut Context<V>) -> AnyElement> },
    /// A split button: the face runs `cmd` (the last color, the usual
    /// border), the caret opens `items`; `big` draws it full height.
    Menu { cmd: Cmd<V>, items: Items<V>, big: bool },
    /// A value box with a dropdown list (font name, font size).
    Combo { id: &'static str, width: f32, value: Rc<dyn Fn(&V) -> String>, items: Items<V> },
}

/// A dropdown's entries, built when it opens (layouts differ per deck).
pub type Items<V> = Rc<dyn Fn(&V) -> Vec<Item<V>>>;

/// Entries that never change.
pub fn fixed<V: 'static>(items: Vec<Item<V>>) -> Items<V> {
    let items = Rc::new(items);
    Rc::new(move |_| items.iter().cloned().collect())
}

/// One entry of a dropdown: a row with an icon, or a color swatch.
pub struct Item<V> {
    pub label: SharedString,
    pub icon: Option<&'static str>,
    pub swatch: Option<u32>,
    /// Drawn in its own font (font name lists).
    pub font: Option<&'static str>,
    pub run: Run<V>,
}

impl<V> Clone for Item<V> {
    fn clone(&self) -> Self {
        Item { label: self.label.clone(), icon: self.icon, swatch: self.swatch, font: self.font, run: self.run.clone() }
    }
}

impl<V: 'static> Item<V> {
    pub fn new(zh: &'static str, en: &'static str, icon: Option<&'static str>, run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        Self::text(crate::settings::tr(zh, en), icon, run)
    }
    pub fn text(label: impl Into<SharedString>, icon: Option<&'static str>, run: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static) -> Self {
        Item { label: label.into(), icon, swatch: None, font: None, run: Rc::new(move |v, _, w, cx| run(v, w, cx)) }
    }
    pub fn font(mut self, f: &'static str) -> Self {
        self.font = Some(f);
        self
    }
}

/// Office's color grid: a theme row, its tints and shade, standard colors.
pub const THEME: [u32; 10] = [0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47];
pub const STANDARD: [u32; 10] = [0xC00000, 0xFF0000, 0xFFC000, 0xFFFF00, 0x92D050, 0x00B050, 0x00B0F0, 0x0070C0, 0x002060, 0x7030A0];

fn mix(c: u32, to: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (a, b) = (((c >> s) & 0xFF) as f32, ((to >> s) & 0xFF) as f32);
        ((a + (b - a) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// The swatch items of a color menu; `none` adds a first row (自动 / 无填充).
pub fn palette<V: 'static>(none: Option<(&'static str, &'static str)>, set: impl Fn(&mut V, Option<u32>, &mut Window, &mut Context<V>) + 'static) -> Items<V> {
    let set = Rc::new(set);
    let mut out = vec![];
    if let Some((zh, en)) = none {
        let s = set.clone();
        out.push(Item::new(zh, en, Some("dismiss"), move |v, w, cx| s(v, None, w, cx)));
    }
    let rows = [(0xFFFFFF, 0.), (0xFFFFFF, 0.8), (0xFFFFFF, 0.4), (0x000000, 0.25), (0x000000, 0.5)];
    let mut colors: Vec<u32> = rows.iter().flat_map(|&(to, t)| THEME.iter().map(move |&c| mix(c, to, t))).collect();
    colors.extend(STANDARD);
    for c in colors {
        let s = set.clone();
        out.push(Item { label: SharedString::default(), icon: None, swatch: Some(c), font: None, run: Rc::new(move |v, _, w, cx| s(v, Some(c), w, cx)) });
    }
    fixed(out)
}

pub struct Group<V> {
    pub zh: &'static str,
    pub en: &'static str,
    pub icon: &'static str,
    pub ctls: Vec<Ctl<V>>,
}

pub struct Tab<V> {
    pub id: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    pub groups: Vec<Group<V>>,
    /// Shown only while its object is selected (表格设计, 图片格式).
    pub contextual: bool,
    /// When a contextual tab is shown; None = always.
    pub show: Option<fn(&V) -> bool>,
}

pub fn group<V>(zh: &'static str, en: &'static str, icon: &'static str, ctls: Vec<Ctl<V>>) -> Group<V> {
    Group { zh, en, icon, ctls }
}

pub fn tab<V>(id: &'static str, zh: &'static str, en: &'static str, groups: Vec<Group<V>>) -> Tab<V> {
    Tab { id, zh, en, groups, contextual: false, show: None }
}

/// A tab that appears, in the accent colour, only while `show` holds.
pub fn contextual_tab<V>(id: &'static str, zh: &'static str, en: &'static str, show: fn(&V) -> bool, groups: Vec<Group<V>>) -> Tab<V> {
    Tab { id, zh, en, groups, contextual: true, show: Some(show) }
}

#[derive(Default, Clone)]
pub struct RibbonState {
    pub tab: usize,
    pub simplified: bool,
    /// The group whose dropdown is open (a group folded by width).
    pub open_group: Option<usize>,
    /// The open `Menu` / `Combo` dropdown.
    pub open_menu: Option<&'static str>,
}

pub struct Ribbon<V> {
    pub family: Family,
    pub tabs: Vec<Tab<V>>,
    /// 文件 → Backstage.
    pub file: Run<V>,
    pub state: fn(&mut V) -> &mut RibbonState,
}

/// `build`'s Ribbon. Views ask for it every frame, and it never changes, but
/// for the language its menus were written in.
pub fn shared<V: 'static>(build: fn() -> Ribbon<V>) -> Rc<Ribbon<V>> {
    use std::{any::{Any, TypeId}, cell::RefCell, collections::HashMap};
    thread_local!(static BUILT: RefCell<HashMap<(TypeId, bool), Rc<dyn Any>>> = RefCell::default());
    let key = (TypeId::of::<V>(), crate::settings::english());
    if let Some(r) = BUILT.with_borrow(|b| b.get(&key).cloned()) { return r.downcast().unwrap() }
    let r = Rc::new(build());
    BUILT.with_borrow_mut(|b| b.insert(key, r.clone()));
    r
}

/// How tall the Ribbon is, and a number that changes with anything it shows.
/// `None` while a dropdown is open: draw it every frame.
pub struct Look { pub height: f32, pub state: Option<u64> }

/// A command as the title bar's search lists it.
#[derive(Clone)]
pub struct CmdInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    pub keys: Option<&'static str>,
}

impl<V: 'static> Ribbon<V> {
    /// Reads from `view` exactly what [`render`] does.
    pub fn look(&self, view: &mut V) -> Look {
        use std::hash::{DefaultHasher, Hash, Hasher};
        fn walk<V>(c: &Ctl<V>, view: &V, h: &mut DefaultHasher) {
            match c {
                Ctl::Big(x) | Ctl::Small(x) | Ctl::Icon(x) | Ctl::Menu { cmd: x, .. } => (x.on.as_ref().is_some_and(|f| f(view)), command_enabled(&x.enabled, view)).hash(h),
                Ctl::Col(v) | Ctl::Row(v) => v.iter().for_each(|c| walk(c, view, h)),
                Ctl::Combo { value, .. } => value(view).hash(h),
                Ctl::Custom { shows, .. } => shows(view).hash(h),
            }
        }
        let st = (self.state)(view).clone();
        let height = TABS_H + if st.simplified { SIMPLE_H } else { CLASSIC_H } + 6.;
        let shown: Vec<bool> = self.tabs.iter().map(|t| t.show.is_none_or(|f| f(view))).collect();
        // `render` leaves a contextual tab that is gone.
        if st.open_menu.is_some() || st.open_group.is_some() || !shown.get(st.tab).copied().unwrap_or(false) { return Look { height, state: None } }
        let mut h = DefaultHasher::new();
        (st.tab, st.simplified, shown).hash(&mut h);
        self.tabs[st.tab].groups.iter().flat_map(|g| &g.ctls).for_each(|c| walk(c, view, &mut h));
        Look { height, state: Some(h.finish()) }
    }

    pub fn infos(&self) -> Vec<CmdInfo> {
        let mut seen = std::collections::HashSet::new();
        self.commands().into_iter().filter(|c| seen.insert(c.label())).map(|c| CmdInfo { id: c.id, label: c.label(), icon: c.icon, keys: c.keys }).collect()
    }

    /// Run command `id` as a single click (search results).
    pub fn run(&self, id: &str, view: &mut V, window: &mut Window, cx: &mut Context<V>) {
        if let Some(c) = self.commands().into_iter().find(|c| c.id == id && command_enabled(&c.enabled, view)) {
            (c.run)(view, 1, window, cx);
        }
    }

    /// Every command, for the title bar's command search.
    pub fn commands(&self) -> Vec<Cmd<V>> {
        fn walk<V>(c: &Ctl<V>, out: &mut Vec<Cmd<V>>) {
            match c {
                Ctl::Big(x) | Ctl::Small(x) | Ctl::Icon(x) | Ctl::Menu { cmd: x, .. } => out.push(x.clone()),
                Ctl::Col(v) | Ctl::Row(v) => v.iter().for_each(|c| walk(c, out)),
                Ctl::Custom { .. } | Ctl::Combo { .. } => {}
            }
        }
        let mut out = vec![];
        for t in &self.tabs {
            for g in &t.groups {
                g.ctls.iter().for_each(|c| walk(c, &mut out));
            }
        }
        out
    }
}

fn command_enabled<V>(enabled: &Option<Check<V>>, view: &V) -> bool {
    enabled.as_ref().is_none_or(|f| f(view))
}

fn menu_open<V>(cmd: &Cmd<V>, open: Option<&'static str>, view: &V) -> bool {
    command_enabled(&cmd.enabled, view) && open == Some(cmd.id)
}

const TABS_H: f32 = 36.;
const CLASSIC_H: f32 = 100.;
const SIMPLE_H: f32 = 40.;
/// Tab row + classic card + margin: the height views reserve for the Ribbon.
pub const TOTAL_H: f32 = TABS_H + CLASSIC_H + 6.;

/// Rough text width for layout decisions (CJK ≈ 12px, ASCII ≈ 6.5px at 12px).
fn text_w(s: &str) -> f32 {
    s.chars().map(|c| if c.is_ascii() { 6.5 } else { 12. }).sum()
}

/// Size steps a group goes through as space runs out.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Fit {
    Full,
    Medium,
    Compact,
    Folded,
}

fn ctl_w<V: 'static>(c: &Ctl<V>, fit: Fit) -> f32 {
    match c {
        Ctl::Big(x) if fit == Fit::Full => (text_w(x.label()) + 14.).max(48.),
        Ctl::Big(x) | Ctl::Small(x) if fit != Fit::Compact => text_w(x.label()) + 36.,
        Ctl::Big(_) | Ctl::Small(_) | Ctl::Icon(_) => 28.,
        Ctl::Col(v) => v.iter().map(|c| match c {
            Ctl::Menu { cmd, big: false, .. } if fit != Fit::Compact => ctl_w(&Ctl::Small(cmd.clone()), fit) + 14.,
            c => ctl_w(c, fit),
        }).fold(0., f32::max),
        Ctl::Row(v) => v.iter().map(|c| ctl_w(c, fit)).sum::<f32>() + 2. * v.len() as f32,
        Ctl::Custom { width, .. } | Ctl::Combo { width, .. } => *width,
        Ctl::Menu { cmd, big, .. } => ctl_w(&if *big { Ctl::Big(cmd.clone()) } else { Ctl::Icon(cmd.clone()) }, fit) + 14.,
    }
}

fn group_w<V: 'static>(g: &Group<V>, fit: Fit) -> f32 {
    if fit == Fit::Folded {
        return text_w(crate::settings::tr(g.zh, g.en)).max(28.) + 22.;
    }
    let body: f32 = g.ctls.iter().map(|c| ctl_w(c, fit) + 2.).sum();
    body.max(text_w(crate::settings::tr(g.zh, g.en))) + 17.
}

/// Per-group fit for `avail` px: shrink the rightmost group one step at a
/// time until everything fits. A step that would make a group wider (big
/// buttons turning into labelled small ones) is skipped for that group.
fn fits<V: 'static>(groups: &[Group<V>], avail: f32) -> Vec<Fit> {
    let mut f = vec![Fit::Full; groups.len()];
    let total = |f: &[Fit]| groups.iter().zip(f).map(|(g, &x)| group_w(g, x)).sum::<f32>();
    for step in [Fit::Medium, Fit::Compact, Fit::Folded] {
        for i in (0..groups.len()).rev() {
            if total(&f) <= avail {
                return f;
            }
            if group_w(&groups[i], step) < group_w(&groups[i], f[i]) {
                f[i] = step;
            }
        }
    }
    f
}

pub fn render<V: Render + 'static>(r: &Ribbon<V>, view: &mut V, window: &mut Window, cx: &mut Context<V>) -> AnyElement {
    let shown: Vec<bool> = r.tabs.iter().map(|t| t.show.is_none_or(|f| f(view))).collect();
    // The selection left a contextual tab: back to the first one.
    if !shown.get((r.state)(view).tab).copied().unwrap_or(false) {
        (r.state)(view).tab = 0;
    }
    let st = (r.state)(view).clone();
    let accent = fluent::accent(r.family);
    let tab_ix = st.tab.min(r.tabs.len().saturating_sub(1));
    let state = r.state;
    // ---- tab row ----
    let file_run = r.file.clone();
    let mut row = div().h(px(TABS_H)).px(px(8.)).flex().items_center().gap(px(2.)).child(
        div()
            .id("rb-file")
            .h(px(28.))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .text_size(px(13.))
            .text_color(accent)
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|d| d.bg(fluent::hover()))
            .on_click(cx.listener(move |v, ev: &ClickEvent, w, cx| (file_run)(v, ev.click_count(), w, cx)))
            .child(crate::ui::ui_text(crate::settings::tr("文件", "File"))),
    );
    for (i, t) in r.tabs.iter().enumerate().filter(|&(i, _)| shown[i]) {
        let on = i == tab_ix;
        row = row.child(
            div()
                .id(SharedString::from(t.id))
                .h(px(32.))
                .px(px(10.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|d| d.bg(fluent::hover()))
                .on_click(cx.listener(move |v, _, _, cx| {
                    let s = state(v);
                    s.tab = i;
                    s.open_group = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(if t.contextual { accent } else { fluent::text() })
                        .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(crate::ui::ui_text(crate::settings::tr(t.zh, t.en))),
                )
                .child(div().mt(px(3.)).h(px(3.)).w(px(text_w(crate::settings::tr(t.zh, t.en)).max(16.))).rounded(px(2.)).when(on, |d| d.bg(accent))),
        );
    }
    let simplified = st.simplified;
    row = row.child(div().flex_1()).child(
        div()
            .id("rb-layout")
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|d| d.bg(fluent::hover()))
            .tip(if simplified { crate::settings::tr("经典功能区", "Classic ribbon") } else { crate::settings::tr("简化功能区", "Simplified ribbon") }, None)
            .on_click(cx.listener(move |v, _, _, cx| {
                let s = state(v);
                s.simplified = !s.simplified;
                s.open_group = None;
                cx.notify();
            }))
            .child(fluent::icon(if simplified { "chevron_down" } else { "chevron_up" }, 16., fluent::text_secondary())),
    );

    // ---- body card ----
    let Some(t) = r.tabs.get(tab_ix) else { return row.into_any_element() };
    let avail = f32::from(window.viewport_size().width) - 32.;
    let fit = if simplified { vec![Fit::Compact; t.groups.len()] } else { fits(&t.groups, avail) };
    let mut body = div().flex().h_full();
    for (gi, g) in t.groups.iter().enumerate() {
        let f = fit[gi];
        let mut col = div().flex().flex_col().h_full().px(px(6.)).border_r_1().border_color(fluent::divider());
        let content = if f == Fit::Folded {
            let open = st.open_group == Some(gi);
            let mut b = big_button(SharedString::from(format!("rb-fold-{gi}")), g.icon, crate::settings::tr(g.zh, g.en), true, false, simplified, true)
                .on_click(cx.listener(move |v, _, _, cx| {
                    let s = state(v);
                    s.open_group = if s.open_group == Some(gi) { None } else { Some(gi) };
                    cx.notify();
                }))
                .into_any_element();
            if open {
                let items: Vec<AnyElement> = g.ctls.iter().map(|c| ctl(c, Fit::Medium, Env { state, open: None, nested: true }, view, window, cx)).collect();
                b = div()
                    .child(b)
                    .child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(
                        div().occlude().mt(px(4.)).p(px(6.)).flex().items_start().gap(px(2.)).bg(fluent::surface()).rounded(px(6.)).border_1().border_color(fluent::stroke()).shadow_lg().children(items),
                    )))
                    .into_any_element();
            }
            b
        } else {
            div().flex().flex_1().items_center().gap(px(2.)).children(g.ctls.iter().map(|c| ctl(c, f, Env { state, open: st.open_menu, nested: false }, view, window, cx)).collect::<Vec<_>>()).into_any_element()
        };
        col = col.child(div().flex().flex_1().items_center().child(content));
        if !simplified {
            col = col.child(div().h(px(16.)).flex().justify_center().text_size(px(11.)).text_color(fluent::text_secondary()).child(crate::ui::ui_text(crate::settings::tr(g.zh, g.en))));
        }
        body = body.child(col);
    }
    div()
        .flex_none()
        .flex()
        .flex_col()
        .bg(fluent::window_bg())
        .child(row)
        .child(
            div()
                .mx(px(8.))
                .mb(px(6.))
                .h(px(if simplified { SIMPLE_H } else { CLASSIC_H }))
                .px(px(4.))
                .py(px(2.))
                .bg(fluent::surface())
                .rounded(px(8.))
                .border_1()
                .border_color(fluent::divider())
                .overflow_hidden()
                .child(body),
        )
        .into_any_element()
}

/// What a control needs beyond itself: where the open dropdown lives.
/// `nested` inside a folded group's popover: menus there show only their
/// face (popovers don't nest).
struct Env<V> {
    state: fn(&mut V) -> &mut RibbonState,
    open: Option<&'static str>,
    nested: bool,
}

impl<V> Clone for Env<V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<V> Copy for Env<V> {}

fn ctl<V: Render + 'static>(c: &Ctl<V>, fit: Fit, env: Env<V>, view: &V, window: &mut Window, cx: &mut Context<V>) -> AnyElement {
    match c {
        Ctl::Menu { cmd, items, big } => menu_el(cmd, items, if *big && fit == Fit::Full { Kind::Big } else { Kind::Icon }, env, view, window, cx),
        Ctl::Combo { id, width, value, items } => combo_el(id, *width, value(view), items, env, view, window, cx),
        Ctl::Big(x) if fit == Fit::Full => cmd_el(x, Kind::Big, view, cx),
        Ctl::Big(x) | Ctl::Small(x) if fit != Fit::Compact => cmd_el(x, Kind::Small, view, cx),
        Ctl::Big(x) | Ctl::Small(x) | Ctl::Icon(x) => cmd_el(x, Kind::Icon, view, cx),
        // A small menu stacked in a column shows its label, like the rows beside it.
        Ctl::Col(v) => div().flex().flex_col().justify_center().gap(px(1.)).children(v.iter().map(|c| match c {
            Ctl::Menu { cmd, items, big: false } if fit != Fit::Compact => menu_el(cmd, items, Kind::Small, env, view, window, cx),
            c => ctl(c, fit, env, view, window, cx),
        }).collect::<Vec<_>>()).into_any_element(),
        Ctl::Row(v) => div().flex().items_center().gap(px(2.)).children(v.iter().map(|c| ctl(c, fit, env, view, window, cx)).collect::<Vec<_>>()).into_any_element(),
        Ctl::Custom { render, .. } => render(view, window, cx),
    }
}

#[derive(PartialEq)]
enum Kind {
    Big,
    Small,
    Icon,
}

fn cmd_el<V: Render + 'static>(x: &Cmd<V>, kind: Kind, view: &V, cx: &mut Context<V>) -> AnyElement {
    let on = x.on.as_ref().is_some_and(|f| f(view));
    let enabled = command_enabled(&x.enabled, view);
    let run = x.run.clone();
    let label = x.label();
    let el = match kind {
        Kind::Big => big_button(SharedString::from(x.id), x.icon, label, false, on, false, enabled),
        _ => div()
            .id(SharedString::from(x.id))
            .h(px(26.))
            .px(px(if kind == Kind::Icon { 4. } else { 6. }))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(4.))
            .when(on, |d| d.bg(fluent::checked()))
            .child(fluent::icon(x.icon, 18., if enabled { fluent::text() } else { fluent::text_disabled() }))
            .when(kind == Kind::Small, |d| d.child(div().text_size(px(12.)).whitespace_nowrap().text_color(if enabled { fluent::text() } else { fluent::text_disabled() }).child(crate::ui::ui_text(label)))),
    };
    let el = el.debug_selector(|| x.id.to_string());
    let tip = match kind {
        Kind::Icon => label,
        _ => "",
    };
    el.when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(fluent::hover())).active(|d| d.bg(fluent::pressed())).on_click(cx.listener(move |v, ev: &ClickEvent, w, cx| (run)(v, ev.click_count(), w, cx))))
        .when(!tip.is_empty() || x.keys.is_some(), |d| d.tip(if tip.is_empty() { label } else { tip }, x.keys))
        .into_any_element()
}

fn big_button(id: SharedString, icon: &'static str, label: &'static str, caret: bool, on: bool, compact: bool, enabled: bool) -> Stateful<Div> {
    let ink = if enabled { fluent::text() } else { fluent::text_disabled() };
    if compact {
        return div()
            .id(id)
            .h(px(28.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|d| d.bg(fluent::hover()))
            .child(fluent::icon(icon, 18., fluent::text()))
            .child(div().text_size(px(12.)).child(crate::ui::ui_text(label)))
            .child(fluent::icon("chevron_down", 12., fluent::text_secondary()));
    }
    div()
        .id(id)
        .h(px(70.))
        .min_w(px(48.))
        .px(px(4.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .rounded(px(4.))
        .when(on, |d| d.bg(fluent::checked()))
        .child(fluent::icon(icon, 28., ink))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .text_size(px(12.))
                .line_height(px(15.))
                .text_color(ink)
                .child(crate::ui::ui_text(label))
                .when(caret, |d| d.child(fluent::icon("chevron_down", 10., fluent::text_secondary()))),
        )
}

/// The dropdown under a menu or combo: a window-wide backdrop that closes
/// it on any click outside, then the panel itself.
fn dropdown<V: Render + 'static>(items: &Items<V>, min_w: f32, env: Env<V>, enabled: Option<Check<V>>, view: &V, window: &mut Window, cx: &mut Context<V>) -> AnyElement {
    let items = items(view);
    let state = env.state;
    let owner=cx.entity_id();
    let vp = window.viewport_size();
    let close = move |v: &mut V, cx: &mut Context<V>| {
        state(v).open_menu = None;
        cx.notify();
    };
    let backdrop = deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(
        div().id("rb-backdrop").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left, cx.listener(move |v, _, w, cx| {
            close(v,cx);
            crate::office::restore_editor_focus_if_orphaned(w,owner,cx);
        })),
    ))
    .with_priority(1);
    let swatches: Vec<AnyElement> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let c = it.swatch?;
            let run = it.run.clone();
            let enabled = enabled.clone();
            Some(
                div()
                    .id(("rb-sw", i))
                    .size(px(18.))
                    .m(px(1.))
                    .bg(rgb(c))
                    .border_1()
                    .border_color(if c == 0xFFFFFF { fluent::stroke() } else { rgb(c).into() })
                    .cursor_pointer()
                    .hover(|d| d.border_color(fluent::text()))
                    .on_click(cx.listener(move |v, _, w, cx| {
                        close(v, cx);
                        if command_enabled(&enabled, v) { run(v, 1, w, cx); }
                        crate::office::restore_editor_focus_if_orphaned(w,owner,cx);
                    }))
                    .into_any_element(),
            )
        })
        .collect();
    let rows: Vec<AnyElement> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.swatch.is_none())
        .map(|(i, it)| {
            let run = it.run.clone();
            let enabled = enabled.clone();
            div()
                .id(("rb-it", i))
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|d| d.bg(fluent::hover()))
                .when_some(it.icon, |d, ic| d.child(fluent::icon(ic, 16., fluent::text())))
                .child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).when_some(it.font, |d, f| d.font_family(f)).child(it.label.clone()))
                .on_click(cx.listener(move |v, _, w, cx| {
                    close(v, cx);
                    if command_enabled(&enabled, v) { run(v, 1, w, cx); }
                    crate::office::restore_editor_focus_if_orphaned(w,owner,cx);
                }))
                .into_any_element()
        })
        .collect();
    let panel = deferred(anchored().snap_to_window_with_margin(px(8.)).child(
        div()
            .id("rb-dropdown")
            .occlude()
            .mt(px(2.))
            .p(px(4.))
            .min_w(px(min_w))
            .max_h(px(360.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .bg(fluent::surface())
            .rounded(px(6.))
            .border_1()
            .border_color(fluent::stroke())
            .shadow_lg()
            .children(rows)
            .when(!swatches.is_empty(), |d| d.child(div().w(px(204.)).p(px(2.)).flex().flex_wrap().children(swatches))),
    ))
    .with_priority(2);
    div().child(backdrop).child(panel).into_any_element()
}

fn caret<V: Render + 'static>(id: &'static str, h: f32, env: Env<V>, enabled: bool, gate: Option<Check<V>>, cx: &mut Context<V>) -> Stateful<Div> {
    let state = env.state;
    let d = div()
        .id(SharedString::from(format!("{id}-caret")))
        .h(px(h))
        .w(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .child(fluent::icon("chevron_down", 10., if enabled { fluent::text_secondary() } else { fluent::text_disabled() }));
    if enabled {
        d.cursor_pointer()
            .hover(|d| d.bg(fluent::hover()))
            .on_click(cx.listener(move |v, _, _, cx| {
                if command_enabled(&gate, v) {
                    state(v).open_menu = Some(id);
                    cx.notify();
                }
            }))
    } else { d }
}

fn menu_el<V: Render + 'static>(cmd: &Cmd<V>, items: &Items<V>, kind: Kind, env: Env<V>, view: &V, window: &mut Window, cx: &mut Context<V>) -> AnyElement {
    let big = kind == Kind::Big;
    let face = cmd_el(cmd, kind, view, cx);
    let open = menu_open(cmd, env.open, view);
    let mut d = div().relative().flex().items_center().child(face);
    if !env.nested {
        d = d.child(caret(cmd.id, if big { 70. } else { 26. }, env, command_enabled(&cmd.enabled, view), cmd.enabled.clone(), cx));
    }
    if open {
        d = d.child(div().absolute().left_0().top(relative(1.)).child(dropdown(items, 120., env, cmd.enabled.clone(), view, window, cx)));
    }
    d.into_any_element()
}

fn combo_el<V: Render + 'static>(id: &'static str, width: f32, value: String, items: &Items<V>, env: Env<V>, view: &V, window: &mut Window, cx: &mut Context<V>) -> AnyElement {
    let state = env.state;
    let open = env.open == Some(id);
    div()
        .child(
            div()
                .id(id)
                .w(px(width))
                .h(px(26.))
                .pl(px(6.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(if open { fluent::text_secondary() } else { fluent::stroke() })
                .bg(fluent::surface())
                .cursor_pointer()
                .hover(|d| d.border_color(fluent::text_secondary()))
                .child(div().flex_1().overflow_hidden().whitespace_nowrap().text_size(px(12.)).text_color(fluent::text()).child(value))
                .child(div().w(px(16.)).flex().justify_center().child(fluent::icon("chevron_down", 10., fluent::text_secondary())))
                .when(!env.nested, |d| {
                    d.on_click(cx.listener(move |v, _, _, cx| {
                        state(v).open_menu = Some(id);
                        cx.notify();
                    }))
                }),
        )
        .when(open, |d| d.child(dropdown(items, width, env, None, view, window, cx)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Cmd, command_enabled, menu_open};

    #[test]
    fn split_menu_gate_blocks_open_and_dispatch_when_disabled() {
        let cmd = Cmd::new("menu", "菜单", "Menu", "play", |_, _, _| {}).enabled(|v: &bool| *v);
        let open = Some("menu");
        let mut editable = true;
        assert!(menu_open(&cmd, open, &editable));
        assert!(command_enabled(&cmd.enabled, &editable));
        editable = false;
        assert!(!menu_open(&cmd, open, &editable));
        assert!(!command_enabled(&cmd.enabled, &editable));

        let always_enabled = Cmd::new("always", "始终", "Always", "play", |_, _, _| {});
        assert!(menu_open(&always_enabled, Some("always"), &editable));
    }
}
