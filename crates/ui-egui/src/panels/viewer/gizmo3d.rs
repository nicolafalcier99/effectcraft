//! The 3D gizmo of a selected 3D layer (DESIGN §7), drawn through the view of the pane it is in
//! (`VIEW_CAM`) and that pane's picture mapping: axis arrows that move the layer along one of its
//! axes, rotation rings that turn its X, Y or Z Rotation about the anchor point, and scale handles
//! that scale one axis. The active pane and the inactive ones draw it alike, so the part aimed at
//! in an inactive pane is the part the press that activates the pane grabs (`multiview`). A press
//! takes an arrow first, then a scale handle, then a ring, then the box handles and the layer
//! itself; the middle of the gizmo stays the anchor point's free drag.

use std::collections::HashMap;
use std::f64::consts::TAU;

use effectcraft_engine::geom::{Mat4, Vec3, vec3};
use effectcraft_engine::project::{Layer, LayerId};
use effectcraft_engine::render::EvalCtx;
use egui::{Color32, Pos2, Rect, Stroke, StrokeKind, Vec2, vec2};
use serde_json::json;

use super::{
    EffectcraftApp, Gesture, Tool, ViewerMap, alt_copies, anchor_in_comp, axis_drag, cam_state, parent_world_inverse, project_segment, resize_cursor,
    rotate_value, rotation_sign, selected_others, stored_value, three_d, turn_delta,
};

/// The axes' colours: X red, Y green, Z blue.
const COLORS: [Color32; 3] = [Color32::from_rgb(0xe0, 0x50, 0x50), Color32::from_rgb(0x60, 0xd0, 0x60), Color32::from_rgb(0x50, 0x8c, 0xf0)];
const NAMES: [&str; 3] = ["x", "y", "z"];
/// The property each ring turns: X Rotation, Y Rotation and Rotation (Z). Rings set Rotation, not
/// Orientation.
const ROTATIONS: [&str; 3] = ["rotationX", "rotationY", "rotation"];

/// The arrows' length: 60 points where the view shows the layer at its size (`60 / zoom` comp
/// pixels along its axis). The rings and scale handles are sized in the same units.
const ARROW: f64 = 60.0;
/// The shortest a small Scale makes a world arrow (points).
const LEAST_ARROW: f64 = 16.0;
/// How near (points) a press must come to an arrow's grabbed stretch to take it.
pub(super) const ARROW_GRAB: f32 = 6.0;
/// The share of an arrow, from the anchor point, that is the anchor point's: a free drag.
const ARROW_FREE: f32 = 0.35;
/// The rings' radius.
const RING: f64 = 45.0;
const RING_SEGMENTS: usize = 48;
/// How near (points) a press must come to a ring to take it.
const RING_GRAB: f32 = 5.0;
/// A ring thinner than this on screen (points across, seen edge-on or nearly) is not offered: the
/// pointer's angle round the anchor point barely moves along it, so its turn could not follow the
/// pointer.
const RING_EDGE_ON: f32 = 3.0;
/// Where a scale handle sits along its axis, its size and its reach (points).
const SCALE_AT: f64 = 72.0;
const SCALE_SIZE: f32 = 7.0;
const SCALE_GRAB: f32 = 6.0;
/// The pointer travel (points) toward a scale handle's direction that adds the whole scale again.
const SCALE_TRAVEL: f64 = 72.0;
/// The least factor a scale handle scales by: 100% never goes below 1%.
const SCALE_FLOOR: f64 = 0.01;

/// One arrow of a 3D layer's axis gizmo.
pub(super) struct Arrow {
    /// 0 X, 1 Y, 2 Z.
    pub(super) axis: usize,
    /// `x`, `y` or `z`.
    pub(super) name: &'static str,
    pub(super) color: Color32,
    /// Screen points; the tail is on the anchor point.
    pub(super) tail: Pos2,
    pub(super) tip: Pos2,
    /// Position change per comp pixel of drag in x and y that moves the layer along the arrow.
    pub(super) drag: ([f64; 3], [f64; 3]),
}

/// The axis gizmo of 3D layer `l` with anchor point `a`, 60 points long, through the current 3D
/// view (`VIEW_CAM`) and `map`. The axes are clipped at the camera's near plane (#572); an axis
/// pointing at the camera (Z in the default front view) projects to a dot and gets a short
/// diagonal stub instead, so it can still be grabbed. `object` (Axes: Object) points the arrows
/// along the layer's own axes; otherwise (Axes: World) along the world X, Y and Z.
/// `size` scales the whole gizmo (see [`size_for_distance`]).
pub(super) fn axis_arrows(ectx: &EvalCtx, l: &Layer, a: [f64; 3], map: &ViewerMap, object: bool, size: f64) -> Vec<Arrow> {
    let zoom = map.zoom as f64;
    let w = ectx.world_matrix(l);
    let proj = cam_state(ectx).projection(map.comp[0] as f64, map.comp[1] as f64);
    let a3 = vec3(a[0], a[1], a[2]);
    let wp = w.apply(a3);
    let len = ARROW / zoom * size;
    let pinv = parent_world_inverse(ectx, l).unwrap_or_default();
    let axes = [vec3(len, 0.0, 0.0), vec3(0.0, len, 0.0), vec3(0.0, 0.0, len)];
    axes.into_iter()
        .zip(own_axes(ectx, l, len))
        .zip(COLORS)
        .zip(NAMES)
        .enumerate()
        .filter_map(|(axis_index, (((axis, unscaled), color), name))| {
            // `along`: the arrow's direction in world space, `len` long; `scaled`: as long as the
            // layer's Scale makes it. The world arrows are as long as the layer's own, so a scaled
            // layer's gizmo keeps its size either way.
            let own = w.apply_vec(axis);
            let (along, scaled) = if object { (unscaled, own) } else { (axis, axis * (own.length() / len)) };
            let points = |v: [f64; 2]| (v[0] * v[0] + v[1] * v[1]).sqrt() * zoom;
            let stub = [24.0 / zoom, -24.0 / zoom];
            // Whether an axis points at the camera is a matter of the axis itself, not of the
            // layer's Scale: a small one shortens the arrow, down to a length that still tells the
            // three apart and can be grabbed.
            let [o, e] = project_segment(&proj, wp, wp + along)?;
            let full = [e[0] - o[0], e[1] - o[1]];
            // `shown`: the arrow as drawn; `s`: the step on screen a drag along it takes.
            let (s, shown) = if points(full) < 12.0 {
                (stub, stub)
            } else {
                let drawn = project_segment(&proj, wp, wp + scaled).map_or(0.0, |[a, b]| points([b[0] - a[0], b[1] - a[1]]));
                let k = drawn.max(points(full).min(LEAST_ARROW)) / points(full);
                (full, [full[0] * k, full[1] * k])
            };
            let dir = pinv.apply_vec(along);
            let (tail, tip) = (map.to_screen(o), map.to_screen([o[0] + shown[0], o[1] + shown[1]]));
            Some(Arrow { axis: axis_index, name, color, tail, tip, drag: axis_drag([dir.x, dir.y, dir.z], s) })
        })
        .collect()
}

