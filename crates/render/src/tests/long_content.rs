//! A very long line of text (or a very wide shape) is larger than the biggest content buffer. A
//! plain 2D layer is then cut to what the frame shows, and stays sharp; otherwise its buffer is
//! drawn at a lower scale. Its end is never lost.

use effectcraft_color::Label;
use effectcraft_keyframe::{Keyframe, TextDoc, Value};
use effectcraft_project::build::{self, Ids};
use effectcraft_project::styles;
use effectcraft_project::{Comp, ItemId, ItemKind, Layer, LayerSource, Project};
use effectcraft_raster::Image;
use effectcraft_time::{FrameRate, Tick};

use crate::{EvalCtx, NoFootage, RenderOpts, Renderer};

const W: u32 = 400;
const H: u32 = 300;

fn setup() -> (Project, ItemId, Comp) {
    let mut p = Project::default();
    let comp = Comp::new(W, H, FrameRate::FPS_30, Tick::from_seconds_f64(1.0));
    let cid = p.add_item("Comp", Label::Sandstone, None, ItemKind::Comp(comp.clone().into()));
    (p, cid, comp)
}

fn set(l: &mut Layer, path: &str, v: Value) {
    l.props.prop_mut(path).unwrap_or_else(|| panic!("no {path}")).value = v;
}

fn text(p: &mut Project, comp: &Comp, doc: TextDoc) -> Layer {
    let mut l = build::layer(p, comp, "Text", LayerSource::Text, (W, H), None);
    set(&mut l, "text/sourceText", Value::Text(Box::new(doc)));
    l
}

fn line(chars: usize) -> TextDoc {
    TextDoc { text: "H".repeat(chars), size: 100.0, ..Default::default() }
}

/// A shape layer holding one `width` × 40 filled rectangle.
fn shape(p: &mut Project, comp: &Comp, width: f64) -> Layer {
    let mut l = build::layer(p, comp, "Shape", LayerSource::Shape, (W, H), None);
    let mut next = p.next_id;
    {
        let mut ids = Ids(&mut next);
        let r = build::shape_rect(&mut ids, [width, 40.0], [0.0, 0.0], 0.0);
        let f = build::shape_fill(&mut ids, [1.0, 1.0, 1.0, 1.0]);
        let g = build::shape_group(&mut ids, "Box", vec![r, f]);
        l.props.sub_mut("contents").unwrap().children.push(g.into());
    }
    p.next_id = next;
    l
}

/// Bounds of what `l` draws, in layer space.
fn bounds(p: &Project, cid: ItemId, l: &Layer) -> [f64; 4] {
    let ctx = EvalCtx::new(p, cid, p.comp(cid).unwrap(), Tick::ZERO);
    crate::frames::paint_bounds(&ctx, l).expect("content")
}

/// Move the layer so that its point `at` lands in the middle of the comp, and render: `axis` 0
/// looks at a right end, 1 at a bottom end. Content shows just before it, so it is not cut off.
fn assert_end_shows(label: &str, mut p: Project, cid: ItemId, mut l: Layer, axis: usize) {
    let b = bounds(&p, cid, &l);
    let mut at = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
    at[axis] = b[axis + 2];
    set(&mut l, "transform/anchor", Value::Vec3([at[0], at[1], 0.0]));
    set(&mut l, "transform/position", Value::Vec3([f64::from(W) / 2.0, f64::from(H) / 2.0, 0.0]));
    p.comp_mut(cid).unwrap().layers.push(l);
    let (mid, size) = ([W / 2, H / 2][axis], [W, H][axis]);
    // Cut to the frame, and drawn whole at a lower scale.
    for cut in [true, false] {
        let mut r = Renderer::new(&p, &NoFootage, RenderOpts::default());
        r.flat_clip = cut;
        let img = r.comp_frame(cid, Tick::ZERO);
        let inked = |from: u32, to: u32| (0..H).any(|y| (0..W).any(|x| (from..to).contains(&[x, y][axis]) && img.data[(y * W + x) as usize][3] > 0.5));
        assert!(inked(mid - 100, mid), "{label}, cut {cut}: the end of the content shows");
        assert!(!inked(mid + 4, size), "{label}, cut {cut}: and nothing lies past it");
    }
}

