//! `sampleImage`: read a layer's rendered pixels from an expression.
//!
//! The layer is rendered at full resolution through the renderer that is evaluating the
//! expression (its footage source; [`EvalCtx::footage`]): source → masks → effects for
//! `postEffect = true`, the bare source otherwise. Points and radii use layer space. Post-effect
//! shape queries map to the placed composition pixels. Buffers
//! are cached per thread under the project value's identity
//! ([`effectcraft_project::ProjectIdentity`]), so many expressions sampling the same layer at the
//! same time render it once, until a source forgets a file. A changed copy of the project (a
//! template instance, an export, an edit) renders its own. An export's rule for linked footage comes
//! with the footage source. The source files a sampled render reads are kept with its buffer and
//! noted in the evaluating render's log ([`EvalCtx::reads`]) on every use, so a frame whose
//! expressions sample footage lists that footage too (#3184). A buffer rendered while the footage
//! was called off, or lacking a picture it needs, is used once and not cached.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use effectcraft_geom::{Mat3, vec2};
use effectcraft_project::{ItemId, Layer};
use effectcraft_render::reads::{ReadFiles, ReadLog};
use effectcraft_render::{EvalCtx, NoFootage, RenderOpts, Renderer};
use effectcraft_time::Tick;

/// A rendered layer buffer: straight-from-the-renderer premultiplied pixels with the layer
/// space → buffer pixel mapping.
#[derive(Clone)]
struct Sampled {
    img: Arc<effectcraft_render::Image>,
    offset: [f64; 2],
    scale: f64,
    /// Local sampling-grid pixels → the processed buffer's pixels. Shape effects are
    /// evaluated after placement, while sampleImage points still use layer coordinates.
    mapping: Mat3,
}

/// Project value, comp, layer, time, post, the layer's definition, and the footage generation: a
/// save that changes only pictures leaves the rest as it was.
type Key = (u64, u64, u64, u64, bool, u64, u64);

/// A sampled buffer (`None`: the layer draws nothing) as the cache keeps it.
#[derive(Clone)]
struct Entry {
    out: Option<Sampled>,
    /// The source files it was made of.
    files: Arc<ReadFiles>,
    /// The nesting depth it was rendered at, when an expression failed or was cut at the depth
    /// limit while rendering it: at another depth it can come out differently.
    cut_at: Option<usize>,
    /// How many levels of expressions rendering it stacked on the one that sampled.
    levels: usize,
}

thread_local! {
    static CACHE: RefCell<HashMap<Key, Entry>> = RefCell::new(HashMap::new());
    /// Nested sampleImage renders (a sampled layer whose expressions sample again).
    static DEPTH: RefCell<usize> = const { RefCell::new(0) };
}

/// Run `f` with no sampled buffers from before, and forget those it makes: for a project that may
/// be taken back, whose address the one that is put in its place can get.
pub fn apart<T>(f: impl FnOnce() -> T) -> T {
    let kept = CACHE.take();
    let out = f();
    CACHE.replace(kept);
    out
}

const MAX_CACHE: usize = 32;
const MAX_DEPTH: usize = 2;

/// A fingerprint of the layer's definition (so edits never reuse stale pixels).
fn fingerprint(ctx: EvalCtx, comp: ItemId, layer: &Layer, post: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{layer:?}").hash(&mut h);
    if post && ctx.effects_in_comp(layer) {
        ctx.project.comp(comp).map(|comp| (comp.width, comp.height, comp.pixel_aspect.to_bits())).hash(&mut h);
        let mut parent = layer.parent;
        for _ in 0..64 {
            let Some(ancestor) = parent.and_then(|id| ctx.project.comp(comp)?.layer(id)) else { break };
            format!("{:?}", ancestor.transform()).hash(&mut h);
            parent = ancestor.parent;
        }
    }
    h.finish()
}