/// The stretch of arrow `g` a press grabs: all but the part next to the anchor point.
pub(super) fn arrow_grab(g: &Arrow) -> [Pos2; 2] {
    [g.tail + (g.tip - g.tail) * ARROW_FREE, g.tip]
}

/// A scale handle or a rotation ring of a layer's gizmo: what a press takes after the arrows.
#[derive(Clone, Debug)]
pub(super) struct Part {
    pub(super) layer: LayerId,
    /// 0 X, 1 Y, 2 Z.
    pub(super) axis: usize,
    pub(super) kind: PartKind,
}

#[derive(Clone, Debug)]
pub(super) enum PartKind {
    /// A scale handle at `at`; `dir` is its unit direction on screen from the anchor point. In
    /// [`Mode::Scale`] `tail` is the anchor point: a line runs from there to the handle and takes a
    /// press as the handle does, but for its inner part, as with the arrows ([`arrow_grab`]).
    Scale { at: Pos2, dir: Vec2, tail: Option<Pos2> },
    /// A rotation ring round the anchor point `pivot`, as the stretches of it in front of the
    /// camera (screen points), within `bounds` and between `span[0]` and `span[1]` points of
    /// `pivot`. Within `free` points of `pivot` it takes no press: there the anchor point drags
    /// the layer, as next to the arrows' tails (a ring seen nearly edge-on runs close to the
    /// anchor point). `plane` takes a screen point to the point of the ring's plane it shows
    /// ([`plane_angle`]), so the layer turns as far as the pointer goes along the ring, whichever
    /// way and however slanted the view sees it.
    Ring { pivot: Pos2, runs: Vec<Vec<Pos2>>, bounds: Rect, span: [f32; 2], free: f32, plane: [[f64; 3]; 3] },
}

/// What the gizmo offers (Settings ▸ 3D ▸ 3D Gizmo, the toolbar's Gizmo switch): the axis arrows
/// that move the layer, the rings that rotate it or the handles that scale it (or all three,
/// the preferences' choice `all`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Move,
    Rotate,
    Scale,
    All,
}

impl Mode {
    /// The mode shown: the rings with the Rotation tool, whatever the preference says (which the
    /// tool leaves as it is), else the preference's (`move` for anything unknown).
    pub(super) fn of(app: &EffectcraftApp) -> Mode {
        if app.ui.tool == Tool::Rotate {
            return Mode::Rotate;
        }
        match app.session.prefs.three_d.gizmo_mode.as_str() {
            "rotate" => Mode::Rotate,
            "scale" => Mode::Scale,
            "all" => Mode::All,
            _ => Mode::Move,
        }
    }
}

/// A selected 3D layer's gizmo in one pane.
pub(super) struct Gizmo {
    /// The arrows drawn: only a locked layer keeps them in Rotate, which shows rings, and in Scale,
    /// where each handle has its own line. A camera or light, which has no Scale, keeps them there too.
    pub(super) arrows: Vec<Arrow>,
    /// Whether a press on an arrow takes it (Move and All).
    pub(super) grab_arrows: bool,
    /// The scale handles and rings: none on a locked layer, whose arrows stay on screen but take
    /// no press.
    pub(super) parts: Vec<Part>,
}

/// The gizmo of 3D layer `l` with anchor point `a` (layer pixels) through the current 3D view
/// (`VIEW_CAM`) and `map`; `object`: the arrows follow the layer's own axes (see [`axis_arrows`]);
/// `mode`: which of the arrows, rings and scale handles it offers.
pub(super) fn gizmo(ectx: &EvalCtx, l: &Layer, a: [f64; 3], map: &ViewerMap, object: bool, mode: Mode) -> Gizmo {
    let size = size_for_distance(ectx, l, a, map.zoom as f64, [map.comp[0] as f64, map.comp[1] as f64]);
    let arrows = axis_arrows(ectx, l, a, map, object, size);
    let mut parts = vec![];
    if !l.switches.locked {
        // Scale handles always sit on the layer's own axes, whatever the Axes switch says; with
        // world arrows a handle that lands in an arrow's grab zone moves out along its axis.
        let lines = mode == Mode::Scale;
        let own = if object { None } else { Some(axis_arrows(ectx, l, a, map, true, size)) };
        let handles = own.as_ref().unwrap_or(&arrows);
        let dirs = axis_dirs(ectx, l, a, map, size);
        // (only arrows a press can take are in a handle's way)
        let grabbed: &[Arrow] = if matches!(mode, Mode::Move | Mode::All) { &arrows } else { &[] };
        parts.extend(handles.iter().filter_map(|g| scale_handle(l.id, g, dirs.get(g.axis).copied().flatten(), lines)).map(|p| clear_of_arrows(p, grabbed)));
        parts.extend(rings(ectx, l, a, map, size));
    }
    parts.retain(|p| match p.kind {
        PartKind::Scale { .. } => matches!(mode, Mode::Scale | Mode::All) && !l.is_camera() && !l.is_light(),
        PartKind::Ring { .. } => matches!(mode, Mode::Rotate | Mode::All),
    });
    // Rotate shows rings in place of the arrows, and Scale its handles' lines; a locked layer has
    // neither and keeps its arrows there too, taking no press as in every mode.
    let replaced = mode == Mode::Rotate || (mode == Mode::Scale && !parts.is_empty());
    let arrows = if replaced && !l.switches.locked { vec![] } else { arrows };
    Gizmo { arrows, grab_arrows: matches!(mode, Mode::Move | Mode::All), parts }
}

