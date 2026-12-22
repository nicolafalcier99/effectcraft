//! Projects saved before the renderer changed what the same values draw
//! ([`effectcraft_project::PICTURE_RULES`]) keep the picture they had. What has a setting for it
//! is set so that it draws as before; what has none is listed, for the person to check.

use std::sync::Arc;

use effectcraft_keyframe::Value;
use effectcraft_project::{ItemId, ItemKind, Layer, LayerSource, Node, Project, PropGroup, Property};

/// What [`keep_earlier_look`] could not keep, or changed a setting for (names of layers and comps).
#[derive(Debug, Default)]
pub(super) struct EarlierLook {
    /// Text on a clockwise loop whose Reverse Path has an expression: it changes sides.
    turned_text: Vec<String>,
    /// Shape layers whose Composite was set to Above, which had no effect: now Below.
    composite: Vec<String>,
    /// Comps with a precomp whose layers' motion blur goes on or off.
    nested_blur: Vec<String>,
}

impl EarlierLook {
    /// What to tell the person. `nested_switches`: Switches Affect Nested Comps is on; without it
    /// a nested comp's motion blur is its own, as before.
    pub(super) fn messages(&self, nested_switches: bool) -> Vec<String> {
        let names = |v: &[String]| {
            let more = v.len().saturating_sub(3);
            let shown = v.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            if more > 0 { format!("{shown} and {more} more") } else { shown }
        };
        let mut out = vec![];
        if nested_switches && !self.nested_blur.is_empty() {
            out.push(format!(
                "Motion blur of layers in a nested composition now follows the Motion Blur switch of the composition it is in: check {}",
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

/// The comps with a precomp whose layers' motion blur changes: they followed their own comp's
/// switch and the precomp layer's, and now follow the switch of the comp the precomp is in.
fn nested_blur_changes(p: &Project) -> Vec<String> {
    let blurs = |l: &Layer| l.switches.video && l.switches.motion_blur && l.source.is_av();
    let changes = |inner: ItemId, precomp: &Layer, now: bool| {
        p.comp(inner).is_some_and(|c| (c.enable_motion_blur && precomp.switches.motion_blur) != now && c.layers.iter().any(blurs))
    };
    p.comps()
        .filter(|(_, c)| c.layers.iter().any(|l| matches!(l.source, LayerSource::Comp { item } if l.switches.video && changes(item, l, c.enable_motion_blur))))
        .filter_map(|(id, _)| p.item(*id).map(|i| i.name.clone()))
        .collect()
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
