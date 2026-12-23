//! One frame of a composition for the link (`Op::Frame`).
//!
//! The frame number is counted from 0 at the rate the target is listed with and is held inside
//! the composition (a frame before 0 is the first, a frame past the end is the last):
//! [`targets::frame_time`], the same count the listing of `open` promised. Its time is the exact
//! tick the frame starts at, never seconds as a float. The picture comes from the same call the
//! automation backend uses for a session with no window ([`Session::render_rgba8_alpha`]): final
//! quality, 8 bits a channel, rows from the top. A linked sequence inside the composition is read
//! as an export reads it ([`RuledFootage`]): a frame that would lack it is an error, not a
//! picture the other application would keep.

use std::time::{Duration, Instant};

use craft_link::framing::MAX_PAYLOAD;
use craft_link::{Alpha, FrameData, LinkError};
use effectcraft_engine::Session;
use effectcraft_engine::project::ItemId;
use effectcraft_engine::render::RuledFootage;

use crate::project_cache::Loaded;
use crate::targets;

/// The longest side a frame may have on the link. A project file can say any size; a larger frame
/// is refused before it is drawn (FilmCraft takes no target with a larger side either).
const MAX_SIDE: u32 = 16_384;

/// Frame `frame` of composition `target` (its id, or its name where no id matches) of the loaded
/// project, as RGBA. `max_side` 0 is full size, else the longest side is at most that many
/// pixels. With `transparent` the frame keeps its own alpha (straight: colour is not multiplied
/// by it); without, it is drawn over the composition's background colour and is opaque.
pub fn frame(loaded: &mut Loaded, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<FrameData, LinkError> {
    frame_timed(loaded, target, frame, max_side, transparent).map(|(data, _)| data)
}

/// Set to `1` to have the helper write one line per frame on standard error with the time each
/// stage took ([`Stages`]). Standard output stays the link's alone.
pub const TRACE_ENV: &str = "CRAFT_LINK_TRACE";

/// Whether [`TRACE_ENV`] is `1` (read once).
pub fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os(TRACE_ENV).is_some_and(|v| v == "1"))
}

/// The time one frame spent in each stage of the helper.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stages {
    /// The engine's render of the composition: layers, effects, GPU compositing and its readback
    /// to float pixels (the engine does not split these).
    pub render: Duration,
    /// Float pixels to 8-bit RGBA: straight alpha (divide by alpha) or over the background.
    pub convert: Duration,
    /// Whether the session has the GPU compositor attached.
    pub gpu: bool,
}

/// [`frame`], with the time each stage took.
pub fn frame_timed(loaded: &mut Loaded, target: &str, frame: i64, max_side: u32, transparent: bool) -> Result<(FrameData, Stages), LinkError> {
    let comp = targets::resolve(&loaded.session, target)?;
    let (width, height, rgba, stages) = render_timed(&loaded.session, comp, frame, max_side, transparent)?;
    Ok((FrameData { stamp: loaded.stamp, width, height, alpha: alpha_of(transparent), rgba }, stages))
}

/// How the bytes of [`render`] relate to their alpha. With `transparent` the engine writes the
/// frame's own straight alpha (`Image::to_rgba8` divides the colour by it); without, the frame
/// is composited over the background and every alpha is 255 (`Image::to_rgba8_over`).
fn alpha_of(transparent: bool) -> Alpha {
    if transparent { Alpha::Straight } else { Alpha::Opaque }
}

/// Render one frame of `comp` and make sure of what goes on the wire: `width * height * 4` bytes,
/// the longest side within `max_side` and within [`MAX_SIDE`], and no more bytes than one answer
/// may carry.
#[cfg(test)]
fn render(session: &Session, comp: ItemId, frame: i64, max_side: u32, transparent: bool) -> Result<(u32, u32, Vec<u8>), LinkError> {
    render_timed(session, comp, frame, max_side, transparent).map(|(w, h, rgba, _)| (w, h, rgba))
}

