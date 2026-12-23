//! 插入 › 音频 / 视频, and playing them: a click on a clip in 放映 (or 播放
//! in the Ribbon) plays it. A sound plays through NSSound. A video plays
//! through AVPlayer, which gives its sound; its frames come from an
//! AVPlayerItemVideoOutput and are drawn in the clip's frame with
//! `gpui::surface`. Until then, and anywhere but macOS, a video shows its
//! poster frame, taken from the file with AVFoundation when it is inserted.

use super::SlidesView;
use gpui::*;
use pureoffice_slides::{Direction, Kind, Shape, animation::Frame, media};
use std::sync::atomic::{AtomicU64, Ordering};

fn tr(zh: &'static str, en: &'static str) -> &'static str { crate::settings::tr(zh, en) }

/// Where a video is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Clip { Playing, Paused, #[cfg_attr(not(target_os = "macos"), allow(dead_code))] Ended }
/// What a click in 放映 does to a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Click { Start, Pause, Resume, Restart }

/// A click on a video in state `now` (`None`: not started). A finished video
/// keeps its last frame, as PowerPoint does unless 播放完毕返回开头 is on, so
/// the slide doesn't jump back to the poster; a click plays it again.
pub(super) fn click(now: Option<Clip>) -> Click {
    match now { None => Click::Start, Some(Clip::Playing) => Click::Pause, Some(Clip::Paused) => Click::Resume, Some(Clip::Ended) => Click::Restart }
}

/// Whether a clip of slide `slide` plays on: in 放映 while that slide is
/// shown, in the editor while it is the current slide.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn keeps(slide: usize, show: Option<usize>, current: usize) -> bool { show.unwrap_or(current) == slide }

/// The media cache's name for `bytes` stored as `part`: by content, so a
/// clip played again reuses its file.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn cache_name(bytes: &[u8], part: &str) -> String {
    let ext = part.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty() && e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("bin");
    format!("{:016x}.{}", fingerprint(bytes), ext.to_ascii_lowercase())
}

/// Numbers each clip played, so a stale frame pump stops.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The clip that is playing.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) struct Player {
    pub slide: usize,
    pub shape: u32,
    part: String,
    video: bool,
    state: Clip,
    token: u64,
    #[cfg(target_os = "macos")]
    _sound: Option<native::Sound>,
    #[cfg(target_os = "macos")]
    movie: Option<native::Movie>,
    /// The video's latest frame (420f, as GPUI's surface renderer takes it).
    #[cfg(target_os = "macos")]
    frame: Option<core_video::pixel_buffer::CVPixelBuffer>,
}

impl Player {
    #[cfg(target_os = "macos")]
    fn showing_frames(&self) -> bool { self.frame.is_some() }
    #[cfg(not(target_os = "macos"))]
    fn showing_frames(&self) -> bool { false }
}