/// The gizmo's size factor for 3D layer `l` with anchor point `a`: 1 where the view's camera is
/// near enough that world arrows of `ARROW / zoom` show at least half their 60 points, larger
/// where the layer is so far away that they would show less, so the gizmo stays that readable.
/// Measured on the world axes, so a layer's own Scale still sizes its gizmo as before.
/// `zoom` is the picture magnification and `comp` the comp's size, as the view's map has them.
/// A layer far from a view's camera showed only a blue arrow at 45 degrees: its three arrows had
/// all shrunk under 12 points and each became the same diagonal stub.
pub(super) fn size_for_distance(ectx: &EvalCtx, l: &Layer, a: [f64; 3], zoom: f64, comp: [f64; 2]) -> f64 {
    let zoom = zoom.max(1e-6);
    let proj = cam_state(ectx).projection(comp[0], comp[1]);
    let wp = ectx.world_matrix(l).apply(Vec3::from(a));
    let len = ARROW / zoom;
    let longest = [vec3(len, 0.0, 0.0), vec3(0.0, len, 0.0), vec3(0.0, 0.0, len)]
        .into_iter()
        .filter_map(|axis| project_segment(&proj, wp, wp + axis))
        .map(|[o, e]| ((e[0] - o[0]).powi(2) + (e[1] - o[1]).powi(2)).sqrt() * zoom)
        .fold(0.0f64, f64::max);
    let least = ARROW / 2.0;
    if longest.is_finite() && longest > 1e-6 && longest < least { (least / longest).min(1e4) } else { 1.0 }
}

/// The scale handle of arrow `g` of layer `layer`: 72 points along the axis where the arrow
/// reaches 60, and never nearer the tip than the arrow's reach and its own together, so a press
/// on it is the handle's even where the axis is foreshortened. Never farther than 72 points,
/// however long a Scale makes the arrow, so it stays in the pane. `axis` is the layer's own axis on
/// screen ([`axis_dirs`]): an arrow made short by a small Scale, or none at all at 0, shows as a
/// stub, and the handle stays on the axis all the same. Without it the arrow's direction is taken.
/// With `line` (no arrow drawn) the handle sits at the end of its own line, as far out as at Scale
/// 100% whatever the Scale is, so a layer just made small or large is as easy to grab again.
fn scale_handle(layer: LayerId, g: &Arrow, axis: Option<Vec2>, line: bool) -> Option<Part> {
    let along = g.tip - g.tail;
    let len = along.length();
    if !len.is_finite() || len < 1e-3 {
        return None;
    }
    let dir = axis.map_or(along / len, Vec2::normalized);
    let len = axis.filter(|_| line).map_or(len, Vec2::length);
    let gap = (len * (SCALE_AT / ARROW - 1.0) as f32).max(ARROW_GRAB + SCALE_GRAB);
    let at = g.tail + dir * (len + gap).min(SCALE_AT as f32);
    Some(Part { layer, axis: g.axis, kind: PartKind::Scale { at, dir, tail: line.then_some(g.tail) } })
}

/// While the scale handle drag `g` runs, its handle in `parts` (Shift, `all`: that layer's three)
/// goes along with the pointer at `at`, never back past the anchor point, and its line with it. At
/// rest a handle is where [`scale_handle`] puts it, so it returns there when the button is let go.
pub(super) fn follow_pull(parts: &mut [Part], g: &Gesture, at: Pos2, all: bool) {
    let Gesture::ScaleAxis { layer, axis, dir, press, .. } = g else { return };
    let travel = (at - *press).dot(Vec2::from(*dir));
    for part in parts.iter_mut().filter(|p| travel.is_finite() && p.layer == *layer && (all || p.axis == *axis)) {
        if let PartKind::Scale { at, dir, tail: Some(tail) } = &mut part.kind {
            *at += *dir * travel.max(-tail.distance(*at));
        }
    }
}

/// Layer `l`'s own X, Y and Z axes in world space, each `len` long whatever its Scale and its
/// parents' (the other way where its own Scale is negative, as its picture is). Zero where a
/// parent's Scale leaves an axis no direction.
pub(super) fn own_axes(ectx: &EvalCtx, l: &Layer, len: f64) -> [Vec3; 3] {
    let units = [vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), vec3(0.0, 0.0, 1.0)];
    let turned = if l.is_camera() || l.is_light() { None } else { l.transform().zip(rotation_frames(ectx, l)) };
    let axes = match turned {
        Some((tr, [_, _, frame])) => {
            let turned = frame * Mat4::rotate_z(ectx.f(l, tr, "rotation", 0.0));
            let way = ectx.v3(l, tr, "scale", [100.0; 3]).map(|s| if s < 0.0 { -1.0 } else { 1.0 });
            let parent = ectx.parents_matrix(l);
            let [x, y, z] = units;
            [x * way[0], y * way[1], z * way[2]].map(|u| parent.apply_vec(turned.apply_vec(u)))
        }
        None => {
            let w = ectx.world_matrix(l);
            units.map(|u| w.apply_vec(u))
        }
    };
    axes.map(|v| {
        let n = v.length();
        if n > 1e-12 { v * (len / n) } else { v }
    })
}

/// Each of 3D layer `l`'s own axes on screen, out from its anchor point `a`: as long as an arrow
/// along it is at Scale 100%, whatever the layer's Scale (see [`own_axes`]). None for an axis that points at the camera or nearly
/// (under 12 of the arrows' 60 points), and for cameras and lights, which have no Scale.
fn axis_dirs(ectx: &EvalCtx, l: &Layer, a: [f64; 3], map: &ViewerMap, size: f64) -> [Option<Vec2>; 3] {
    let mut out = [None; 3];
    if l.is_camera() || l.is_light() {
        return out;
    }
    let r = ARROW / (map.zoom as f64).max(1e-6) * size;
    let pc = cam_state(ectx).projection(map.comp[0] as f64, map.comp[1] as f64);
    let centre = ectx.world_matrix(l).apply(Vec3::from(a));
    for (dir, axis) in out.iter_mut().zip(own_axes(ectx, l, r)) {
        let Some([o, e]) = project_segment(&pc, centre, centre + axis) else { continue };
        let along = map.to_screen(e) - map.to_screen(o);
        if along.length() >= 12.0 {
            *dir = Some(along);
        }
    }
    out
}

/// Scale handle `p` pushed out along its axis until neither it nor its grab zone touches any of
/// `arrows` (only needed when the arrows are not the handle's own axes). Every arrow starts on the
/// anchor point and the handle only moves away from it, so it is clear at the longest arrow's
/// reach at the latest, however long a Scale makes that arrow.
fn clear_of_arrows(mut p: Part, arrows: &[Arrow]) -> Part {
    if let PartKind::Scale { at, dir, .. } = &mut p.kind {
        let reach = arrows.iter().map(|g| (g.tip - g.tail).length()).fold(0.0f32, f32::max) + ARROW_GRAB + SCALE_GRAB;
        // (bounded: a non-finite or absurd length must not hang the viewer)
        let steps = if reach.is_finite() { (reach / 2.0).ceil().clamp(1.0, 4096.0) as usize + 1 } else { 1 };
        for _ in 0..steps {
            let hit = arrows.iter().any(|g| segment_distance(*at, arrow_grab(g)) < ARROW_GRAB + SCALE_GRAB);
            if !hit {
                break;
            }
            *at += *dir * 2.0;
        }
    }
    p
}

