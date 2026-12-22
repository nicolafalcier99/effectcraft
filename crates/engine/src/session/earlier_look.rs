//! Projects saved before the renderer changed what the same values draw
//! ([`effectcraft_project::PICTURE_RULES`]) keep the picture they had. What has a setting for it
//! is set so that it draws as before; what has none is listed, for the person to check.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use effectcraft_keyframe::Value;
use effectcraft_project::{Comp, GroupKind, ItemId, ItemKind, Layer, LayerId, LayerSource, MaskMotionBlur, Node, Project, PropGroup, Property};

/// What [`keep_earlier_look`] could not keep, or changed a setting for (names of layers and comps).
#[derive(Debug, Default)]
pub(super) struct EarlierLook {
    /// Text on a clockwise loop whose Reverse Path has an expression: it changes sides.
    turned_text: Vec<String>,
    /// Shape layers whose Composite was set to Above, which had no effect: now Below.
    composite: Vec<String>,
    /// Comps with a nested comp, at any depth, whose layers' motion blur goes on or off.
    nested_blur: Vec<String>,
}

impl EarlierLook {
    /// What to tell the person. `nested_switches`: Switches Affect Nested Comps is on; without it
    /// a nested comp's motion blur is its own, as before. `names` writes a list of them:
    /// [`first_names`] or [`all_names`].
    pub(super) fn messages(&self, nested_switches: bool, names: fn(&[String]) -> String) -> Vec<String> {
        let mut out = vec![];
        if nested_switches && !self.nested_blur.is_empty() {
            out.push(format!(
                "Motion blur of layers in a nested composition now follows the Motion Blur switch of the outermost composition it is in: check {}",
                names(&self.nested_blur)
            ));
        }
        if !self.turned_text.is_empty() {
            out.push(format!(
                "Text on a closed clockwise path now runs inside it, and Reverse Path takes it outside: check the Reverse Path expression of {}",
                names(&self.turned_text)
            ));
        }
        if !self.composite.is_empty() {
            out.push(format!(
                "Composite of fills and strokes had no effect in the version that saved this project and now has: set to Below to keep the picture on {}",
                names(&self.composite)
            ));
        }
        out
    }
}

/// The first names of `v`, and how many more there are.
pub(super) fn first_names(v: &[String]) -> String {
    let more = v.len().saturating_sub(3);
    let shown = v.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if more > 0 { format!("{shown} and {more} more") } else { shown }
}

pub(super) fn all_names(v: &[String]) -> String {
    v.join(", ")
}

/// Make a project from before [`effectcraft_project::PICTURE_RULES`] draw as it did, and stamp it.
/// A project that is up to date is left as it is.
pub(super) fn keep_earlier_look(p: &mut Project) -> EarlierLook {
    let mut look = EarlierLook::default();
    if p.picture_rules >= effectcraft_project::PICTURE_RULES {
        return look;
    }
    p.picture_rules = effectcraft_project::PICTURE_RULES;
    look.nested_blur = nested_blur_changes(p);
    for it in p.items.values_mut() {
        let ItemKind::Comp(c) = &mut it.kind else { continue };
        for l in &mut Arc::make_mut(c).layers {
            if matches!(l.source, LayerSource::Shape) {
                l.switches.layer_space_effects = l.effects().is_some_and(|fx| fx.groups().next().is_some());
                if l.props.sub_mut("contents").is_some_and(paints_below) {
                    look.composite.push(l.name.clone());
                }
            }
            if matches!(l.source, LayerSource::Text) && !keep_path_direction(l) {
                look.turned_text.push(l.name.clone());
            }
        }
    }
    look
}

/// A comp drawn inside another, for the motion blur of its layers.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Nested {
    comp: ItemId,
    /// The Motion Blur switch is on for every precomp layer it is drawn through.
    through: bool,
    /// Enable Motion Blur of the outermost comp.
    outermost: bool,
}