#[test]
fn a_line_longer_than_the_biggest_buffer_keeps_its_end() {
    // About 18 000 px, and past 20 000 px.
    for chars in [250, 500] {
        let (mut p, cid, comp) = setup();
        let l = text(&mut p, &comp, line(chars));
        assert!(bounds(&p, cid, &l)[2] > 16_384.0);
        assert_end_shows(&format!("{chars} characters"), p, cid, l, 0);
    }
}

#[test]
fn a_long_vertical_column_keeps_its_end() {
    let (mut p, cid, comp) = setup();
    let l = text(&mut p, &comp, TextDoc { vertical: true, ..line(250) });
    let b = bounds(&p, cid, &l);
    assert!(b[3] - b[1] > 16_384.0, "{b:?}");
    assert_end_shows("vertical", p, cid, l, 1);
}

#[test]
fn a_long_line_keeps_the_end_of_its_background() {
    let (mut p, cid, comp) = setup();
    let mut l = text(&mut p, &comp, line(200));
    let mut next = p.next_id;
    let bg = build::text_background(&mut Ids(&mut next));
    p.next_id = next;
    l.props.sub_mut("text").unwrap().children.push(bg.into());
    set(&mut l, "text/background/paddingX", Value::Scalar(1000.0));
    let ink = {
        let ctx = EvalCtx::new(&p, cid, p.comp(cid).unwrap(), Tick::ZERO);
        crate::frames::content_bounds(&ctx, &l).unwrap()
    };
    let boxed = bounds(&p, cid, &l);
    assert!(ink[2] < 16_384.0 && boxed[2] - boxed[0] > 16_384.0, "only the box is too long: {ink:?} {boxed:?}");
    assert_end_shows("background", p, cid, l, 0);
}

#[test]
fn a_long_3d_line_with_a_style_keeps_its_end() {
    let (mut p, cid, comp) = setup();
    let mut l = text(&mut p, &comp, line(250));
    l.switches.three_d = true;
    let mut next = p.next_id;
    styles::add_style(&mut l, &mut Ids(&mut next), "dropShadow", &comp.global_light, true).unwrap();
    p.next_id = next;
    assert_end_shows("3D with a style", p, cid, l, 0);
}

#[test]
fn a_wide_shape_keeps_its_end() {
    let (mut p, cid, comp) = setup();
    let l = shape(&mut p, &comp, 30_000.0);
    assert_end_shows("shape", p, cid, l, 0);
    // (a switched-off effect leaves it cut to the frame, in its own space)
    let (mut p, cid, comp) = setup();
    let mut l = shape(&mut p, &comp, 30_000.0);
    idle_effects(&mut p, &mut l);
    l.props.sub_mut("effects").unwrap().children.retain(|c| matches!(c, effectcraft_project::Node::Group(g) if !g.enabled));
    assert_end_shows("shape with a switched-off effect", p, cid, l, 0);
}

/// A character of per-character 3D text is drawn into a plane of its own.
#[test]
fn a_huge_character_keeps_its_right_side_on_its_own_plane() {
    let (mut p, cid, comp) = setup();
    let mut l = text(&mut p, &comp, TextDoc { text: "H".into(), size: 8000.0, ..Default::default() });
    l.switches.three_d = true;
    let ctx = EvalCtx::new(&p, cid, p.comp(cid).unwrap(), Tick::ZERO);
    let planes = crate::text::per_char_planes(&ctx, &l, 1.0);
    let buf = &planes[0].0;
    let glyph = effectcraft_path::bounds(&[crate::text::glyph_paths(&ctx, &l).remove(0).0]).unwrap();
    assert!(glyph.width() > 4096.0, "{glyph:?}");
    let wide = f64::from(buf.img.width);
    assert!(wide >= glyph.width() * buf.scale, "the plane holds the whole character: {wide} px for {glyph:?} at {}", buf.scale);
}

/// Capitals of one height, no space.
fn mixed(chars: usize) -> String {
    "HEFLTZIKNAMVXY".chars().cycle().take(chars).collect()
}

fn doc(text: String) -> TextDoc {
    TextDoc { text, size: 100.0, ..Default::default() }
}