/// The frames the X, Y and Z Rotation of 3D layer `l` turn it in, in its parent's space: its
/// Orientation (or auto-orientation), then that with X Rotation, then with X and Y Rotation, as
/// `EvalCtx::local_matrix` composes them. Turning Rotation `k` turns the layer about axis `k` of
/// frame `k`, whatever the other rotations are, and leaves that frame as it is.
fn rotation_frames(ectx: &EvalCtx, l: &Layer) -> Option<[Mat4; 3]> {
    let tr = l.transform()?;
    let position = Vec3::from(ectx.position(l, tr));
    let orient = three_d::camera::auto_orient_3d(ectx, l, position).unwrap_or_else(|| Mat4::orientation(Vec3::from(ectx.v3(l, tr, "orientation", [0.0; 3]))));
    let x = orient * Mat4::rotate_x(ectx.f(l, tr, "rotationX", 0.0));
    let y = x * Mat4::rotate_y(ectx.f(l, tr, "rotationY", 0.0));
    Some([orient, x, y])
}

/// The rotation rings of `l` round its anchor point `a`: ring `k` is a circle of 45 points (the
/// arrows are 60) in the plane Rotation `k` turns the layer in, projected as a 48-segment
/// polyline, clipped at the camera's near plane. Its inner 35% (on screen, where it comes nearer
/// the anchor point than that share of its farthest point) is left to the anchor point, as the
/// arrows leave theirs. A ring seen edge-on, or so nearly that it is under 3 points across, is
/// left out (not drawn, not grabbed), as is one whose plane the view cannot be traced back to. No
/// rings when the anchor point is behind the camera.
fn rings(ectx: &EvalCtx, l: &Layer, a: [f64; 3], map: &ViewerMap, size: f64) -> Vec<Part> {
    let Some(frames) = rotation_frames(ectx, l) else { return vec![] };
    let r = RING / (map.zoom as f64).max(1e-6) * size;
    let pc = cam_state(ectx).projection(map.comp[0] as f64, map.comp[1] as f64);
    let centre = ectx.world_matrix(l).apply(Vec3::from(a));
    let Some([c, _]) = project_segment(&pc, centre, centre) else { return vec![] };
    let pivot = map.to_screen(c);
    let parent = ectx.parents_matrix(l);
    let unit = [vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), vec3(0.0, 0.0, 1.0)];
    let mut out = vec![];
    for (axis, frame) in frames.iter().enumerate() {
        // Two radii of the ring a quarter turn apart, along the frame's other two axes in X Y Z
        // order round (Y and Z for X, Z and X for Y, X and Y for Z): turning the Rotation up takes
        // the first toward the second.
        let radius = |k: usize| parent.apply_vec(frame.apply_vec(unit[(axis + k) % 3] * r));
        let (u, v) = (radius(1), radius(2));
        // The parents' Scale sizes no ring. One factor for both radii keeps the ring's shape and
        // direction, so the layer still turns as far as the pointer goes along it.
        let longest = u.length().max(v.length());
        if longest.is_nan() || longest <= 1e-12 {
            continue;
        }
        let (u, v) = (u * (r / longest), v * (r / longest));
        let at = |i: usize| {
            let t = TAU * (i % RING_SEGMENTS) as f64 / RING_SEGMENTS as f64;
            centre + u * t.cos() + v * t.sin()
        };
        let mut runs: Vec<Vec<Pos2>> = vec![];
        let mut joined = false;
        for i in 0..RING_SEGMENTS {
            let Some([p, q]) = project_segment(&pc, at(i), at(i + 1)) else {
                joined = false;
                continue;
            };
            let (p, q) = (map.to_screen(p), map.to_screen(q));
            match runs.last_mut() {
                Some(run) if joined && run.last() == Some(&p) => run.push(q),
                _ => runs.push(vec![p, q]),
            }
            joined = true;
        }
        // Its farthest point from the pivot gives the long way across; how wide it is square to
        // that tells a ring seen edge-on (a line through the pivot).
        let far = runs.iter().flatten().copied().fold(pivot, |f, p| if p.distance(pivot) > f.distance(pivot) { p } else { f });
        let across = (far - pivot).normalized().rot90();
        let (lo, hi) = runs.iter().flatten().map(|p| (*p - pivot).dot(across)).fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), d| (lo.min(d), hi.max(d)));
        // (with no stretch in front of the camera there is nothing across: −∞)
        let width = hi - lo;
        if width.is_nan() || width < RING_EDGE_ON {
            continue;
        }
        let Some(plane) = plane_from_comp(&pc, centre, u, v).map(|p| from_screen(p, map)) else { continue };
        let reach = far.distance(pivot);
        let nearest = segments(&runs).map(|s| segment_distance(pivot, s)).fold(reach, f32::min);
        let bounds = Rect::from_points(&runs.concat());
        let span = [nearest, reach];
        out.push(Part { layer: l.id, axis, kind: PartKind::Ring { pivot, runs, bounds, span, free: ARROW_FREE * reach, plane } });
    }
    out
}

/// The columns of the homogeneous map from `a·u + b·v + centre`, as (a, b, 1), to comp pixels.
fn plane_columns(pc: &Mat4, centre: Vec3, u: Vec3, v: Vec3) -> [[f64; 3]; 3] {
    let [r0, r1, _, r3] = pc.0;
    let column = |p: Vec3, one: f64| [r0, r1, r3].map(|r| r[0] * p.x + r[1] * p.y + r[2] * p.z + r[3] * one);
    [column(u, 0.0), column(v, 0.0), column(centre, 1.0)]
}

fn determinant([[a, d, g], [b, e, h], [c, f, i]]: [[f64; 3]; 3]) -> f64 {
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
}

/// The plane through `centre` spanned by the ring radii `u` and `v` (world), traced back from the
/// projection `pc` (to comp pixels): `pc` takes the plane's point `centre + a·u + b·v` to
/// `(x·w, y·w, w)`, comp pixel `(x, y)` with `w` positive in front of the camera, which is a 3 x 3
/// matrix times `(a, b, 1)`. Its inverse, returned, takes `(x, y, 1)` back to `(a, b, 1) / w`.
/// None when it has no inverse (the plane seen edge-on).
fn plane_from_comp(pc: &Mat4, centre: Vec3, u: Vec3, v: Vec3) -> Option<[[f64; 3]; 3]> {
    let columns = plane_columns(pc, centre, u, v);
    let [[a, d, g], [b, e, h], [c, f, i]] = columns;
    let det = determinant(columns);
    let inv = [[e * i - f * h, c * h - b * i, b * f - c * e], [f * g - d * i, a * i - c * g, c * d - a * f], [d * h - e * g, b * g - a * h, a * e - b * d]]
        .map(|row| row.map(|x| x / det));
    (det != 0.0 && inv.iter().flatten().all(|x| x.is_finite())).then_some(inv)
}