impl SlidesView {
    /// 插入音频或视频: the poster (or speaker icon) goes in the middle of the slide.
    pub fn insert_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);if self.editing { return; }
        if self.master_mode { self.note = Some(tr("母版视图暂不支持插入媒体", "Inserting media in master view is not supported yet").into()); cx.notify(); return; }
        let picked = crate::devtools::take_pick();
        let exts = ["mp3", "m4a", "wav", "mp4", "mov", "m4v"].map(SharedString::from).to_vec();
        let rx = picked.is_none().then(|| cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None, extensions: Some(exts) }));
        cx.spawn_in(window, async move |this, cx| {
            let path = match rx {
                Some(rx) => rx.await.ok().and_then(Result::ok).flatten().and_then(|v| v.into_iter().next()),
                None => picked.and_then(|v| v.into_iter().next()),
            };
            let Some(path) = path else { return };
            let Ok(bytes) = std::fs::read(&path) else { return };
            this.update(cx, |v, cx| v.add_media(&path, bytes, cx)).ok();
        }).detach();
    }

    /// Puts the media file `bytes` (read from `path`) on the current slide, one undo step.
    pub(super) fn add_media(&mut self, path: &std::path::Path, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let Some((_, video)) = media::kind_of(&ext) else { self.note = Some(tr("不支持这种媒体格式", "This media format is not supported").into()); cx.notify(); return };
        let poster = if video && !cfg!(test) { native_poster(path) } else { None }.unwrap_or_else(|| media::poster_png(video));
        let (pw, ph) = image::load_from_memory(&poster).map(|i| (i.width().max(1) as i64, i.height().max(1) as i64)).unwrap_or((16, 9));
        let (w, h) = self.pres.size;
        let (fw, fh) = if video { let fw = w / 2; (fw, fw * ph / pw) } else { (457_200, 457_200) };
        self.checkpoint();
        let id = self.pres.next_shape_id(self.current);
        let Some(s) = self.pres.media_shape(self.current, id, bytes, &ext, poster, ((w - fw) / 2, (h - fh) / 2, fw, fh)) else { self.undo.pop(); return };
        self.clear_curve_mode();
        if let Some(list) = self.active_vec_mut() { list.push(s); self.selected = Some(list.len() - 1); }
        self.changed(cx);
    }

    fn selected_media(&self) -> Option<&Shape> { self.selected.and_then(|i| self.active_shape(i)).filter(|s| s.media.is_some()) }
    pub fn has_media_selected(&self) -> bool { self.selected_media().is_some() }
    pub fn media_playing(&self) -> Option<u32> { self.ext.player.as_ref().map(|p| p.shape) }

    /// 播放 / 停止 the selected clip.
    pub fn toggle_selected_media(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.selected_media().cloned() { self.toggle_media(self.current, &s, cx); }
    }

    /// Plays clip `s` of slide `slide`, or stops it if it plays.
    pub(super) fn toggle_media(&mut self, slide: usize, s: &Shape, cx: &mut Context<Self>) {
        if self.ext.player.as_ref().is_some_and(|p| p.shape == s.id && p.slide == slide) { self.stop_media(cx); } else { self.play_media(slide, s, cx); }
    }

    /// A click on clip `s` in 放映: a sound plays or stops; a video plays,
    /// pauses and goes on (see [`click`]).
    pub(super) fn click_media(&mut self, slide: usize, s: &Shape, cx: &mut Context<Self>) {
        if !s.media.as_ref().is_some_and(|m| m.video) { self.toggle_media(slide, s, cx); return; }
        let Some(p) = self.ext.player.as_mut().filter(|p| p.shape == s.id && p.slide == slide) else { self.play_media(slide, s, cx); return };
        let step = click(Some(p.state));
        p.state = if step == Click::Pause { Clip::Paused } else { Clip::Playing };
        #[cfg(target_os = "macos")]
        if let Some(m) = &p.movie { match step { Click::Pause => m.pause(), Click::Resume => m.play(), _ => m.restart() } }
        cx.notify();
    }

    fn play_media(&mut self, slide: usize, s: &Shape, cx: &mut Context<Self>) {
        let Some(m) = &s.media else { return };
        self.stop_media(cx);
        let Some(bytes) = self.pres.media(&m.part).map(<[u8]>::to_vec) else { return };
        let (part, video, token) = (m.part.clone(), m.video, NEXT.fetch_add(1, Ordering::Relaxed));
        self.ext.player = Some(Player { slide, shape: s.id, part: part.clone(), video, state: Clip::Playing, token, #[cfg(target_os = "macos")] _sound: None, #[cfg(target_os = "macos")] movie: None, #[cfg(target_os = "macos")] frame: None });
        cx.notify();
        if cfg!(test) { return; }
        #[cfg(target_os = "macos")]
        if video {
            // Hashing and writing a long clip happen off the main thread; then
            // a pump moves its frames in until the clip stops.
            let file = cx.background_executor().spawn(async move { cache_file(&bytes, &part) });
            cx.spawn(async move |this, cx| {
                let file = file.await;
                if !this.update(cx, |v, cx| v.attach_movie(token, file, cx)).unwrap_or(false) { return; }
                while this.update(cx, |v, cx| v.media_tick(token, cx)).unwrap_or(false) { cx.background_executor().timer(std::time::Duration::from_millis(15)).await; }
            }).detach();
        } else {
            match cache_file(&bytes, &part).and_then(|f| native::Sound::play(&f)) {
                Some(snd) => if let Some(p) = &mut self.ext.player { p._sound = Some(snd); },
                None => self.media_failed(cx),
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (bytes, part, video);
    }

    pub(super) fn stop_media(&mut self, cx: &mut Context<Self>) { if self.ext.player.take().is_some() { cx.notify(); } }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn media_failed(&mut self, cx: &mut Context<Self>) {
        self.ext.player = None;self.note = Some(tr("无法播放这段媒体", "This clip can't be played").into());cx.notify();
    }

    /// Opens the written clip for player `token`, playing unless paused meanwhile.
    #[cfg(target_os = "macos")]
    fn attach_movie(&mut self, token: u64, file: Option<std::path::PathBuf>, cx: &mut Context<Self>) -> bool {
        if !self.ext.player.as_ref().is_some_and(|p| p.token == token) { return false; }
        let Some(movie) = file.as_deref().and_then(native::Movie::open) else { self.media_failed(cx); return false };
        let Some(p) = self.ext.player.as_mut() else { return false };
        if p.state == Clip::Playing { movie.play(); }
        p.movie = Some(movie);true
    }

    /// One pump step of player `token`: takes a new frame, notes the end, and
    /// stops the clip once its slide is left or the clip is gone. False ends the pump.
    #[cfg(target_os = "macos")]
    fn media_tick(&mut self, token: u64, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.ext.player.as_mut().filter(|p| p.token == token) else { return false };
        if !keeps(p.slide, self.show, self.current) || !self.pres.slides.get(p.slide).is_some_and(|sl| has_clip(&sl.shapes, p.shape)) { self.stop_media(cx); return false; }
        let Some(m) = &p.movie else { return true };
        if let Some(f) = m.frame() { p.frame = Some(f); cx.notify(); }
        if p.state == Clip::Playing && m.ended() { p.state = Clip::Ended; cx.notify(); }
        if m.failed() { self.media_failed(cx); return false; }
        true
    }

    /// The topmost shape under `pos` while 放映 slide `i` fills `vp`.
    pub(super) fn show_shape_at(&self, i: usize, pos: Point<Pixels>, vp: Size<Pixels>) -> Option<Shape> {
        self.show_hits(i, pos, vp, |s| s.action.is_some()).first().map(|s| (*s).clone())
    }

    /// What shows under `pos` while 放映 slide `i` fills `vp`, topmost first,
    /// animations as they stand now. Groups give their members, except those
    /// `whole` takes as one object.
    pub(super) fn show_hits(&self, i: usize, pos: Point<Pixels>, vp: Size<Pixels>, whole: fn(&Shape) -> bool) -> Vec<&Shape> {
        let (sw, sh) = (self.pres.size.0 as f32, self.pres.size.1 as f32);
        let k = (f32::from(vp.width) / sw).min(f32::from(vp.height) / sh);if !(k.is_finite() && k > 0.) { return vec![]; }
        let x = (f32::from(pos.x) - (f32::from(vp.width) - sw * k) / 2.) / k;let y = (f32::from(pos.y) - (f32::from(vp.height) - sh * k) / 2.) / k;
        let Some(slide) = self.pres.slides.get(i) else { return vec![] };
        let (build, time) = (self.animation.build, self.build_elapsed());
        let mut out = vec![];
        hits(&slide.shapes, (x, y), (sw, sh), &|id| slide.animations.frame(id, build, time), whole, &mut out);
        out
    }

    /// The playing video's latest frame over clip `s`: at `at` (x, y, w, h
    /// px, where a cropped poster's picture sits) or filling the clip.
    #[cfg(target_os = "macos")]
    pub(super) fn media_frame(&self, s: &Shape, at: Option<[f32; 4]>) -> Option<AnyElement> {
        let p = self.ext.player.as_ref().filter(|p| p.video && p.shape == s.id && s.media.as_ref().is_some_and(|m| m.part == p.part))?;
        let f = gpui::surface(p.frame.clone()?).object_fit(ObjectFit::Fill).absolute();
        Some(match at { Some([x, y, w, h]) => f.left(px(x)).top(px(y)).w(px(w)).h(px(h)), None => f.left_0().top_0().size_full() }.into_any_element())
    }
    #[cfg(not(target_os = "macos"))]
    pub(super) fn media_frame(&self, _: &Shape, _: Option<[f32; 4]>) -> Option<AnyElement> { None }

    /// A media badge over a clip on the canvas or in the show; none while a
    /// video's frames show.
    pub(super) fn media_badge(&self, s: &Shape, scale: f32) -> Option<AnyElement> {
        s.media.as_ref()?;
        let p = self.ext.player.as_ref().filter(|p| p.shape == s.id);
        if p.is_some_and(|p| p.state == Clip::Playing && p.showing_frames()) { return None; }
        let playing = p.is_some_and(|p| p.state == Clip::Playing);
        let size = (s.w.min(s.h) as f32 * scale * 0.3).clamp(12., 28.);
        Some(div().absolute().left(px(4.)).bottom(px(4.)).size(px(size)).rounded(px(size / 2.)).bg(gpui::black().opacity(0.55))
            .flex().items_center().justify_center().child(crate::fluent::icon(if playing { "subtract" } else { "play" }, size * 0.6, gpui::white())).into_any_element())
    }
}

/// The shapes drawn at `p` (EMU), topmost first: `draw::shape`'s placing of
/// each animation frame, undone.
fn hits<'a>(shapes: &'a [Shape], p: (f32, f32), slide: (f32, f32), frame: &dyn Fn(u32) -> Frame, whole: fn(&Shape) -> bool, out: &mut Vec<&'a Shape>) {
    let within = |(x, y): (f32, f32), (l, t, w, h): (f32, f32, f32, f32)| x >= l && x <= l + w && y >= t && y <= t + h;
    for s in shapes.iter().rev().filter(|s| !s.hidden) {
        let f = frame(s.id);
        if !f.visible || f.opacity <= 0. || f.clip <= 0. || f.scale <= 0. { continue; }
        let (l, t, w, h) = (s.x as f32, s.y as f32, s.w as f32, s.h as f32);
        // 擦除 has uncovered only part of the box.
        let open = match f.direction { Direction::Left => (l, t, w * f.clip, h), Direction::Right => (l + w * (1. - f.clip), t, w * f.clip, h), Direction::Up => (l, t, w, h * f.clip), Direction::Down => (l, t + h * (1. - f.clip), w, h * f.clip) };
        if f.clip < 1. && !within(p, open) { continue; }
        let (cx, cy) = (l + w / 2., t + h / 2.);
        let q = ((p.0 - f.dx * (slide.0 + w) - f.mx * slide.0 - cx * (1. - f.scale)) / f.scale, (p.1 - f.dy * (slide.1 + h) - f.my * slide.1 - cy * (1. - f.scale)) / f.scale);
        if s.kind == Kind::Group && !whole(s) { hits(&s.children, q, slide, frame, whole, out); continue; }
        // Only plain shapes are drawn turned.
        let (sin, cos) = if s.kind == Kind::Shape { (s.rot + f.rot).to_radians().sin_cos() } else { (0., 1.) };
        let (dx, dy) = (q.0 - cx, q.1 - cy);
        if within((cx + dx * cos + dy * sin, cy - dx * sin + dy * cos), (l, t, w, h)) { out.push(s); }
    }
}

/// Whether `shapes` (or a group in them) still hold shape `id`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn has_clip(shapes: &[Shape], id: u32) -> bool { shapes.iter().any(|s| s.id == id || has_clip(&s.children, id)) }

fn fingerprint(b: &[u8]) -> u64 { b.iter().fold(0xcbf29ce484222325u64, |h, x| (h ^ *x as u64).wrapping_mul(0x100000001b3)) ^ b.len() as u64 }

/// Writes media `bytes` into `media-cache` of the app's data folder (never
/// next to the user's documents) and returns the file. A file in use is
/// touched; ones untouched for a week go, and are written again when played.
#[cfg(target_os = "macos")]
fn cache_file(bytes: &[u8], part: &str) -> Option<std::path::PathBuf> {
    let dir = crate::office::app_dir().join("media-cache");std::fs::create_dir_all(&dir).ok()?;
    let name = cache_name(bytes, part);let file = dir.join(&name);
    if std::fs::File::options().append(true).open(&file).and_then(|f| f.set_modified(std::time::SystemTime::now())).is_ok() { return Some(file); }
    let week = std::time::Duration::from_secs(7 * 86_400);
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > week) { let _ = std::fs::remove_file(e.path()); }
    }
    let tmp = dir.join(format!(".{name}.{}.tmp", NEXT.fetch_add(1, Ordering::Relaxed)));
    if std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &file)).is_err() { let _ = std::fs::remove_file(&tmp); return None; }
    Some(file)
}