/// Left edges of the characters of `text`, in layer pixels.
fn lefts(text: &str) -> Vec<f64> {
    let (mut p, cid, comp) = setup();
    let l = self::text(&mut p, &comp, doc(text.into()));
    let ctx = EvalCtx::new(&p, cid, p.comp(cid).unwrap(), Tick::ZERO);
    crate::text::glyph_paths(&ctx, &l).iter().map(|g| effectcraft_path::bounds(std::slice::from_ref(&g.0)).unwrap().x0).collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Plain,
    Rotated,
    Doubled,
    Parented,
    Matted,
    InPrecomp,
    /// With effects that change no pixel: see [`idle_effects`].
    IdleEffects,
    /// Crawls left, motion blurred.
    Blurred,
}

/// Effects that change no pixel: a Slider Control, as drives a crawl, and a switched-off blur.
fn idle_effects(p: &mut Project, l: &mut Layer) {
    for (id, enabled) in [("ec.control.slider", true), ("ec.blur.gaussian", false)] {
        let spec = effectcraft_effects::find(id).unwrap();
        let mut next = p.next_id;
        let mut g = effectcraft_effects::instantiate(spec, &mut Ids(&mut next), spec.name, [f64::from(W), f64::from(H)]);
        p.next_id = next;
        g.enabled = enabled;
        l.props.sub_mut("effects").unwrap().children.push(g.into());
    }
}

/// A comp showing `text` with its layer point `anchor` x at comp (60, 180).
fn crawl(text: &str, anchor: f64, look: Look) -> (Project, ItemId) {
    let (mut p, cid, comp) = setup();
    let mut l = self::text(&mut p, &comp, doc(text.into()));
    set(&mut l, "transform/anchor", Value::Vec3([anchor, 0.0, 0.0]));
    set(&mut l, "transform/position", Value::Vec3([60.0, 180.0, 0.0]));
    match look {
        Look::Plain | Look::InPrecomp => {}
        Look::IdleEffects => idle_effects(&mut p, &mut l),
        Look::Rotated => set(&mut l, "transform/rotation", Value::Scalar(12.0)),
        Look::Doubled => set(&mut l, "transform/scale", Value::Vec3([200.0, 200.0, 100.0])),
        Look::Parented => {
            let mut null = build::layer(&mut p, &comp, "Null", LayerSource::Null, (W, H), None);
            set(&mut null, "transform/anchor", Value::Vec3([0.0; 3]));
            set(&mut null, "transform/position", Value::Vec3([-20.0, 30.0, 0.0]));
            set(&mut l, "transform/position", Value::Vec3([80.0, 150.0, 0.0]));
            l.parent = Some(null.id);
            p.comp_mut(cid).unwrap().layers.push(null);
        }
        Look::Matted => {
            let mut matte = shape(&mut p, &comp, 300.0);
            set(&mut matte, "transform/position", Value::Vec3([200.0, 160.0, 0.0]));
            matte.switches.video = false;
            l.track_matte = Some(effectcraft_project::TrackMatte { layer: matte.id, kind: effectcraft_project::MatteKind::Alpha });
            p.comp_mut(cid).unwrap().layers.push(matte);
        }
        Look::Blurred => {
            l.switches.motion_blur = true;
            p.comp_mut(cid).unwrap().enable_motion_blur = true;
            let at = |x: f64| Value::Vec3([x, 180.0, 0.0]);
            l.props.prop_mut("transform/position").unwrap().keys =
                vec![Keyframe::new(Tick::ZERO, at(60.0)), Keyframe::new(Tick::from_seconds_f64(1.0), at(-840.0))];
        }
    }
    p.comp_mut(cid).unwrap().layers.push(l);
    if look == Look::InPrecomp {
        let outer = Comp::new(W, H, FrameRate::FPS_30, Tick::from_seconds_f64(1.0));
        let oid = p.add_item("Outer", Label::Sandstone, None, ItemKind::Comp(outer.clone().into()));
        let nested = build::layer(&mut p, &outer, "Pre", LayerSource::Comp { item: cid }, (W, H), None);
        p.comp_mut(oid).unwrap().layers.push(nested);
        return (p, oid);
    }
    (p, cid)
}

fn frame(p: &Project, cid: ItemId, cut: bool) -> Image {
    let mut r = Renderer::new(p, &NoFootage, RenderOpts::default());
    r.flat_clip = cut;
    r.comp_frame(cid, Tick::ZERO)
}