/// `plane` ([`plane_from_comp`], from comp pixels) taking screen points instead, through `map`
/// (comp pixel = (screen point − origin) / zoom), as the ring's pivot and the drag's pointer are.
fn from_screen(plane: [[f64; 3]; 3], map: &ViewerMap) -> [[f64; 3]; 3] {
    let k = 1.0 / (map.zoom as f64).max(1e-6);
    let (ox, oy) = (map.origin.x as f64, map.origin.y as f64);
    plane.map(|[x, y, one]| [x * k, y * k, one - (x * ox + y * oy) * k])
}

/// The angle (degrees) round the ring's centre, in its own plane, from its first radius toward its
/// second (the way a growing Rotation turns), of the point of the plane `plane` shows at `p`. Not
/// a number where the point that shows there is not in front of the camera (beyond the plane's
/// horizon in a perspective view).
fn plane_angle(plane: &[[f64; 3]; 3], p: [f64; 2]) -> f64 {
    let [a, b, w] = plane.map(|r| r[0] * p[0] + r[1] * p[1] + r[2]);
    if w > 0.0 { b.atan2(a).to_degrees() } else { f64::NAN }
}

/// Whether the pointer's step from screen point `from` to `to` goes into or through the middle of
/// the ring of plane `plane`: its inner [`ARROW_FREE`] share, measured in the ring's own plane
/// (where its radius is 1), not on screen, where a ring seen at a steep slant runs that close to
/// the anchor point itself. Not for a step from or to beyond the plane's horizon.
fn crosses_middle(plane: &[[f64; 3]; 3], from: Pos2, to: Pos2) -> bool {
    let on_plane = |p: Pos2| {
        let [a, b, w] = plane.map(|r| r[0] * p.x as f64 + r[1] * p.y as f64 + r[2]);
        (w > 0.0).then(|| Pos2::new((a / w) as f32, (b / w) as f32))
    };
    on_plane(from).zip(on_plane(to)).is_some_and(|(p, q)| segment_distance(Pos2::ZERO, [p, q]) < ARROW_FREE)
}

/// [`plane_angle`] of screen point `p`.
fn plane_angle_at(plane: &[[f64; 3]; 3], p: Pos2) -> f64 {
    plane_angle(plane, [p.x as f64, p.y as f64])
}

/// The segments of the polylines `runs`.
fn segments(runs: &[Vec<Pos2>]) -> impl Iterator<Item = [Pos2; 2]> + '_ {
    runs.iter().flat_map(|run| run.windows(2)).filter_map(|w| match w {
        [a, b] => Some([*a, *b]),
        _ => None,
    })
}

/// The distance from `p` to the segment `s`.
pub(super) fn segment_distance(p: Pos2, [a, b]: [Pos2; 2]) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn handle_reach(part: &Part, p: Pos2) -> Option<f32> {
    let PartKind::Scale { at, tail, .. } = &part.kind else { return None };
    let handle = Some(at.distance(p)).filter(|d| *d < SCALE_GRAB);
    let line = tail.map(|tail| segment_distance(p, [tail + (*at - tail) * ARROW_FREE, *at])).filter(|d| *d < ARROW_GRAB);
    handle.or(line)
}

fn ring_reach(part: &Part, p: Pos2) -> Option<f32> {
    let PartKind::Ring { pivot, runs, bounds, span, free, .. } = &part.kind else { return None };
    // (cheap tests first: most presses are nowhere near most rings)
    let d = p.distance(*pivot);
    if d < *free || d < span[0] - RING_GRAB || d > span[1] + RING_GRAB || !bounds.expand(RING_GRAB).contains(p) {
        return None;
    }
    segments(runs).map(|s| segment_distance(p, s)).filter(|d| *d < RING_GRAB).min_by(f32::total_cmp)
}

/// The scale handle or ring of `parts` a press at `p` takes (the arrows were asked first): the
/// nearest scale handle within reach, else the nearest ring.
pub(super) fn part_at(parts: &[Part], p: Pos2) -> Option<&Part> {
    let nearest = |reach: fn(&Part, Pos2) -> Option<f32>| {
        parts.iter().filter_map(|part| Some((part, reach(part, p)?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(part, _)| part)
    };
    nearest(handle_reach).or_else(|| nearest(ring_reach))
}

/// The pointer over `part`: the turning pointer over a ring, a resize pointer along a scale
/// handle's axis.
pub(super) fn cursor(part: &Part) -> egui::CursorIcon {
    match &part.kind {
        PartKind::Scale { dir, .. } => resize_cursor(*dir),
        PartKind::Ring { .. } => egui::CursorIcon::Alias,
    }
}

/// Draw `g`: the rings under the arrows, the scale handles over them.
pub(super) fn draw(painter: &egui::Painter, g: &Gizmo) {
    let color = |axis: usize| COLORS.get(axis).copied().unwrap_or(Color32::WHITE);
    for part in &g.parts {
        if let PartKind::Ring { runs, .. } = &part.kind {
            for run in runs {
                painter.add(egui::Shape::line(run.clone(), Stroke::new(1.5, color(part.axis))));
            }
        }
    }
    for a in &g.arrows {
        painter.arrow(a.tail, a.tip - a.tail, Stroke::new(2.0, a.color));
    }
    for part in &g.parts {
        if let PartKind::Scale { at, tail, .. } = &part.kind {
            if let Some(tail) = tail {
                painter.line_segment([*tail, *at], Stroke::new(2.0, color(part.axis)));
            }
            let r = Rect::from_center_size(*at, vec2(SCALE_SIZE, SCALE_SIZE));
            painter.rect_filled(r, 0.0, color(part.axis));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_black_alpha(120)), StrokeKind::Outside);
        }
    }
}