/// Renders `layer` of `comp` at time `t` for an expression sample, before or after effects as `post` says.
/// Returns `None` once the nesting depth limit is reached, counted as a failure
/// (`ExprHost::faults`): what reads the transparent stand-in is not the same for every reader.
fn render(ctx: EvalCtx, comp: ItemId, layer: &Layer, post: bool, t: f64) -> Option<Sampled> {
    let depth = DEPTH.with(|d| *d.borrow());
    if depth >= MAX_DEPTH {
        crate::fault();
        return None;
    }
    let key: Key =
        (ctx.project.identity.number(), comp.0, layer.id.0, t.to_bits(), post, fingerprint(ctx, comp, layer, post), effectcraft_render::footage_generation());
    let note = |files: &ReadFiles| {
        if let Some(log) = ctx.reads {
            log.note_all(files);
        }
    };
    let running = crate::runtime::FRAMES.with(|f| f.borrow().len());
    let deepest = &crate::runtime::DEEPEST;
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).filter(|e| e.cut_at.is_none_or(|at| at == depth)).cloned()) {
        note(&hit.files);
        if hit.cut_at.is_some() {
            crate::fault();
        }
        // A frame memo counts the levels a value needed, buffers from this cache included.
        deepest.with(|d| d.set(d.get().max(running.saturating_add(hit.levels))));
        return hit.out;
    }
    let faults = || crate::runtime::FAULTS.with(|n| n.get());
    let before = faults();
    DEPTH.with(|d| *d.borrow_mut() += 1);
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            DEPTH.with(|d| *d.borrow_mut() -= 1);
        }
    }
    let _pop = Pop;
    let footage: &dyn effectcraft_render::FootageSource = ctx.footage.unwrap_or(&NoFootage);
    let log = ReadLog::new();
    let mut r = Renderer::new(ctx.project, footage, RenderOpts { motion_blur: false, ..Default::default() });
    r.expr = ctx.expr;
    r.reads = Some(&log);
    let ectx = r.eval_ctx(comp, Tick::from_seconds_f64(t))?;
    let outer = deepest.with(|d| d.replace(running));
    let out = if post {
        r.layer_content(&ectx, layer).map(|b| {
            let mapping = if ectx.effects_in_comp(layer) {
                Mat3::translate(vec2(b.offset[0], b.offset[1]))
                    * Mat3::scale(vec2(b.scale, b.scale))
                    * ectx.layer_to_comp(layer).0
                    * Mat3::scale(vec2(1.0 / b.scale, 1.0 / b.scale))
                    * Mat3::translate(vec2(-b.offset[0], -b.offset[1]))
            } else {
                Mat3::IDENTITY
            };
            Sampled { img: Arc::new(b.img.clone()), offset: b.offset, scale: b.scale, mapping }
        })
    } else {
        r.layer_source(&ectx, layer).map(|b| Sampled { img: Arc::new(b.img), offset: b.offset, scale: b.scale, mapping: Mat3::IDENTITY })
    };
    let reached = deepest.with(|d| d.get());
    deepest.with(|d| d.set(reached.max(outer)));
    let files = Arc::new(log.into_files());
    note(&files);
    // Called-off reads come back empty, often with no file noted: the next good render at this
    // time must not find what was made of them. So do an export's linked reads once it fails or
    // is stopped.
    let lost = footage.linked_reads().is_some_and(|linked| linked.failure.get().is_some() || linked.stopped());
    if !footage.called_off() && !files.is_partial() && !lost {
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= MAX_CACHE {
                c.clear();
            }
            let cut_at = (faults() != before).then_some(depth);
            c.insert(key, Entry { out: out.clone(), files, cut_at, levels: reached.saturating_sub(running) });
        });
    }
    out
}

/// The average colour (straight RGBA, 0..1) of `layer`'s pixels in the box `point ± radius`
/// (layer pixels) at comp time `t`. Transparent outside the layer.
pub fn sample_image(ctx: EvalCtx, comp: ItemId, layer: &Layer, point: [f64; 2], radius: [f64; 2], post: bool, t: f64) -> Option<[f32; 4]> {
    if !layer.source.is_av() {
        return Some([0.0; 4]);
    }
    let Some(b) = render(ctx, comp, layer, post, t) else { return Some([0.0; 4]) };
    let to_px = |x: f64, y: f64| (x * b.scale + b.offset[0], y * b.scale + b.offset[1]);
    let (rx, ry) = (radius[0].abs() * b.scale, radius[1].abs() * b.scale);
    let (cx, cy) = to_px(point[0], point[1]);
    // Pixels whose centres (at +0.5) fall in the box; at least the one under the point.
    let (x0, x1, y0, y1) = if rx < 0.5 && ry < 0.5 {
        let (px, py) = (cx.floor() as i64, cy.floor() as i64);
        (px, px, py, py)
    } else {
        let lo = |c: f64, r: f64| (c - r - 0.5).ceil() as i64;
        let hi = |c: f64, r: f64| (c + r - 0.5).floor() as i64;
        (lo(cx, rx), hi(cx, rx).max(lo(cx, rx)), lo(cy, ry), hi(cy, ry).max(lo(cy, ry)))
    };
    let mut acc = [0.0f64; 4];
    let mut n = 0.0;
    for y in y0..=y1.min(y0.saturating_add(4096)) {
        for x in x0..=x1.min(x0.saturating_add(4096)) {
            let mapped = b.mapping.apply(vec2(x as f64 + 0.5, y as f64 + 0.5));
            let p = b.img.get(mapped.x.floor() as i64, mapped.y.floor() as i64);
            for k in 0..4 {
                acc[k] += p[k] as f64;
            }
            n += 1.0;
        }
    }
    if n == 0.0 {
        return Some([0.0; 4]);
    }
    let a = acc[3] / n;
    if a <= 1e-9 {
        return Some([0.0; 4]);
    }
    Some([(acc[0] / n / a) as f32, (acc[1] / n / a) as f32, (acc[2] / n / a) as f32, a as f32])
}
