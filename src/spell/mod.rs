//! 拼写检查 shared by 文字 / 表格 / 演示: the app's [`Speller`] (the
//! `pureoffice_spell` engine, macOS's NSSpellChecker behind it), red
//! squiggles under misspelled words ([`squiggles`], [`paint`], [`layer`],
//! [`layout_squiggles`]), the right-click suggestions ([`SpellMenu`]) and the
//! 审阅 › 拼写检查 dialog ([`SpellSource`], [`open_dialog`]). docs/spell.md
//! says what a component wires up.

mod dialog;
#[cfg(target_os = "macos")]
mod macos;
mod menu;

pub use {dialog::{SpellDialog, SpellSource, open_dialog, ribbon_group}, menu::{MenuChoice, SpellMenu}};
pub use pureoffice_spell::Speller;

use crate::theme::Theme;
use gpui::*;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// The app's speller. The user dictionary is `spell/user.dic` in the app
/// data directory; on macOS NSSpellChecker answers first (never its
/// learned-words list, which other apps share). Tests use the built-in list
/// and a dictionary in memory (`cargo test` may run without `PURE_OFFICE_HOME`).
pub fn speller() -> &'static Speller {
    static SPELLER: OnceLock<Speller> = OnceLock::new();
    SPELLER.get_or_init(|| Speller::new(backend(), user_dict()))
}

#[cfg(not(test))]
fn user_dict() -> pureoffice_spell::UserDict {
    let path = crate::office::app_dir().join("spell").join("user.dic");
    pureoffice_spell::UserDict::open(&path).unwrap_or_else(|e| {
        log::warn!("spell: cannot read {}: {e}", path.display());
        pureoffice_spell::UserDict::memory()
    })
}

#[cfg(test)]
fn user_dict() -> pureoffice_spell::UserDict { pureoffice_spell::UserDict::memory() }

fn backend() -> Option<Box<dyn pureoffice_spell::Backend>> {
    #[cfg(all(target_os = "macos", not(test)))]
    return Some(Box::new(macos::System::default()));
    #[cfg(any(not(target_os = "macos"), test))]
    None
}

/// 输入时检查拼写 (设置 › 通用, 审阅 › 校对). Off: no squiggles and no
/// suggestions on right-click; the 拼写检查 dialog still works.
pub fn enabled() -> bool { crate::settings::spell_check() }

/// Turn 输入时检查拼写 on or off, save it, and redraw every window.
pub fn set_enabled(on: bool, cx: &mut App) {
    if enabled() == on { return }
    if let Err(e) = crate::settings::set_spell_check(on) { log::warn!("spell: cannot save the setting: {e:#}") }
    cx.refresh_windows();
}

/// Misspelled byte ranges of one run of text (a paragraph, a cell), for
/// drawing; empty while checking is off. Cached by text, so render can call
/// it every frame; the cache empties when the speller's verdicts change.
pub fn misspelled(text: &str) -> Arc<[Range<usize>]> {
    static EMPTY: LazyLock<Arc<[Range<usize>]>> = LazyLock::new(|| Arc::from([]));
    static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
    if !enabled() || text.is_empty() { return EMPTY.clone() }
    let s = speller();
    let generation = s.generation();
    let mut cache = CACHE.lock().unwrap();
    if cache.generation != generation { *cache = Cache { generation, ..Default::default() } }
    if let Some(r) = cache.map.get(text) { return r.clone() }
    let ranges: Arc<[Range<usize>]> = s.misspelled(text).into();
    if cache.map.len() >= CACHE_ENTRIES || cache.bytes + text.len() > CACHE_BYTES { cache.map.clear(); cache.bytes = 0 }
    cache.bytes += text.len();
    cache.map.insert(text.to_string(), ranges.clone());
    ranges
}

const CACHE_ENTRIES: usize = 8192;
const CACHE_BYTES: usize = 8 << 20;

#[derive(Default)]
struct Cache { generation: u64, bytes: usize, map: HashMap<String, Arc<[Range<usize>]>> }

/// `ranges` without the word the caret is in or just after: the word being
/// typed is not flagged until the caret leaves it.
pub fn without_caret(ranges: &[Range<usize>], caret: Option<usize>) -> Vec<Range<usize>> {
    ranges.iter().filter(|r| caret.is_none_or(|c| c < r.start || c > r.end)).cloned().collect()
}

/// The squiggle colour.
pub fn color() -> Hsla { Theme::danger() }

/// One squiggle: `x`..`x + width` under the baseline `baseline`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Squiggle { pub x: Pixels, pub width: Pixels, pub baseline: Pixels }

/// Squiggles for misspelled `ranges` on one laid-out line holding bytes
/// `line` of the same text. `x_for(byte)` is the x of a byte offset in that
/// text (`ShapedLine::x_for_index`, or a laid-out line's caret x);
/// `baseline` is the line's baseline. Both in the caller's coordinates
/// (window coordinates for [`paint`]). Ranges are clipped to the line, so a
/// wrapped paragraph passes the same ranges to each of its lines.
pub fn squiggles(ranges: &[Range<usize>], line: Range<usize>, baseline: Pixels, x_for: impl Fn(usize) -> Pixels) -> Vec<Squiggle> {
    let mut out = vec![];
    for r in ranges {
        let (a, b) = (r.start.max(line.start), r.end.min(line.end));
        if a >= b { continue }
        let (xa, xb) = (x_for(a), x_for(b));
        let width = (xb - xa).abs();
        if width > px(0.) { out.push(Squiggle { x: xa.min(xb), width, baseline }) }
    }
    out
}