/// Whether `a` and `b` take a press alike everywhere: the same kind of part at the same place on
/// screen. Of two such parts a press always takes the first ([`part_at`] keeps the first of equals).
fn same_reach(a: &Part, b: &Part) -> bool {
    match (&a.kind, &b.kind) {
        (PartKind::Scale { at: p, tail: s, .. }, PartKind::Scale { at: q, tail: t, .. }) => p == q && s == t,
        (
            PartKind::Ring { pivot: p1, runs: r1, bounds: b1, span: s1, free: f1, .. },
            PartKind::Ring { pivot: p2, runs: r2, bounds: b2, span: s2, free: f2, .. },
        ) => p1 == p2 && b1 == b2 && s1 == s2 && f1 == f2 && r1 == r2,
        _ => false,
    }
}

/// Register the automation ids of `parts` under `prefix` (`viewer.gizmo` in the active pane,
/// `viewer.pane.{pos}.gizmo` in an inactive one): `{prefix}.{layer}.scale.{x|y|z}` on each scale
/// handle, `{prefix}.{layer}.ring.{x|y|z}` at the ring's point nearest `corner` (the pane's
/// top-right corner) among those where a press takes that ring. A press on an id takes its part:
/// the arrows' grabbed stretches `arrows` come first, as on a press. A part no press reaches (one
/// under another selected layer's gizmo) gets no id. A part shaped exactly as one before it is
/// such a part and is passed over without trying its points, so selected layers stacked on one
/// anchor point cost no more than one; a point outside a part's own reach is turned away before
/// every part is asked.
pub(super) fn register(app: &mut EffectcraftApp, prefix: &str, parts: &[Part], arrows: &[[Pos2; 2]], corner: Pos2) {
    let own = |part: &Part, q: Pos2| handle_reach(part, q).or_else(|| ring_reach(part, q)).is_some();
    let grabs = |part: &Part, q: Pos2| {
        !arrows.iter().any(|s| segment_distance(q, *s) < ARROW_GRAB) && own(part, q) && part_at(parts, q).is_some_and(|hit| std::ptr::eq(hit, part))
    };
    for (i, part) in parts.iter().enumerate() {
        if parts.iter().take(i).any(|before| same_reach(before, part)) {
            continue;
        }
        let (kind, mut candidates, label) = match &part.kind {
            PartKind::Scale { at, .. } => ("scale", vec![*at], "3D scale handle"),
            PartKind::Ring { runs, .. } => ("ring", runs.iter().flatten().copied().collect::<Vec<Pos2>>(), "3D rotation ring"),
        };
        candidates.sort_by(|a, b| a.distance(corner).total_cmp(&b.distance(corner)));
        let Some(name) = NAMES.get(part.axis) else { continue };
        if let Some(q) = candidates.into_iter().find(|q| grabs(part, *q)) {
            app.auto.add(&format!("{prefix}.{}.{kind}.{name}", part.layer.0), Rect::from_center_size(q, vec2(12.0, 12.0)), label);
        }
    }
}

/// −1 when a growing (Z) Rotation turns `l` counter-clockwise in the current view, otherwise 1,
/// also for a 3D layer seen edge-on: a 3D layer by the side of it the view sees, through its own
/// turn and its parents', a 2D one by its parent ([`rotation_sign`]).
fn z_turn_sign(ectx: &EvalCtx, l: &Layer) -> f64 {
    if !l.is_3d() {
        return rotation_sign(ectx, l);
    }
    let Some((tr, [_, _, frame])) = l.transform().zip(rotation_frames(ectx, l)) else { return 1.0 };
    let turned = ectx.parents_matrix(l) * frame * Mat4::rotate_z(ectx.f(l, tr, "rotation", 0.0));
    let pc = cam_state(ectx).projection(ectx.comp.width as f64, ectx.comp.height as f64);
    let centre = ectx.world_matrix(l).apply(Vec3::from(ectx.v3(l, tr, "anchor", [0.0; 3])));
    let columns = plane_columns(&pc, centre, turned.apply_vec(vec3(1.0, 0.0, 0.0)), turned.apply_vec(vec3(0.0, 1.0, 0.0)));
    // (edge-on the determinant is 0 but for rounding)
    let size: f64 = columns.iter().map(|c| c.iter().map(|x| x * x).sum::<f64>().sqrt()).product();
    if determinant(columns) < -1e-9 * size { -1.0 } else { 1.0 }
}

/// The drag a press at `press` on `part` starts: a ring turns its Rotation about the anchor point,
/// a scale handle scales, and every other selected, unlocked 3D layer that has the property turns
/// or scales with it, each from its own value. The Z ring turns selected 2D layers too, and each
/// layer the same way on screen ([`z_turn_sign`]). With `alt` (Option) the layers are copied first and
/// the copies turn or scale, as an Option-drag on the layer or an arrow moves copies (DESIGN §6);
/// the copy and the drag are one undo step, and the layers themselves turn if the copy fails.
pub(super) fn begin(app: &mut EffectcraftApp, ui: &egui::Ui, ectx: &EvalCtx, part: &Part, press: Pos2, alt: bool) -> Option<Gesture> {
    let l = ectx.comp.layer(part.layer)?;
    l.transform()?;
    let rotation = ROTATIONS.get(part.axis)?;
    let property = match part.kind {
        PartKind::Ring { .. } => *rotation,
        PartKind::Scale { .. } => "scale",
    };
    let z_ring = property == "rotation";
    let lead_sign = if z_ring { z_turn_sign(ectx, l) } else { 1.0 };
    // Which way each other layer's value goes for the lead's: read before an Alt copy is made.
    let signs: HashMap<LayerId, f64> =
        if z_ring { selected_others(app, ectx.comp, l.id).into_iter().map(|o| (o.id, z_turn_sign(ectx, o) * lead_sign)).collect() } else { HashMap::new() };
    // (A layer at or behind the camera stays: turning the camera the view looks through would swing
    // the whole view.)
    let others: Vec<&Layer> = selected_others(app, ectx.comp, l.id)
        .into_iter()
        .filter(|o| if o.is_3d() { anchor_in_comp(ectx, o).is_some() } else { z_ring })
        .filter(|o| o.transform().is_some_and(|tr| tr.get(property).is_some()))
        .collect();
    // (read off the layers as the press found them: their copies start out the same)
    let mut ids: Vec<u64> = std::iter::once(l.id).chain(others.iter().map(|o| o.id)).map(|id| id.0).collect();
    if alt {
        let n = ids.len();
        ids = alt_copies(app, ui, &ids).filter(|copies| copies.len() == n).unwrap_or(ids);
    }
    // A drag writes the value before the expression, so it starts from that one.
    let turned_from = |o: &Layer| stored_value(ectx, o, rotation).map_or(0.0, |v| v.as_f64());
    let scaled_from = |o: &Layer| stored_value(ectx, o, "scale").map_or([100.0; 3], |v| v.as_vec3());
    let layer = LayerId(*ids.first()?);
    let rest = ids.iter().skip(1).map(|id| LayerId(*id)).zip(others);
    Some(match &part.kind {
        PartKind::Ring { plane, .. } => Gesture::RotateAxis {
            layer,
            axis: part.axis,
            last: press,
            turned: 0.0,
            start: turned_from(l),
            others: rest.map(|(id, o)| (id, turned_from(o), signs.get(&o.id).copied().unwrap_or(1.0))).collect(),
            plane: *plane,
        },
        PartKind::Scale { dir, .. } => Gesture::ScaleAxis {
            layer,
            axis: part.axis,
            start_scale: scaled_from(l),
            others: rest.map(|(id, o)| (id, scaled_from(o))).collect(),
            dir: [dir.x, dir.y],
            press,
        },
    })
}