#[cfg(target_os = "macos")]
fn native_poster(path: &std::path::Path) -> Option<Vec<u8>> { native::poster(path) }
#[cfg(not(target_os = "macos"))]
fn native_poster(_: &std::path::Path) -> Option<Vec<u8>> { None }

#[cfg(target_os = "macos")]
mod native {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::{boolean::CFBoolean, dictionary::CFDictionary, number::CFNumber, string::CFString};
    use core_video::pixel_buffer::{CVPixelBuffer, CVPixelBufferKeys, CVPixelBufferRef, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange};
    use core_video::pixel_buffer_io_surface::CVPixelBufferGetIOSurface;
    use objc::runtime::{BOOL, NO, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::{CString, c_void};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" { static AVMediaTypeVideo: *mut Object; }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" { fn CGImageRelease(image: *mut c_void); }
    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" { fn CMTimeGetSeconds(time: CMTime) -> f64; }
    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" { fn CACurrentMediaTime() -> f64; }

    unsafe fn ns_string(s: &str) -> Option<*mut Object> {
        let c = CString::new(s).ok()?;
        let o: *mut Object = unsafe { msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()] };
        (!o.is_null()).then_some(o)
    }

    /// An NSSound playing a file; stops when dropped.
    pub struct Sound(*mut Object);
    impl Sound {
        pub fn play(path: &std::path::Path) -> Option<Sound> {
            unsafe {
                let s = ns_string(path.to_str()?)?;
                let snd: *mut Object = msg_send![class!(NSSound), alloc];
                let snd: *mut Object = msg_send![snd, initWithContentsOfFile: s byReference: YES];
                if snd.is_null() { return None; }
                let ok: BOOL = msg_send![snd, play];
                if ok == NO { let _: () = msg_send![snd, release]; return None; }
                Some(Sound(snd))
            }
        }
    }
    impl Drop for Sound {
        fn drop(&mut self) { unsafe { let _: BOOL = msg_send![self.0, stop]; let _: () = msg_send![self.0, release]; } }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CMTime { value: i64, timescale: i32, flags: u32, epoch: i64 }
    const ZERO: CMTime = CMTime { value: 0, timescale: 1, flags: 1, epoch: 0 };
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq)]
    struct CGAffineTransform { a: f64, b: f64, c: f64, d: f64, tx: f64, ty: f64 }

    /// An AVPlayer on a file whose frames are read through an
    /// AVPlayerItemVideoOutput; the player plays the sound itself. Stops and
    /// lets go of the file when dropped.
    pub struct Movie { player: *mut Object, item: *mut Object, output: *mut Object }
    impl Movie {
        pub fn open(path: &std::path::Path) -> Option<Movie> {
            unsafe {
                let s = ns_string(path.to_str()?)?;
                let url: *mut Object = msg_send![class!(NSURL), fileURLWithPath: s];
                let asset: *mut Object = msg_send![class!(AVURLAsset), URLAssetWithURL: url options: std::ptr::null_mut::<Object>()];
                if asset.is_null() { return None; }
                let item: *mut Object = msg_send![class!(AVPlayerItem), playerItemWithAsset: asset];
                if item.is_null() { return None; }
                upright(item, asset);
                // GPUI's surface renderer takes biplanar full-range 4:2:0 buffers backed by an IOSurface.
                let empty: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[]);
                let attrs = CFDictionary::from_CFType_pairs(&[
                    (CFString::from(CVPixelBufferKeys::PixelFormatType), CFNumber::from(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange as i32).as_CFType()),
                    (CFString::from(CVPixelBufferKeys::MetalCompatibility), CFBoolean::true_value().as_CFType()),
                    (CFString::from(CVPixelBufferKeys::IOSurfaceProperties), empty.as_CFType()),
                ]);
                let output: *mut Object = msg_send![class!(AVPlayerItemVideoOutput), alloc];
                let output: *mut Object = msg_send![output, initWithPixelBufferAttributes: attrs.as_concrete_TypeRef() as *mut Object];
                if output.is_null() { return None; }
                let _: () = msg_send![item, addOutput: output];
                let player: *mut Object = msg_send![class!(AVPlayer), alloc];
                let player: *mut Object = msg_send![player, initWithPlayerItem: item];
                if player.is_null() { let _: () = msg_send![output, release]; return None; }
                let _: *mut Object = msg_send![item, retain];
                Some(Movie { player, item, output })
            }
        }
        pub fn play(&self) { unsafe { let _: () = msg_send![self.player, play]; } }
        pub fn pause(&self) { unsafe { let _: () = msg_send![self.player, pause]; } }
        pub fn restart(&self) { unsafe { let _: () = msg_send![self.player, seekToTime: ZERO]; let _: () = msg_send![self.player, play]; } }
        /// The frame for now, if it changed since the last one taken.
        pub fn frame(&self) -> Option<CVPixelBuffer> {
            unsafe {
                let t: CMTime = msg_send![self.output, itemTimeForHostTime: CACurrentMediaTime()];
                let fresh: BOOL = msg_send![self.output, hasNewPixelBufferForItemTime: t];
                if fresh == NO { return None; }
                let pb: CVPixelBufferRef = msg_send![self.output, copyPixelBufferForItemTime: t itemTimeForDisplay: std::ptr::null_mut::<CMTime>()];
                if pb.is_null() { return None; }
                let pb = CVPixelBuffer::wrap_under_create_rule(pb);
                // The renderer asserts the format; anything else is skipped.
                (pb.get_pixel_format() == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange && pb.get_plane_count() == 2 && !CVPixelBufferGetIOSurface(pb.as_concrete_TypeRef()).is_null()).then_some(pb)
            }
        }
        /// Played to its end (the player pauses there).
        pub fn ended(&self) -> bool {
            unsafe {
                let rate: f32 = msg_send![self.player, rate];
                let (now, end): (CMTime, CMTime) = (msg_send![self.item, currentTime], msg_send![self.item, duration]);
                let (now, end) = (CMTimeGetSeconds(now), CMTimeGetSeconds(end));
                rate == 0. && end.is_finite() && end > 0. && now >= end - 0.05
            }
        }
        /// AVPlayerItemStatusFailed: the file can't be played.
        pub fn failed(&self) -> bool { unsafe { let status: isize = msg_send![self.item, status]; status == 2 } }
    }
    impl Drop for Movie {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![self.player, pause];
                let _: () = msg_send![self.item, removeOutput: self.output];
                let _: () = msg_send![self.player, replaceCurrentItemWithPlayerItem: std::ptr::null_mut::<Object>()];
                for o in [self.output, self.item, self.player] { let _: () = msg_send![o, release]; }
            }
        }
    }

    /// A phone video keeps its turn in the track's preferred transform, which
    /// the video output leaves out; a composition built from the asset turns it.
    unsafe fn upright(item: *mut Object, asset: *mut Object) {
        unsafe {
            let tracks: *mut Object = msg_send![asset, tracksWithMediaType: AVMediaTypeVideo];
            let track: *mut Object = if tracks.is_null() { tracks } else { msg_send![tracks, firstObject] };
            if track.is_null() { return; }
            let t: CGAffineTransform = msg_send![track, preferredTransform];
            if t == (CGAffineTransform { a: 1., b: 0., c: 0., d: 1., tx: 0., ty: 0. }) { return; }
            let comp: *mut Object = msg_send![class!(AVVideoComposition), videoCompositionWithPropertiesOfAsset: asset];
            if !comp.is_null() { let _: () = msg_send![item, setVideoComposition: comp]; }
        }
    }

    /// The first frame of a video as PNG (AVAssetImageGenerator).
    pub fn poster(path: &std::path::Path) -> Option<Vec<u8>> {
        unsafe {
            let s = ns_string(path.to_str()?)?;
            let url: *mut Object = msg_send![class!(NSURL), fileURLWithPath: s];
            let asset: *mut Object = msg_send![class!(AVURLAsset), URLAssetWithURL: url options: std::ptr::null_mut::<Object>()];
            if asset.is_null() { return None; }
            let generator: *mut Object = msg_send![class!(AVAssetImageGenerator), assetImageGeneratorWithAsset: asset];
            if generator.is_null() { return None; }
            let _: () = msg_send![generator, setAppliesPreferredTrackTransform: YES];
            let at = CMTime { value: 0, timescale: 600, flags: 1, epoch: 0 };
            let image: *mut c_void = msg_send![generator, copyCGImageAtTime: at actualTime: std::ptr::null_mut::<c_void>() error: std::ptr::null_mut::<*mut Object>()];
            if image.is_null() { return None; }
            let rep: *mut Object = msg_send![class!(NSBitmapImageRep), alloc];
            let rep: *mut Object = msg_send![rep, initWithCGImage: image];
            CGImageRelease(image);
            if rep.is_null() { return None; }
            let props: *mut Object = msg_send![class!(NSDictionary), dictionary];
            let data: *mut Object = msg_send![rep, representationUsingType: 4usize properties: props];
            let out = if data.is_null() { None } else {
                let len: usize = msg_send![data, length];let bytes: *const u8 = msg_send![data, bytes];
                (!bytes.is_null() && len > 0).then(|| std::slice::from_raw_parts(bytes, len).to_vec())
            };
            let _: () = msg_send![rep, release];
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use super::{Click, Clip};
    use gpui::{Modifiers, Pixels, Point, Size, TestAppContext, VisualTestContext, point, px, size};
    use pureoffice_slides::{Kind, Presentation, Shape};

    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    #[test]
    fn video_clicks_cycle_and_clips_are_cached_by_content() {
        use super::{cache_name, click, has_clip, keeps};
        assert_eq!(click(None), Click::Start);
        assert_eq!(click(Some(Clip::Playing)), Click::Pause);
        assert_eq!(click(Some(Clip::Paused)), Click::Resume);
        assert_eq!(click(Some(Clip::Ended)), Click::Restart, "a finished clip plays again from its start");
        assert!(keeps(2, Some(2), 0) && !keeps(2, Some(3), 2), "in the show, the shown slide counts");
        assert!(keeps(1, None, 1) && !keeps(1, None, 0), "in the editor, the current one");
        let a = cache_name(b"abc", "ppt/media/media1.MP4");
        assert!(a.ends_with(".mp4") && a.len() == 20, "{a}");
        assert_eq!(a, cache_name(b"abc", "ppt/media/media7.mp4"), "same bytes, same file");
        assert_ne!(a, cache_name(b"abd", "ppt/media/media1.mp4"));
        assert!(cache_name(b"abc", "ppt/media/media1").ends_with(".bin") && cache_name(b"x", "a/b.c d/e").ends_with(".bin"));
        let mut g = Shape::new(3, "Group", "rect", (0, 0, 10, 10));g.kind = Kind::Group;g.children = vec![Shape::new(7, "Clip", "rect", (0, 0, 10, 10))];
        assert!(has_clip(std::slice::from_ref(&g), 7) && has_clip(std::slice::from_ref(&g), 3) && !has_clip(&[g], 8));
    }

    /// The window point over slide point `(x, y)` (EMU) when the slide is fitted into `vp` from the window's corner.
    fn at(v: &SlidesView, vp: Size<Pixels>, (x, y): (i64, i64)) -> Point<Pixels> {
        let (sw, sh) = (v.pres.size.0 as f32, v.pres.size.1 as f32);let k = (f32::from(vp.width) / sw).min(f32::from(vp.height) / sh);
        point(px((f32::from(vp.width) - sw * k) / 2. + x as f32 * k), px((f32::from(vp.height) - sh * k) / 2. + y as f32 * k))
    }

    #[gpui::test]
    fn videos_play_pause_and_stop_with_their_slide(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(Presentation::new(), None, "Video".into(), window, cx));
        cx.simulate_resize(size(px(1400.), px(900.)));
        let clip = view.update(cx, |v, cx| {
            v.add_media(std::path::Path::new("/nowhere/clip.mp4"), b"not really a video".to_vec(), cx);
            v.pres.add_slide(Some(0), None);
            v.pres.slides[0].shapes.last().unwrap().clone()
        });
        let mid = (clip.x + clip.w / 2, clip.y + clip.h / 2);
        let state = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.ext.player.as_ref().map(|p| (p.slide, p.shape, p.state)));
        let click = |cx: &mut VisualTestContext, presenter: bool| {
            draw(cx);
            let pos = view.update_in(cx, |v, w, _| { let vp = w.viewport_size(); at(v, if presenter { size(vp.width * 0.68, vp.height) } else { vp }, mid) });
            cx.simulate_click(pos, Modifiers::none());
        };
        view.update_in(cx, |v, w, cx| v.start_show(0, w, cx));
        click(cx, false);
        assert_eq!(state(cx), Some((0, clip.id, Clip::Playing)), "a click on the clip plays it");
        click(cx, false);
        assert_eq!(state(cx), Some((0, clip.id, Clip::Paused)), "the next pauses it");
        click(cx, false);
        assert_eq!(state(cx), Some((0, clip.id, Clip::Playing)), "and the next goes on");
        view.update(cx, |v, _| if let Some(p) = &mut v.ext.player { p.state = Clip::Ended });
        click(cx, false);
        assert_eq!(state(cx), Some((0, clip.id, Clip::Playing)), "a finished clip plays again");
        view.read_with(cx, |v, _| assert_eq!(v.show, Some(0), "clicks on the clip don't advance"));
        view.update_in(cx, |v, w, cx| { v.navigate_show("right", w, cx); });
        assert_eq!(view.read_with(cx, |v, _| v.show), Some(1));
        assert_eq!(state(cx), None, "leaving the slide stops the clip");
        // 演讲者视图: the slide in the left 68% plays its clip as well.
        view.update_in(cx, |v, w, cx| { v.navigate_show("left", w, cx);v.presenter = true; });
        click(cx, true);
        assert_eq!(state(cx), Some((0, clip.id, Clip::Playing)));
        click(cx, true);
        assert_eq!(state(cx), Some((0, clip.id, Clip::Paused)));
        view.update_in(cx, |v, w, cx| v.end_show(w, cx));
        assert_eq!(state(cx), None, "ending the show lets the player go");
        draw(cx);
    }

    #[gpui::test]
    fn inserted_clips_save_and_play_in_the_show(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(pureoffice_slides::Presentation::new(), None, "Media".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(900.)));
        view.update(cx, |v, cx| {
            let n = v.pres.slides[0].shapes.len();
            v.add_media(std::path::Path::new("/nowhere/clip.mp4"), b"not really a video".to_vec(), cx);
            v.add_media(std::path::Path::new("/nowhere/tone.wav"), b"RIFF fake".to_vec(), cx);
            v.add_media(std::path::Path::new("/nowhere/notes.txt"), b"x".to_vec(), cx);
            let s = &v.pres.slides[0].shapes;
            assert_eq!(s.len(), n + 2, "text files are refused");
            assert!(s[n].media.as_ref().is_some_and(|m| m.video) && s[n + 1].media.as_ref().is_some_and(|m| !m.video));
            let audio = s[n + 1].id;
            assert!(v.has_media_selected());
            v.toggle_selected_media(cx);
            assert_eq!(v.media_playing(), Some(audio));
            v.toggle_selected_media(cx);
            assert_eq!(v.media_playing(), None);
            let back = pureoffice_slides::Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            assert_eq!(back.slides[0].shapes[n].media.as_ref().and_then(|m| back.media(&m.part)), Some(&b"not really a video"[..]));
            v.undo(cx);
            assert_eq!(v.pres.slides[0].shapes.len(), n + 1);
        });
        draw(cx);
    }
}