/// Mean difference of the alpha of the pixels either frame inks, in columns `x`.
fn differs(a: &Image, b: &Image, x: std::ops::Range<u32>) -> f32 {
    let (mut sum, mut n) = (0.0, 0);
    for y in 0..H {
        for x in x.clone() {
            let i = (y * W + x) as usize;
            let (p, q) = (a.data[i][3], b.data[i][3]);
            if p > 0.01 || q > 0.01 {
                sum += (p - q).abs();
                n += 1;
            }
        }
    }
    assert!(n > 300, "something to compare ({n} px)");
    sum / n as f32
}

/// The visible part of a long line is as sharp as the same characters in a short line at the same
/// place: at its start, in its middle and at its end.
#[test]
fn a_long_line_stays_as_sharp_as_a_short_one() {
    let long = mixed(330);
    let x = lefts(&long);
    assert!(x[x.len() - 1] > 18_000.0, "longer than the biggest buffer: {}", x[x.len() - 1]);
    // Characters whose left edge falls on the same sub-pixel place as the first one's, also at
    // twice the size, so that both lines sample the outlines alike.
    let near = |from: usize| {
        let off = |k: usize| {
            let d = (x[k] - x[0]) * 2.0;
            (d - d.round()).abs()
        };
        (from..from + 60).filter(|&k| k + 8 <= x.len()).min_by(|&a, &b| off(a).total_cmp(&off(b))).unwrap()
    };
    let spots = [("start", 0), ("middle", near(150)), ("end", x.len() - 8)];
    for look in [Look::Plain, Look::Rotated, Look::Doubled, Look::Parented, Look::Matted, Look::InPrecomp, Look::IdleEffects, Look::Blurred] {
        for (spot, k) in spots {
            let short: String = long.chars().skip(k).take(8).collect();
            let (p, cid) = crawl(&long, x[k], look);
            let (q, qid) = crawl(&short, lefts(&short)[0], look);
            let reference = frame(&q, qid, true);
            // (past the eighth character the long line goes on and the short one does not)
            let columns = 70..330;
            let sharp = differs(&frame(&p, cid, true), &reference, columns.clone());
            // (a precomp's own frame is always cut: compare with the line outside it)
            let (w, wid) = crawl(&long, x[k], if look == Look::InPrecomp { Look::Plain } else { look });
            let soft = differs(&frame(&w, wid, false), &reference, columns);
            if look == Look::IdleEffects {
                // Not grown back over the layer's whole rectangle for the Slider Control.
                let r = Renderer::new(&p, &NoFootage, RenderOpts::default());
                let ctx = r.eval_ctx(cid, Tick::ZERO).unwrap();
                let buf = r.layer_buf(&ctx, &ctx.comp.layers[0]).unwrap();
                assert!(buf.img.width < 4 * W, "{spot}: a buffer {} px wide", buf.img.width);
            }
            eprintln!("{look:?} {spot}: cut {sharp}, whole at a lower scale {soft}");
            assert!(sharp * 3.0 < soft, "{look:?} {spot}: cut {sharp}, whole at a lower scale {soft}");
        }
    }
}

/// While a long line crawls, each frame drawn with the layer cache of the frames before it is the
/// frame drawn without: a part cut for one place is not reused where another part shows.
#[test]
fn a_crawl_does_not_reuse_the_part_cut_for_another_place() {
    let (mut p, cid, comp) = setup();
    let mut l = text(&mut p, &comp, doc(mixed(330)));
    let at = |x: f64| Value::Vec3([x, 180.0, 0.0]);
    l.props.prop_mut("transform/position").unwrap().keys =
        vec![Keyframe::new(Tick::ZERO, at(350.0)), Keyframe::new(Tick::from_seconds_f64(1.0), at(-20_000.0))];
    p.comp_mut(cid).unwrap().layers.push(l);
    let cache = crate::LayerCache::default();
    let mut inked = 0;
    for f in [0, 1, 2, 7, 15, 16, 29, 2] {
        let t = Tick::from_seconds_f64(f64::from(f) / 30.0);
        let fresh = Renderer::new(&p, &NoFootage, RenderOpts::default()).comp_frame(cid, t);
        let mut r = Renderer::new(&p, &NoFootage, RenderOpts::default());
        r.cache = Some(&cache);
        assert!(r.comp_frame(cid, t).data == fresh.data, "frame {f}");
        inked += usize::from(fresh.data.iter().any(|px| px[3] > 0.5));
    }
    assert!(inked >= 6, "the line shows while it crawls ({inked})");
}