/// Squiggles over text laid out by the editor's rich text element (a
/// `TextField`, the note editor): `ranges` clipped to each wrapped row.
pub fn layout_squiggles(layout: &crate::editor::text::TextLayout, ranges: &[Range<usize>]) -> Vec<Squiggle> {
    if ranges.is_empty() { return vec![] }
    let mut out = vec![];
    for r in &layout.rows {
        let Some((start, line)) = layout.lines.get(r.hard) else { continue };
        let l = &line.unwrapped_layout;
        // GPUI centres the glyphs' ascent + descent in the line height.
        let baseline = layout.bounds.top() + r.y + r.base_dy + (layout.line_height - l.ascent - l.descent) / 2. + l.ascent;
        out.extend(squiggles(ranges, r.range.clone(), baseline, |i| layout.bounds.left() + l.x_for_index(i.saturating_sub(*start)) - r.x0 + r.align_dx));
    }
    out
}

/// Paint `squiggles` (window coordinates): GPUI's wavy underline, as thick
/// as one pixel per zoom step, just under the baseline.
pub fn paint(window: &mut Window, squiggles: &[Squiggle], zoom: f32) {
    #[cfg(test)]
    PAINTED.with(|p| p.borrow_mut().extend_from_slice(squiggles));
    let thickness = px(zoom.clamp(1., 3.));
    let style = UnderlineStyle { thickness, color: Some(color()), wavy: true };
    for s in squiggles {
        window.paint_underline(point(s.x, s.baseline + thickness), s.width, &style);
    }
}

/// An element painting squiggles over text whose geometry is known only
/// after layout: place it `.absolute().inset_0()` over the text; `lines`
/// gets the element's bounds and returns window-coordinate squiggles.
pub fn layer(zoom: f32, lines: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> Vec<Squiggle> + 'static) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, cx| { let s = lines(bounds, window, cx); paint(window, &s, zoom) }).absolute().inset_0()
}


#[cfg(test)]
thread_local! { static PAINTED: std::cell::RefCell<Vec<Squiggle>> = const { std::cell::RefCell::new(Vec::new()) }; }

/// The squiggles [`paint`] drew on this thread since the last call: what a
/// component test checks after drawing a frame.
#[cfg(test)]
pub(crate) fn take_painted() -> Vec<Squiggle> { PAINTED.with(|p| std::mem::take(&mut *p.borrow_mut())) }

/// Spell tests share the app's speller and the 输入时检查拼写 switch: one at a time.
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A made-up word no other test run uses (letters only, so it is checked).
#[cfg(test)]
pub(crate) fn unique_word(prefix: &str) -> String {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() ^ std::process::id() as u128;
    let tail: String = format!("{stamp}").bytes().rev().take(9).map(|b| (b'a' + (b - b'0')) as char).collect();
    format!("{prefix}{tail}")
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)] // ranges compared as lists of ranges
mod tests {
    use super::*;
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;

    #[test]
    fn squiggles_clip_to_the_line() {
        let x = |i: usize| px(i as f32 * 10.);
        let s = squiggles(&[2..5, 8..14, 20..22], 0..10, px(30.), x);
        assert_eq!(s, [Squiggle { x: px(20.), width: px(30.), baseline: px(30.) }, Squiggle { x: px(80.), width: px(20.), baseline: px(30.) }]);
        let next = squiggles(&[8..14], 10..20, px(50.), |i| px((i - 10) as f32 * 10.));
        assert_eq!(next, [Squiggle { x: px(0.), width: px(40.), baseline: px(50.) }]);
        // Right-to-left x still gives a positive width.
        assert_eq!(squiggles(&[0..2], 0..2, px(0.), |i| px(100. - i as f32 * 10.))[0].x, px(80.));
        assert!(squiggles(&[3..3], 0..9, px(0.), x).is_empty());
    }

    #[test]
    fn caret_word_left_alone() {
        assert_eq!(without_caret(&[0..3, 5..9], Some(9)), [0..3]);
        assert_eq!(without_caret(&[0..3, 5..9], Some(4)), [0..3, 5..9]);
        assert_eq!(without_caret(&[0..3, 5..9], None), [0..3, 5..9]);
    }

    #[test]
    fn preferences_from_before_keep_checking_on() {
        let p: crate::settings::Preferences = serde_json::from_str(r#"{"english":true}"#).unwrap();
        assert!(p.spell_check && crate::settings::Preferences::default().spell_check);
    }

    #[test]
    fn cached_ranges_follow_the_speller() {
        let _lock = test_lock();
        let odd = unique_word("chekc");
        let text = format!("Spelling {odd} in teh cache");
        let text = text.as_str();
        let generation = speller().generation();
        let first = misspelled(text);
        assert_eq!(first.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), [odd.as_str(), "teh"]);
        let again = misspelled(text);
        // Other tests share the speller: only a quiet one proves the cache hit.
        if speller().generation() == generation { assert!(Arc::ptr_eq(&first, &again), "second call is a cache hit") }
        speller().ignore_all(&odd);
        assert_eq!(misspelled(text).iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), ["teh"]);
        assert!(misspelled("").is_empty());
    }
}