/// One frame of a ring drag `g` (`Gesture::RotateAxis`) with the pointer at `pos` (screen): the
/// turn round the anchor point in the ring's plane since the last frame is added, as the Rotation
/// tool counts it (on past a full turn), the gesture is stored back under `gid`, and the Rotation
/// is set (Shift snaps it to 45° steps, as with the Rotation tool); the drag's other layers turn by
/// the same amount. In the ring's middle the pointer's angle round the anchor point means nothing
/// (it swings half a turn as the pointer passes the anchor point): a step that goes into or through
/// the middle adds nothing, even when a fast drag crosses it between two frames; the turn waits,
/// following the angle, and goes on from where the pointer comes out. (The step is taken where it is on
/// the screen, `pointer_wrap::on_screen`, so a wrap is no step across and every crossing of the
/// screen turns the layer as far as the first.) A step from or
/// to where no point of the ring's plane in front of the camera shows adds nothing either
/// ([`turn_delta`] of an angle that is not a number).
pub(super) fn turn(app: &mut EffectcraftApp, ui: &egui::Ui, gid: egui::Id, g: Gesture, pos: Pos2, shift: bool, merge: &str) {
    let Gesture::RotateAxis { layer, axis, last, turned, start, others, plane } = g else { return };
    let [from, to] = crate::pointer_wrap::on_screen(ui.ctx(), [last, pos]);
    let middle = crosses_middle(&plane, from, to);
    let turned = if middle { turned } else { turned + turn_delta(plane_angle_at(&plane, from), plane_angle_at(&plane, to)) };
    ui.data_mut(|d| d.insert_temp(gid, Gesture::RotateAxis { layer, axis, last: pos, turned, start, others: others.clone(), plane }));
    if middle {
        return;
    }
    let Some(rotation) = ROTATIONS.get(axis) else { return };
    let value = rotate_value(start, turned, shift);
    let path = format!("transform/{rotation}");
    for (lid, from, sign) in std::iter::once((layer, start, 1.0)).chain(others) {
        let v = from + (value - start) * sign;
        let _ = app.session.execute("prop.set", json!({"layer": lid.0, "path": path, "value": v, "merge": merge, "editAllSelected": true}));
    }
}

/// One frame of a scale handle drag `g` (`Gesture::ScaleAxis`) with the pointer at `at` (screen
/// points), the frame of the release included: the Scale [`scaled`] gives for the way from where
/// the button went down, for every layer of the drag from its own Scale.
pub(super) fn scale(app: &mut EffectcraftApp, g: Gesture, at: Pos2, all: bool, merge: &str) {
    let Gesture::ScaleAxis { layer, axis, start_scale, others, dir, press } = g else { return };
    for (lid, start) in std::iter::once((layer, start_scale)).chain(others) {
        let value = scaled(start, axis, at - press, dir, all);
        let _ = app.session.execute("prop.set", json!({"layer": lid.0, "path": "transform/scale", "value": value, "merge": merge, "editAllSelected": true}));
    }
}

