//! Craft Link, the receiving side: linked footage put into a composition as layers.
//!
//! - `link.placeLinked`: each item (FilmCraft sequences the Import FilmCraft Sequence dialog
//!   linked, after a FilmCraft project was dropped or pasted on a composition) becomes a layer of
//!   the composition, at the current time unless `time` says otherwise, as `layer.addItem` places
//!   it. The app runs it when that import is done; scripts and agents can run it after
//!   `link.importSequence` with its `items` and `existing`.

use serde_json::{Value, json};

use super::{CommandSpec, bad, comp_id, has_comp};
use crate::{Result, Session, cmd};

const PLACE: &str = "link.placeLinked";
/// The most items one call places (each is a layer made).
const MAX_ITEMS: usize = 500;

/// The item ids in `items` (numbers; a duplicate is placed once), in order.
fn items_p(p: &Value) -> Result<Vec<u64>> {
    let list = p.get("items").and_then(Value::as_array).ok_or_else(|| bad(PLACE, "missing `items` (item ids)"))?;
    let mut out: Vec<u64> = Vec::new();
    for v in list {
        let id = v.as_u64().ok_or_else(|| bad(PLACE, format!("`items` holds {v}, not an item id")))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    if out.is_empty() {
        return Err(bad(PLACE, "`items` is empty"));
    }
    if out.len() > MAX_ITEMS {
        return Err(bad(PLACE, format!("{} items are too many to place at once (at most {MAX_ITEMS})", out.len())));
    }
    Ok(out)
}

/// Put each item into the composition, the first on top, as `layer.addItem` does with the same
/// `time` and `position`. What could not be placed is reported per item; nothing placed at all
/// is an error.
fn place_linked(s: &mut Session, p: &Value) -> Result<Value> {
    let cid = comp_id(s, p)?;
    let items = items_p(p)?;
    // One undo step for all of them.
    super::app_more::grouped(s, "Place Linked Footage", |s| place_items(s, cid.0, &items, p))
}

fn place_items(s: &mut Session, comp: u64, items: &[u64], p: &Value) -> Result<Value> {
    let mut layers = Vec::new();
    let mut errors = Vec::new();
    // Added from the last to the first: each new layer goes on top, so the first item ends on top,
    // in the order the import listed them.
    for item in items.iter().rev() {
        let mut params = json!({"comp": comp, "item": item});
        for key in ["time", "position"] {
            if let Some(v) = p.get(key).filter(|v| !v.is_null()) {
                params[key] = v.clone();
            }
        }
        match s.execute("layer.addItem", params) {
            Ok(r) => layers.extend(r.get("layer").and_then(Value::as_u64)),
            Err(e) => errors.push(format!("item {item}: {e}")),
        }
    }
    if layers.is_empty() {
        return Err(bad(PLACE, format!("nothing could be placed: {}", errors.join("; "))));
    }
    layers.reverse();
    Ok(json!({"comp": comp, "layers": layers, "errors": errors}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "link.placeLinked",
        "Place Linked Footage",
        [],
        None,
        "{comp?, items: [item id], time?: seconds (default: the current time, or the composition's start with Settings ▸ General ▸ Create Layers at Composition Start Time), position?: [x, y]} — puts each item (Craft Link footage from link.importSequence's items and existing) into the composition (default: the active one) as a layer, the first on top; returns {comp, layers, errors}",
        has_comp,
        place_linked
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session with a composition `Main` (active) and two more compositions to place in it.
    fn session() -> (Session, u64, u64, u64) {
        let mut s = Session::default();
        s.execute("comp.new", json!({"name": "A", "width": 64, "height": 36, "duration": 2})).unwrap();
        let a = s.active_comp_id().unwrap().0;
        s.execute("comp.new", json!({"name": "B", "width": 64, "height": 36, "duration": 2})).unwrap();
        let b = s.active_comp_id().unwrap().0;
        s.execute("comp.new", json!({"name": "Main", "width": 64, "height": 36, "duration": 4})).unwrap();
        let main = s.active_comp_id().unwrap().0;
        (s, main, a, b)
    }

    fn layer_count(s: &Session, comp: u64) -> usize {
        s.project.comp(effectcraft_project::ItemId(comp)).map_or(0, |c| c.layers.len())
    }

    #[test]
    fn linked_items_become_layers_of_the_active_composition_once_each() {
        let (mut s, main, a, b) = session();
        let r = s.execute(PLACE, json!({"items": [a, b, a]})).unwrap();
        assert_eq!(r["comp"], json!(main));
        assert_eq!(r["layers"].as_array().map(Vec::len), Some(2));
        assert_eq!(layer_count(&s, main), 2);
        assert!(r["errors"].as_array().is_some_and(Vec::is_empty));
    }

    #[test]
    fn a_later_time_starts_the_layers_later() {
        let (mut s, main, a, _) = session();
        s.execute(PLACE, json!({"items": [a]})).unwrap();
        s.execute(PLACE, json!({"items": [a], "time": 1.0})).unwrap();
        let comp = s.project.comp(effectcraft_project::ItemId(main)).unwrap();
        let starts: Vec<_> = comp.layers.iter().map(|l| l.start_time).collect();
        assert_eq!(starts.len(), 2);
        assert_ne!(starts[0], starts[1]);
    }

    #[test]
    fn a_bad_list_or_nothing_placeable_is_an_error_and_a_partial_place_reports_the_rest() {
        let (mut s, main, a, _) = session();
        assert!(s.execute(PLACE, json!({})).is_err());
        assert!(s.execute(PLACE, json!({"items": []})).is_err());
        assert!(s.execute(PLACE, json!({"items": ["a"]})).is_err());
        // A composition cannot hold itself; an unknown item cannot be placed.
        assert!(s.execute(PLACE, json!({"items": [main, 99_999]})).is_err());
        assert_eq!(layer_count(&s, main), 0);
        let r = s.execute(PLACE, json!({"items": [a, 99_999]})).unwrap();
        assert_eq!(r["layers"].as_array().map(Vec::len), Some(1));
        assert_eq!(r["errors"].as_array().map(Vec::len), Some(1));
    }
}