/// The comps with a nested comp, at any depth, whose layers' motion blur changes: they followed
/// their own comp's switch and those of all precomp layers above, and now follow the switch of the
/// outermost comp.
fn nested_blur_changes(p: &Project) -> Vec<String> {
    let blurs = |l: &Layer| l.source.is_av() && (l.switches.motion_blur || has_blurred_mask(l));
    // Where each comp is nested, and whether that precomp layer's Motion Blur switch is on.
    let mut nested_in: HashMap<ItemId, HashSet<(ItemId, bool)>> = HashMap::new();
    let mut todo = vec![];
    for (id, c) in p.comps() {
        let drawn = drawn_layers(c);
        let mut drawn = c.layers.iter().filter(|l| drawn.contains(&l.id));
        for l in drawn.clone() {
            if let LayerSource::Comp { item } = l.source {
                nested_in.entry(item).or_default().insert((*id, l.switches.motion_blur));
            }
        }
        if drawn.any(blurs) {
            let cases = [(false, false), (false, true), (true, false), (true, true)];
            todo.extend(
                cases
                    .map(|(through, outermost)| Nested { comp: *id, through, outermost })
                    .into_iter()
                    .filter(|n| (c.enable_motion_blur && n.through) != n.outermost),
            );
        }
    }
    // From the comps with a layer that changes outwards, each case once: a damaged project may
    // nest a comp in itself, and a comp may be reached on many paths.
    let mut changes = HashSet::new();
    while let Some(n) = todo.pop() {
        if !changes.insert(n) {
            continue;
        }
        for (comp, switch) in nested_in.get(&n.comp).into_iter().flatten() {
            todo.extend([false, true].into_iter().filter(|above| (*above && *switch) == n.through).map(|through| Nested { comp: *comp, through, ..n }));
        }
    }
    p.comps()
        .filter(|(id, c)| changes.contains(&Nested { comp: **id, through: true, outermost: c.enable_motion_blur }))
        .filter_map(|(id, _)| p.item(*id).map(|i| i.name.clone()))
        .collect()
}

/// The layers of a comp that may be in its picture: those with their eye on, the track mattes of
/// these (choosing a matte turns its eye off), and the layers that any of them picks in an effect.
fn drawn_layers(c: &Comp) -> HashSet<LayerId> {
    let visible = c.layers.iter().filter(|l| l.switches.video);
    let mut todo: Vec<LayerId> = visible.flat_map(|l| std::iter::once(l.id).chain(l.track_matte.map(|m| m.layer))).collect();
    let mut drawn = HashSet::new();
    while let Some(id) = todo.pop() {
        if drawn.insert(id)
            && let Some(l) = c.layer(id)
        {
            todo.extend(l.picked_layers());
        }
    }
    drawn
}

/// Whether the layer has a moving mask with Motion Blur On, which blurs without the layer's switch.
fn has_blurred_mask(l: &Layer) -> bool {
    l.masks().is_some_and(|masks| {
        masks.groups().any(|m| {
            matches!(m.kind, GroupKind::Mask { motion_blur: MaskMotionBlur::On, .. })
                && m.get("path").is_some_and(|path| path.keys.len() > 1 || path.has_expression())
        })
    })
}

/// Set the Composite of every paint in a Contents tree to Below, as all were drawn. Returns
/// whether one was not.
fn paints_below(contents: &mut PropGroup) -> bool {
    let mut changed = false;
    let mut todo = vec![contents];
    while let Some(group) = todo.pop() {
        for n in &mut group.children {
            let Node::Group(g) = n else { continue };
            if matches!(g.match_id.as_str(), "fill" | "stroke" | "gstroke")
                && let Some(p) = g.get_mut("composite")
                && (p.value != Value::Enum(0) || !p.keys.is_empty() || p.expr.is_some())
            {
                p.value = Value::Enum(0);
                p.keys.clear();
                p.expr = None;
                changed = true;
            }
            todo.push(g);
        }
    }
    changed
}

/// Turn Reverse Path of text on a closed clockwise path over: such a path is now travelled the
/// other way round. Returns false when an expression sets it, which can't be turned.
fn keep_path_direction(l: &mut Layer) -> bool {
    fn first(p: &Property) -> &Value {
        p.keys.first().map_or(&p.value, |k| &k.value)
    }
    let clockwise = || {
        let Value::Enum(mask) = first(l.props.prop("text/pathOptions/path")?) else { return None };
        let mask = l.masks()?.groups().nth((*mask as usize).checked_sub(1)?)?;
        let Value::Path(path) = first(mask.get("path")?) else { return None };
        Some(effectcraft_render::text::is_clockwise_loop(path))
    };
    if clockwise() != Some(true) {
        return true;
    }
    let Some(reverse) = l.props.prop_mut("text/pathOptions/reversePath") else { return true };
    for v in std::iter::once(&mut reverse.value).chain(reverse.keys.iter_mut().map(|k| &mut k.value)) {
        *v = Value::Bool(!v.as_bool());
    }
    reverse.expr.as_ref().is_none_or(|e| !e.enabled)
}