/// The Scale for a scale handle dragged `d` points: `start` with axis `axis` (every axis with
/// `all`, Shift) times 1 + the travel along the handle's unit direction `dir` / 72 points, the
/// factor never below 0.01. An axis at 0 has nothing to multiply: it grows from 0, by 100% per 72
/// points of travel as an axis at 100% does, and stays 0 for a travel inward. Non-finite input
/// leaves `start`.
fn scaled(start: [f64; 3], axis: usize, d: Vec2, dir: [f32; 2], all: bool) -> [f64; 3] {
    let travel = (d.x * dir[0] + d.y * dir[1]) as f64;
    if !travel.is_finite() {
        return start;
    }
    let f = (1.0 + travel / SCALE_TRAVEL).max(SCALE_FLOOR);
    let mut out = start;
    for (k, s) in out.iter_mut().enumerate() {
        if all || k == axis {
            *s = if s.abs() < 1e-6 { (100.0 * (f - 1.0)).max(0.0) } else { *s * f };
        }
    }
    if out.iter().all(|s| s.is_finite()) { out } else { start }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    /// A ring plane for parts whose drag these tests do not start.
    const PLANE: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    /// With world arrows a scale handle on the layer's own axis can start inside a long arrow's grab
    /// zone (a 300% axis makes a 180 point arrow): it moves out past that arrow's tip. One already
    /// clear stays where it is.
    #[test]
    fn a_scale_handle_moves_out_past_a_long_world_arrow() {
        let anchor = pos2(100.0, 100.0);
        let arrow = Arrow { axis: 1, name: "y", color: Color32::GREEN, tail: anchor, tip: anchor + vec2(0.0, 180.0), drag: ([0.0; 3], [0.0; 3]) };
        let handle = |at: Pos2, dir: Vec2| Part { layer: LayerId(1), axis: 0, kind: PartKind::Scale { at, dir, tail: None } };
        let at = |p: &Part| match p.kind {
            PartKind::Scale { at, .. } => Some(at),
            PartKind::Ring { .. } => None,
        };
        let on_arrow = clear_of_arrows(handle(anchor + vec2(0.0, 72.0), vec2(0.0, 1.0)), std::slice::from_ref(&arrow));
        let moved = at(&on_arrow);
        assert!(moved.is_some_and(|m| segment_distance(m, arrow_grab(&arrow)) >= ARROW_GRAB + SCALE_GRAB), "still in the arrow's grab zone at {moved:?}");
        let clear = anchor + vec2(72.0, 0.0);
        assert_eq!(at(&clear_of_arrows(handle(clear, vec2(1.0, 0.0)), std::slice::from_ref(&arrow))), Some(clear), "a clear handle stays");
    }

    /// Through a perspective view a comp pixel goes back to the point of a slanted ring plane that
    /// shows there, whose angle round the centre is the ring's own; a pixel above the plane's
    /// horizon shows no point of it in front of the camera and has no angle. Through a viewer
    /// mapping a screen point goes back to the same angle as its comp pixel.
    #[test]
    fn a_pixel_goes_back_to_its_point_on_the_ring_plane_and_beyond_the_horizon_to_none() {
        // x' = 800·x/z + 320, y' = 800·y/z + 180; a floor 100 below the eye, its ring 500 ahead.
        let pc = Mat4([[800.0, 0.0, 320.0, 0.0], [0.0, 800.0, 180.0, 0.0], [0.0; 4], [0.0, 0.0, 1.0, 0.0]]);
        let (centre, u, v) = (vec3(0.0, 100.0, 500.0), vec3(45.0, 0.0, 0.0), vec3(0.0, 0.0, 45.0));
        let plane = plane_from_comp(&pc, centre, u, v).expect("a slanted plane");
        let map = ViewerMap { origin: pos2(40.0, 30.0), zoom: 0.5, comp: [640.0, 360.0], area: Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0)) };
        let on_screen = from_screen(plane, &map);
        let show = |p: Vec3| [800.0 * p.x / p.z + 320.0, 800.0 * p.y / p.z + 180.0];
        for deg in [15.0_f64, 45.0, 100.0, 200.0, 300.0] {
            let (s, c) = deg.to_radians().sin_cos();
            let px = show(centre + u * c + v * s);
            for (got, what) in [(plane_angle(&plane, px), "comp pixel"), (plane_angle_at(&on_screen, map.to_screen(px)), "screen point")] {
                assert!(((got - deg + 540.0).rem_euclid(360.0) - 180.0).abs() < 1e-3, "{deg}° round the ring, from its {what}: {got}");
            }
        }
        assert!(plane_angle(&plane, [320.0, 170.0]).is_nan(), "above the horizon");
        assert!(plane_from_comp(&pc, centre, u, centre * 0.5).is_none(), "seen edge-on: the plane through the eye");
    }

    #[test]
    fn a_scale_handle_scales_by_its_travel_and_never_below_one_percent() {
        let s = [100.0, 50.0, 100.0];
        let right = [1.0, 0.0];
        assert_eq!(scaled(s, 0, vec2(36.0, 0.0), right, false), [150.0, 50.0, 100.0], "36 of 72 points out: 1.5×");
        assert_eq!(scaled(s, 1, vec2(36.0, 50.0), right, false), [100.0, 75.0, 100.0], "only the travel along the handle counts");
        assert_eq!(scaled(s, 0, vec2(36.0, 0.0), right, true), [150.0, 75.0, 150.0], "Shift: every axis");
        assert_eq!(scaled(s, 0, vec2(-500.0, 0.0), right, false), [1.0, 50.0, 100.0], "past the anchor point: 1%");
        assert_eq!(scaled(s, 0, vec2(f32::NAN, 0.0), right, false), s, "non-finite: unchanged");
        assert_eq!(scaled([f64::MAX, 1.0, 1.0], 0, vec2(72.0, 0.0), right, false), [f64::MAX, 1.0, 1.0], "overflow: unchanged");
    }

    #[test]
    fn a_press_takes_a_scale_handle_before_a_ring_and_not_the_ring_s_middle() {
        let layer = LayerId(1);
        let pivot = Pos2::new(100.0, 100.0);
        // A ring seen nearly edge-on: 90 points long, 8 across.
        let runs = vec![vec![pos2(55.0, 100.0), pos2(100.0, 104.0), pos2(145.0, 100.0), pos2(100.0, 96.0), pos2(55.0, 100.0)]];
        let bounds = Rect::from_points(&runs.concat());
        let ring = Part { layer, axis: 0, kind: PartKind::Ring { pivot, runs, bounds, span: [3.9, 45.0], free: 15.75, plane: PLANE } };
        let handle = Part { layer, axis: 2, kind: PartKind::Scale { at: pos2(140.0, 100.0), dir: vec2(1.0, 0.0), tail: None } };
        let parts = [ring, handle];
        assert!(matches!(part_at(&parts, pos2(141.0, 102.0)).map(|p| &p.kind), Some(PartKind::Scale { .. })), "the handle over the ring");
        assert!(matches!(part_at(&parts, pos2(120.0, 103.0)).map(|p| &p.kind), Some(PartKind::Ring { .. })), "the ring");
        assert!(part_at(&parts, pos2(110.0, 100.0)).is_none(), "the anchor point's middle");
        assert!(part_at(&parts, pos2(120.0, 110.0)).is_none(), "out of reach");
    }

    /// `register` gives no id to a part shaped exactly as an earlier one without trying its
    /// points: a press there always takes the earlier part.
    #[test]
    fn of_two_parts_shaped_alike_a_press_takes_the_first() {
        let pivot = Pos2::new(100.0, 100.0);
        let runs = [vec![pos2(55.0, 100.0), pos2(100.0, 130.0), pos2(145.0, 100.0), pos2(100.0, 70.0), pos2(55.0, 100.0)]];
        let bounds = Rect::from_points(&runs.concat());
        let ring = |layer: u64, dx: f32| {
            let runs: Vec<Vec<Pos2>> = runs.iter().map(|r| r.iter().map(|p| *p + vec2(dx, 0.0)).collect()).collect();
            let kind =
                PartKind::Ring { pivot: pivot + vec2(dx, 0.0), runs, bounds: bounds.translate(vec2(dx, 0.0)), span: [30.0, 45.0], free: 15.75, plane: PLANE };
            Part { layer: LayerId(layer), axis: 1, kind }
        };
        let handle = |layer: u64| Part { layer: LayerId(layer), axis: 0, kind: PartKind::Scale { at: pos2(170.0, 100.0), dir: vec2(1.0, 0.0), tail: None } };
        let parts = [handle(1), ring(1, 0.0), handle(2), ring(2, 0.0), ring(3, 1.0)];
        assert!(same_reach(&parts[1], &parts[3]) && same_reach(&parts[0], &parts[2]));
        assert!(!same_reach(&parts[1], &parts[4]) && !same_reach(&parts[0], &parts[1]), "moved by a point, or another kind");
        for q in [pos2(77.5, 115.0), pos2(145.0, 100.0), pos2(100.0, 70.0)] {
            assert_eq!(part_at(&parts, q).map(|p| p.layer), Some(LayerId(1)), "the first ring at {q:?}");
        }
        assert_eq!(part_at(&parts, pos2(171.0, 100.0)).map(|p| p.layer), Some(LayerId(1)), "the first handle");
    }
}
