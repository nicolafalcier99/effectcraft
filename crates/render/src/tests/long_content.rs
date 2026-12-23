//! A very long line of text (or a very wide shape) is larger than the biggest content buffer:
//! its buffer is drawn at a lower scale, never cut at the buffer's edge.

use effectcraft_color::Label;
use effectcraft_keyframe::{TextDoc, Value};
use effectcraft_project::build::{self, Ids};
use effectcraft_project::styles;
use effectcraft_project::{Comp, ItemId, ItemKind, Layer, LayerSource, Project};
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
    let img = Renderer::new(&p, &NoFootage, RenderOpts::default()).comp_frame(cid, Tick::ZERO);
    let (mid, size) = ([W / 2, H / 2][axis], [W, H][axis]);
    let inked = |from: u32, to: u32| (0..H).any(|y| (0..W).any(|x| (from..to).contains(&[x, y][axis]) && img.data[(y * W + x) as usize][3] > 0.5));
    assert!(inked(mid - 100, mid), "{label}: the end of the content shows");
    assert!(!inked(mid + 4, size), "{label}: and nothing lies past it");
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