/// [`render`] with the time of each stage. The two stages are what
/// [`Session::render_rgba8_alpha`] does in one call, split so that each can be timed.
fn render_timed(session: &Session, comp: ItemId, frame: i64, max_side: u32, transparent: bool) -> Result<(u32, u32, Vec<u8>, Stages), LinkError> {
    let c = session.project.comp(comp).ok_or_else(|| LinkError::Remote(format!("composition {} is not in the project", comp.0)))?;
    // Refused before the render, not after it: a frame this large takes minutes and gigabytes to
    // draw only to be thrown away.
    let scale = if max_side == 0 { 1.0 } else { (f64::from(max_side) / f64::from(c.width.max(c.height).max(1))).min(1.0) };
    let (expected_width, expected_height) = effectcraft_engine::render::frame_size(c.width, c.height, scale);
    check_payload(expected_width, expected_height)?;

    let time = targets::frame_time(c, frame);
    let started = Instant::now();
    let opts = effectcraft_engine::render::RenderOpts { scale, backend: effectcraft_engine::render::Backend::Auto, ..Default::default() };
    // (no stop: the client ends a helper that takes too long; the waits are a few seconds)
    let linked = RuledFootage { inner: session.footage.as_ref(), failure: Default::default(), stop: None };
    let mut renderer = session.renderer(opts);
    renderer.footage = &linked;
    renderer.linked = Some(linked.rule());
    let img = renderer.comp_frame(comp, time);
    if let Some(why) = linked.failure.get() {
        return Err(LinkError::Remote(why.clone()));
    }
    let rendered = Instant::now();
    let rgba = if transparent { img.to_rgba8() } else { img.to_rgba8_over(c.background) };
    let stages = Stages { render: rendered - started, convert: rendered.elapsed(), gpu: session.accel.is_some() };
    let (width, height) = (img.width, img.height);
    drop(img);
    check_size(width, height, rgba.len())?;
    // The engine draws the composition at a smaller scale, so the longest side is already within
    // `max_side`; this only acts if a renderer ever answers with a larger picture.
    let (width, height, rgba) = fit(width, height, rgba, max_side);
    check_size(width, height, rgba.len())?;
    check_payload(width, height)?;
    Ok((width, height, rgba, stages))
}

/// The bytes of a `width` x `height` RGBA frame, or `None` where the count does not fit.
fn byte_count(width: u32, height: u32) -> Option<u64> {
    u64::from(width).checked_mul(u64::from(height))?.checked_mul(4)
}

/// An error unless `len` bytes are exactly a `width` x `height` RGBA frame with pixels in it.
fn check_size(width: u32, height: u32, len: usize) -> Result<(), LinkError> {
    let want = byte_count(width, height).filter(|n| *n > 0);
    if want.is_some() && want == u64::try_from(len).ok() {
        return Ok(());
    }
    Err(LinkError::Remote(format!("EffectCraft rendered a frame of {width} x {height} pixels with {len} bytes: the frame cannot be used")))
}

/// An error when a `width` x `height` frame has a side over [`MAX_SIDE`] or is more than one
/// answer of the link may carry.
fn check_payload(width: u32, height: u32) -> Result<(), LinkError> {
    if width.max(height) <= MAX_SIDE && byte_count(width, height).is_some_and(|n| n <= MAX_PAYLOAD) {
        return Ok(());
    }
    Err(LinkError::Remote(format!("a frame of {width} x {height} pixels is too large for the link: use a smaller composition or a lower resolution")))
}

/// `rgba` (`width` x `height`, checked by the caller) with its longest side brought down to
/// `max_side` by taking the nearest pixel; unchanged when `max_side` is 0 or the picture is
/// within it. The sides are rounded as the engine rounds them, each at least one pixel.
fn fit(width: u32, height: u32, rgba: Vec<u8>, max_side: u32) -> (u32, u32, Vec<u8>) {
    let (long, max) = (u64::from(width.max(height)), u64::from(max_side));
    if max_side == 0 || long <= max {
        return (width, height, rgba);
    }
    let side = |s: u32| u32::try_from(((u64::from(s) * max + long / 2) / long).max(1)).unwrap_or(max_side);
    let (w, h) = (side(width), side(height));
    let mut out = Vec::with_capacity(byte_count(w, h).and_then(|n| usize::try_from(n).ok()).unwrap_or(0));
    for y in 0..h {
        let sy = u64::from(y) * u64::from(height) / u64::from(h);
        for x in 0..w {
            let sx = u64::from(x) * u64::from(width) / u64::from(w);
            let px = usize::try_from((sy * u64::from(width) + sx) * 4).ok().and_then(|i| rgba.get(i..i.checked_add(4)?));
            // A pixel that is not there leaves `out` short, which the caller's size check refuses.
            if let Some(px) = px {
                out.extend_from_slice(px);
            }
        }
    }
    (w, h, out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A session with one 320 x 180 composition of two seconds, holding a red solid at half
    /// opacity that covers the left half at the start and moves right until the end.
    fn session() -> (Session, ItemId) {
        let mut s = Session::default();
        s.execute("comp.new", json!({"name": "Link", "width": 320, "height": 180, "duration": 2.0, "frameRate": 30})).unwrap();
        let layer = s.execute("layer.newSolid", json!({"color": "#ff0000"})).unwrap()["layer"].as_u64().unwrap();
        s.execute("prop.set", json!({"layer": layer, "path": "transform/opacity", "value": 50})).unwrap();
        s.execute("prop.addKey", json!({"layer": layer, "path": "transform/position", "time": 0.0, "value": [0, 90]})).unwrap();
        s.execute("prop.addKey", json!({"layer": layer, "path": "transform/position", "time": 2.0, "value": [320, 90]})).unwrap();
        let comp = s.active_comp_id().unwrap();
        (s, comp)
    }

    fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn a_frame_outside_the_composition_is_its_first_or_its_last_frame() {
        let (s, comp) = session();
        let last = targets::frame_count(s.project.comp(comp).unwrap()) - 1;
        assert!(last > 0);
        let first_picture = render(&s, comp, 0, 80, true).unwrap();
        let last_picture = render(&s, comp, last, 80, true).unwrap();
        assert_ne!(first_picture, last_picture, "the solid moved");
        assert_eq!(render(&s, comp, -5, 80, true).unwrap(), first_picture);
        assert_eq!(render(&s, comp, i64::MIN, 80, true).unwrap(), first_picture);
        assert_eq!(render(&s, comp, last + 1, 80, true).unwrap(), last_picture);
        assert_eq!(render(&s, comp, i64::MAX, 80, true).unwrap(), last_picture);
    }

    #[test]
    fn an_opaque_frame_is_full_size_and_has_no_transparency() {
        let (s, comp) = session();
        let (w, h, rgba) = render(&s, comp, 0, 0, false).unwrap();
        assert_eq!((w, h), (320, 180));
        assert_eq!(rgba.len(), 320 * 180 * 4);
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_eq!(alpha_of(false), Alpha::Opaque);
    }

    #[test]
    fn a_transparent_frame_keeps_straight_alpha() {
        let (s, comp) = session();
        let (w, h, rgba) = render(&s, comp, 0, 0, true).unwrap();
        assert_eq!((w, h), (320, 180));
        let (inside, outside) = (pixel(&rgba, w, 40, 90), pixel(&rgba, w, 300, 90));
        assert_eq!(outside[3], 0, "nothing is drawn right of the solid");
        assert!(inside[3] > 64 && inside[3] < 192, "the solid is half transparent: {inside:?}");
        // Straight alpha: the colour of a half transparent red is still full red, not half of it.
        assert!(inside[0] > 224 && inside[1] < 32 && inside[2] < 32, "colour is not multiplied by alpha: {inside:?}");
        assert_eq!(alpha_of(true), Alpha::Straight);
    }

    #[test]
    fn the_longest_side_is_within_what_was_asked() {
        let (s, comp) = session();
        for max_side in [1, 7, 100, 160, 319, 320, 4000] {
            let (w, h, rgba) = render(&s, comp, 3, max_side, true).unwrap();
            assert!(w.max(h) <= max_side.min(320), "{w} x {h} asked within {max_side}");
            assert!(w >= 1 && h >= 1);
            assert_eq!(rgba.len(), (w * h * 4) as usize);
        }
    }

    /// A linked sequence whose first `.0` picture reads are not answered.
    struct Unanswered(std::sync::atomic::AtomicUsize);

    impl effectcraft_engine::render::FootageSource for Unanswered {
        fn frame(
            &self,
            _: ItemId,
            _: &effectcraft_engine::project::Footage,
            _: effectcraft_engine::time::Tick,
        ) -> Option<std::sync::Arc<effectcraft_engine::render::Image>> {
            use std::sync::atomic::Ordering::SeqCst;
            if self.0.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
                effectcraft_engine::render::note_link_failure("FilmCraft did not answer", Duration::from_millis(5));
                return None;
            }
            Some(std::sync::Arc::new(effectcraft_engine::render::Image::filled(16, 16, [0.0, 1.0, 0.0, 1.0])))
        }
    }

    /// A composition showing one linked sequence, its first `unanswered` reads not answered.
    fn linked(unanswered: usize) -> (Session, ItemId) {
        use effectcraft_engine::color::Label;
        use effectcraft_engine::project::{Footage, FootageKind, ItemKind, LayerSource, build};
        let mut s = Session::default();
        s.execute("comp.new", json!({"name": "Link", "width": 16, "height": 16, "duration": 1.0, "frameRate": 10})).unwrap();
        let comp = s.active_comp_id().unwrap();
        let project = std::sync::Arc::make_mut(&mut s.project);
        let held = project.comp(comp).unwrap().clone();
        let footage = Footage {
            path: "/nowhere/cut.craftlink".into(),
            kind: FootageKind::Video,
            has_video: true,
            width: 16,
            height: 16,
            frame_rate: held.frame_rate,
            duration: held.duration,
            ..Default::default()
        };
        let item = project.add_item("cut", Label::Red, None, ItemKind::Footage(footage));
        let layer = build::layer(project, &held, "cut", LayerSource::Footage { item }, (16, 16), None);
        project.comp_mut(comp).unwrap().layers.push(layer);
        s.footage = std::sync::Arc::new(Unanswered(unanswered.into()));
        (s, comp)
    }

    #[test]
    fn a_frame_without_its_linked_picture_is_an_error_not_an_answer() {
        let (s, comp) = linked(1);
        let (w, _, rgba) = render(&s, comp, 0, 0, true).expect("the second answer completes the frame");
        assert!(pixel(&rgba, w, 8, 8)[1] > 224, "the linked picture is in the frame");
        let (s, comp) = linked(usize::MAX);
        let why = render(&s, comp, 0, 0, true).expect_err("the linked picture is missing").to_string();
        assert!(why.contains("cut.craftlink") && why.contains("did not answer"), "{why}");
    }

    #[test]
    fn a_composition_that_is_not_there_is_an_error() {
        let (s, _) = session();
        assert!(matches!(render(&s, ItemId(987_654), 0, 0, false), Err(LinkError::Remote(_))));
    }

    #[test]
    fn a_larger_picture_is_brought_within_the_longest_side() {
        // 5 x 3, each pixel's red is its column and green its row.
        let (width, height) = (5u32, 3u32);
        let rgba: Vec<u8> = (0..height).flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect();
        assert_eq!(fit(width, height, rgba.clone(), 0), (width, height, rgba.clone()));
        assert_eq!(fit(width, height, rgba.clone(), 5), (width, height, rgba.clone()));
        let (w, h, out) = fit(width, height, rgba, 4);
        assert!(w.max(h) <= 4 && w > h, "{w} x {h}");
        assert!(check_size(w, h, out.len()).is_ok());
        // Rows from the top and columns from the left stay in order.
        assert!(pixel(&out, w, 0, 0)[0] < pixel(&out, w, w - 1, 0)[0]);
        assert!(pixel(&out, w, 0, 0)[1] < pixel(&out, w, 0, h - 1)[1]);
        // A side never goes below one pixel.
        let (w, h, out) = fit(4000, 1, vec![9; 16_000], 10);
        assert!(w <= 10 && h == 1);
        assert!(check_size(w, h, out.len()).is_ok());
    }

    #[test]
    fn bytes_that_are_not_a_frame_are_refused() {
        assert!(check_size(2, 2, 16).is_ok());
        assert!(check_size(2, 2, 15).is_err());
        assert!(check_size(2, 2, 20).is_err());
        assert!(check_size(0, 2, 0).is_err());
        assert!(check_size(u32::MAX, u32::MAX, 16).is_err());
    }

    #[test]
    fn a_frame_over_the_payload_limit_is_refused() {
        assert!(check_payload(1920, 1080).is_ok());
        assert!(check_payload(MAX_SIDE, MAX_SIDE).is_ok());
        // One side too long, though the bytes would fit.
        assert!(check_payload(MAX_SIDE + 1, 8).is_err());
        assert!(check_payload(8, MAX_SIDE + 1).is_err());
        assert!(check_payload(30_000, 30_000).is_err());
        assert!(check_payload(u32::MAX, u32::MAX).is_err());
    }
}
