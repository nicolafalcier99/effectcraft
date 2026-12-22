//! Projects saved before the renderer changed what the same values draw open with the picture
//! they had: effects on moved shape layers, text on a clockwise loop, Composite of shape paints.
//! Nested motion blur, which can't be kept, is told.

use effectcraft_keyframe::{Keyframe, ShapePath, Value as KV};
use effectcraft_project::build::{self, Ids};
use effectcraft_project::{Expression, GroupKind, ItemId, Layer, LayerId, LayerSource, MaskMode, MaskMotionBlur, Project, PropGroup};
use effectcraft_render::{Image, render_frame};
use effectcraft_time::Tick;
use serde_json::json;

use crate::{Event, Session};

/// A comp of `size` in a session, active.
fn session(size: [u32; 2]) -> (Session, ItemId) {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "Main", "width": size[0], "height": size[1], "frameRate": 30, "duration": 2})).unwrap();
    let cid = s.active_comp_id().unwrap();
    (s, cid)
}

fn project(s: &mut Session) -> &mut Project {
    std::sync::Arc::make_mut(&mut s.project)
}

/// Add a layer of `source`, set up by `with`.
fn add(s: &mut Session, cid: ItemId, source: LayerSource, with: impl FnOnce(&mut Ids, &mut Layer)) -> LayerId {
    let p = project(s);
    let comp = p.comp(cid).unwrap().clone();
    let mut l = build::layer(p, &comp, "Layer", source, (comp.width, comp.height), None);
    with(&mut Ids(&mut p.next_id), &mut l);
    let id = l.id;
    p.comp_mut(cid).unwrap().layers.push(l);
    id
}

fn contents(ids: &mut Ids, l: &mut Layer, size: [f64; 2], paints: impl FnOnce(&mut Ids) -> Vec<PropGroup>) {
    let mut items = vec![build::shape_rect(ids, size, [0.0; 2], 0.0)];
    items.extend(paints(ids));
    let group = build::shape_group(ids, "Rectangle", items);
    l.props.sub_mut("contents").unwrap().children.push(group.into());
}

fn layer(s: &Session, cid: ItemId, id: LayerId) -> &Layer {
    s.project.comp(cid).unwrap().layer(id).unwrap()
}

/// The project file of `s` as `version` wrote it, before files said how they are drawn.
fn saved_by(s: &Session, version: &str) -> String {
    let mut v: serde_json::Value = serde_json::from_str(&s.project.to_file_json().unwrap()).unwrap();
    v["savedBy"] = json!(version);
    v.as_object_mut().unwrap().remove("picture_rules");
    v.to_string()
}

/// `text` opened with File > Open, and what the person was told.
fn open(name: &str, text: &str) -> (Session, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("ec-earlier-look-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Old.ecproj");
    std::fs::write(&path, text).unwrap();
    let mut s = Session::default();
    s.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let told = told(&mut s);
    (s, told)
}

fn told(s: &mut Session) -> Vec<String> {
    s.drain_events().into_iter().filter_map(|e| if let Event::Notice { message } = e { Some(message) } else { None }).collect()
}

fn picture(s: &Session, cid: ItemId) -> Image {
    render_frame(&s.project, cid, Tick::ZERO, 1.0)
}

fn close(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 2e-3)
}

/// A shape with a ramp down the comp's height, moved 20 px down.
fn moved_shape_with_a_ramp() -> (Session, ItemId, LayerId) {
    let (mut s, cid) = session([200, 100]);
    let id = add(&mut s, cid, LayerSource::Shape, |ids, l| {
        contents(ids, l, [60.0, 40.0], |ids| vec![build::shape_fill(ids, [1.0; 4])]);
        let ramp = effectcraft_effects::find("ec.generate.gradientramp").unwrap();
        l.props.sub_mut("effects").unwrap().children.push(effectcraft_effects::instantiate(ramp, ids, ramp.name, [200.0, 100.0]).into());
        l.props.prop_mut("transform/position").unwrap().value = KV::Vec3([100.0, 70.0, 0.0]);
    });
    (s, cid, id)
}

#[test]
fn effects_of_a_shape_saved_before_0_27_still_move_with_it() {
    let (s, cid, id) = moved_shape_with_a_ramp();
    // At the comp's centre both ways of drawing agree: 20 px down it is that picture, moved.
    let mut centred = s.project.as_ref().clone();
    centred.comp_mut(cid).unwrap().layer_mut(id).unwrap().props.prop_mut("transform/position").unwrap().value = KV::Vec3([100.0, 50.0, 0.0]);
    let centred = render_frame(&centred, cid, Tick::ZERO, 1.0);
    let moves_along = |img: &Image| (-15..15).all(|y| close(img.get(100, 70 + y), centred.get(100, 50 + y)));

    let (now, _) = open("ramp-now", &saved_by(&s, "0.27.0"));
    assert!(!moves_along(&picture(&now, cid)), "a newer file's ramp stays in the comp");
    let (old, _) = open("ramp-old", &saved_by(&s, "0.26.0"));
    assert!(moves_along(&picture(&old, cid)), "the older file's ramp moves with the shape");
    // Saved by this version and opened again: the same picture.
    let (again, _) = open("ramp-again", &old.project.to_file_json().unwrap());
    assert!(moves_along(&picture(&again, cid)));
    // A worker is handed the project as plain JSON.
    let worker = Project::from_json(&old.project.to_json()).unwrap();
    assert!(moves_along(&render_frame(&worker, cid, Tick::ZERO, 1.0)));
}

#[test]
fn effects_in_layer_space_is_a_switch_of_shape_layers() {
    let (s, cid, id) = moved_shape_with_a_ramp();
    let (mut old, _) = open("switch", &saved_by(&s, "0.26.0"));
    let before = picture(&old, cid);
    let now = picture(&s, cid);
    let set = |s: &mut Session, layer: LayerId| s.execute("layer.setSwitch", json!({"layers": [layer.0], "switch": "layerSpaceEffects", "value": false}));
    set(&mut old, id).unwrap();
    let img = picture(&old, cid);
    assert!(img.data != before.data && img.data == now.data, "switched off, the effects are drawn in the comp");
    let solid = old.execute("layer.newSolid", json!({"name": "Solid"})).unwrap()["layer"].as_u64().unwrap();
    assert!(set(&mut old, LayerId(solid)).is_err(), "a solid has no such switch");
}

#[test]
fn an_imported_older_project_keeps_its_picture_too() {
    let (s, _, _) = moved_shape_with_a_ramp();
    let dir = std::env::temp_dir().join(format!("ec-earlier-look-{}-import", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Old.ecproj");
    std::fs::write(&path, saved_by(&s, "0.26.0")).unwrap();
    let mut into = Session::default();
    let r = into.execute("file.importProject", json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let comp = into.project.comp(ItemId(r["primaryComp"].as_u64().unwrap())).unwrap();
    assert!(comp.layers[0].switches.layer_space_effects, "{r}");
}

#[test]
fn text_saved_before_0_27_stays_on_its_side_of_a_closed_path() {
    let centre = [100.0, 100.0];
    let ring = |turn: f64| -> ShapePath {
        let vertices: Vec<[f64; 2]> = (0..32)
            .map(|k| {
                let a = turn * f64::from(k) * std::f64::consts::TAU / 32.0;
                [centre[0] + 60.0 * a.sin(), centre[1] - 60.0 * a.cos()]
            })
            .collect();
        let n = vertices.len();
        ShapePath { vertices, in_tangents: vec![[0.0; 2]; n], out_tangents: vec![[0.0; 2]; n], closed: true, feather: Vec::new() }
    };
    for (turn, flips) in [(1.0, true), (-1.0, false)] {
        let (mut s, cid) = session([200, 200]);
        let id = add(&mut s, cid, LayerSource::Text, |ids, l| {
            l.props.sub_mut("masks").unwrap().children.push(build::mask(ids, "Mask 1", ring(turn), MaskMode::None, [255, 255, 0]).into());
            l.props.prop_mut("text/pathOptions/path").unwrap().value = KV::Enum(1);
            let reverse = l.props.prop_mut("text/pathOptions/reversePath").unwrap();
            reverse.keys = vec![Keyframe::new(Tick::ZERO, KV::Bool(false)).hold(), Keyframe::new(Tick::from_seconds_f64(1.0), KV::Bool(true)).hold()];
        });
        let reversed = |s: &Session| {
            let p = layer(s, cid, id).props.prop("text/pathOptions/reversePath").unwrap();
            (p.value.as_bool(), p.keys.iter().map(|k| k.value.as_bool()).collect::<Vec<_>>())
        };
        let (now, _) = open(&format!("path-now-{turn}"), &saved_by(&s, "0.27.0"));
        assert_eq!(reversed(&now), (false, vec![false, true]), "a newer file is left as it is");
        let (old, _) = open(&format!("path-old-{turn}"), &saved_by(&s, "0.26.0"));
        assert_eq!(reversed(&old), (flips, vec![flips, !flips]), "drawn direction {turn}");
        let (again, _) = open(&format!("path-again-{turn}"), &old.project.to_file_json().unwrap());
        assert_eq!(reversed(&again), reversed(&old), "not turned twice");
    }
}

#[test]
fn paints_saved_before_0_27_keep_their_order() {
    let green = [0.0, 1.0, 0.0, 1.0];
    let (mut s, cid) = session([200, 100]);
    let id = add(&mut s, cid, LayerSource::Shape, |ids, l| {
        contents(ids, l, [80.0, 40.0], |ids| {
            let mut fill = build::shape_fill(ids, [1.0, 0.0, 0.0, 1.0]);
            fill.get_mut("composite").unwrap().value = KV::Enum(1);
            vec![build::shape_stroke(ids, green, 10.0), fill]
        });
    });
    // 2 px inside the rectangle's edge, under the inner half of the stroke
    let edge = |s: &Session| picture(s, cid).get(62, 50);
    let (now, _) = open("composite-now", &saved_by(&s, "0.27.0"));
    assert!(edge(&now)[0] > 0.9, "Above puts the fill over the stroke");
    let (old, told) = open("composite-old", &saved_by(&s, "0.26.0"));
    assert!(edge(&old)[1] > 0.9 && edge(&old)[0] < 0.1, "the stroke stays on top: {:?}", edge(&old));
    assert!(told.iter().any(|m| m.contains("Composite") && m.contains(&layer(&s, cid, id).name)), "{told:?}");
}

/// Comps nested in each other, outermost first (`Outer`, then `Comp 1` and so on): whether each has
/// Enable Motion Blur on, and the Motion Blur switch of each one's layer. The innermost comp's
/// layer is a shape, the others' the next comp.
fn nested(comps: &[(bool, bool)]) -> Session {
    let mut s = Session::default();
    let mut inside = None;
    for (depth, (enabled, switch)) in comps.iter().enumerate().rev() {
        let name = if depth == 0 { "Outer".to_owned() } else { format!("Comp {depth}") };
        s.execute("comp.new", json!({"name": name, "width": 100, "height": 100, "frameRate": 30, "duration": 2})).unwrap();
        let cid = s.active_comp_id().unwrap();
        let source = inside.map_or(LayerSource::Shape, |item| LayerSource::Comp { item });
        add(&mut s, cid, source, |_, l| l.switches.motion_blur = *switch);
        project(&mut s).comp_mut(cid).unwrap().enable_motion_blur = *enabled;
        inside = Some(cid);
    }
    s
}

#[test]
fn nested_motion_blur_that_changes_is_told_once() {
    let tells = |told: &[String]| told.iter().any(|m| m.contains("Motion blur") && m.contains("Outer"));
    let (on, off) = (true, false);
    let cases: [(&[(bool, bool)], bool); 9] = [
        (&[(on, on), (off, on)], true),
        (&[(on, off), (on, on)], true),
        (&[(off, on), (on, on)], true),
        (&[(on, on), (on, on)], false),
        (&[(off, on), (off, on)], false),
        // Two levels down: the comp between them looks the same, alone and in `Outer`.
        (&[(on, off), (off, off), (on, on)], true),
        (&[(off, on), (on, off), (off, on)], false),
        (&[(on, on), (off, on), (on, on)], true),
        (&[(on, on), (on, on), (on, off)], false),
    ];
    for (i, (comps, changes)) in cases.into_iter().enumerate() {
        let s = nested(comps);
        let (old, told) = open(&format!("blur-old-{i}"), &saved_by(&s, "0.26.0"));
        assert_eq!(tells(&told), changes, "(Enable Motion Blur, the layer's switch) {comps:?}: {told:?}");
        let (_, told) = open(&format!("blur-again-{i}"), &old.project.to_file_json().unwrap());
        assert!(!tells(&told), "saved by this version: {told:?}");
    }
}

/// A layer whose eye is off is still drawn when another one uses it, and a mask's own Motion Blur
/// needs no switch: the notice comes exactly when the picture changes.
#[test]
fn nested_motion_blur_of_hidden_layers_and_masks_is_told() {
    let moving = |a: KV, b: KV| vec![Keyframe::new(Tick::ZERO, a), Keyframe::new(Tick::from_seconds_f64(0.1), b)];
    let edge = |x: f64| -> KV {
        let vertices = vec![[x, -200.0], [300.0, -200.0], [300.0, 200.0], [x, 200.0]];
        KV::Path(ShapePath { vertices, in_tangents: vec![[0.0; 2]; 4], out_tangents: vec![[0.0; 2]; 4], closed: true, feather: Vec::new() })
    };
    let still = |ids: &mut Ids, l: &mut Layer| contents(ids, l, [400.0, 400.0], |ids| vec![build::shape_fill(ids, [1.0; 4])]);
    let slides = |ids: &mut Ids, l: &mut Layer| {
        contents(ids, l, [40.0, 40.0], |ids| vec![build::shape_fill(ids, [1.0; 4])]);
        l.props.prop_mut("transform/position").unwrap().keys = moving(KV::Vec3([20.0, 50.0, 0.0]), KV::Vec3([80.0, 50.0, 0.0]));
        l.switches.motion_blur = true;
    };
    let masked = |moves: bool, blur: MaskMotionBlur| {
        move |ids: &mut Ids, l: &mut Layer| {
            still(ids, l);
            let mut mask = build::mask(ids, "Mask 1", ShapePath::default(), MaskMode::Add, [255, 255, 0]);
            let path = mask.get_mut("path").unwrap();
            path.value = edge(20.0);
            path.keys = if moves { moving(edge(20.0), edge(80.0)) } else { vec![] };
            if let GroupKind::Mask { motion_blur, .. } = &mut mask.kind {
                *motion_blur = blur;
            }
            l.props.sub_mut("masks").unwrap().children.push(mask.into());
        }
    };
    let hidden = |s: &mut Session, cid: ItemId, id: LayerId| project(s).comp_mut(cid).unwrap().layer_mut(id).unwrap().switches.video = false;
    let matte_of_a_still_layer = |s: &mut Session, cid: ItemId, matte: LayerId| {
        let filled = add(s, cid, LayerSource::Shape, still);
        s.execute("comp.open", json!({"comp": cid.0})).unwrap();
        s.execute("layer.setTrackMatte", json!({"layers": [filled.0], "matte": matte.0})).unwrap();
        assert!(!layer(s, cid, matte).switches.video, "choosing a matte hides it");
    };
    let read_by_an_effect = |s: &mut Session, cid: ItemId, read: LayerId| {
        hidden(s, cid, read);
        add(s, cid, LayerSource::Shape, |ids, l| {
            still(ids, l);
            let spec = effectcraft_effects::find("ec.channel.setmatte").unwrap();
            let mut fx = effectcraft_effects::instantiate(spec, ids, spec.name, [100.0, 100.0]);
            fx.get_mut("takeMatteFromLayer").unwrap().value = KV::Layer(Some(read.0));
            l.props.sub_mut("effects").unwrap().children.push(fx.into());
        });
    };
    // What is in the nested comp, or (last) how it is nested. Motion blur is on in `Outer` only.
    type Setup<'a> = &'a dyn Fn(&mut Session, ItemId, ItemId, LayerId);
    let cases: [(&str, bool, Setup); 8] = [
        ("a hidden layer", false, &|s, _, inner, _| {
            let id = add(s, inner, LayerSource::Shape, slides);
            hidden(s, inner, id);
        }),
        ("a hidden matte", true, &|s, _, inner, _| {
            let id = add(s, inner, LayerSource::Shape, slides);
            matte_of_a_still_layer(s, inner, id);
        }),
        ("a mask that blurs", true, &|s, _, inner, _| {
            add(s, inner, LayerSource::Shape, masked(true, MaskMotionBlur::On));
        }),
        ("a mask that stands still", false, &|s, _, inner, _| {
            add(s, inner, LayerSource::Shape, masked(false, MaskMotionBlur::On));
        }),
        ("a mask as its layer, which has the switch off", false, &|s, _, inner, _| {
            add(s, inner, LayerSource::Shape, masked(true, MaskMotionBlur::SameAsLayer));
        }),
        ("a hidden layer with a mask that blurs, read by an effect", true, &|s, _, inner, _| {
            let id = add(s, inner, LayerSource::Shape, masked(true, MaskMotionBlur::On));
            read_by_an_effect(s, inner, id);
        }),
        ("a hidden nested comp", false, &|s, outer, inner, precomp| {
            add(s, inner, LayerSource::Shape, slides);
            hidden(s, outer, precomp);
        }),
        ("a nested comp as a matte", true, &|s, outer, inner, precomp| {
            add(s, inner, LayerSource::Shape, slides);
            matte_of_a_still_layer(s, outer, precomp);
        }),
    ];
    for (i, (what, changes, set_up)) in cases.into_iter().enumerate() {
        let mut s = nested(&[(true, true), (false, false)]);
        let outer = s.active_comp_id().unwrap();
        let precomp = s.active_comp().unwrap().layers[0].clone();
        let LayerSource::Comp { item: inner } = precomp.source else { panic!("{:?}", precomp.source) };
        set_up(&mut s, outer, inner, precomp.id);
        // With the switch of `Outer` off nothing is blurred: the picture of the older version.
        let mut sharp = s.project.as_ref().clone();
        sharp.comp_mut(outer).unwrap().enable_motion_blur = false;
        let sharp = render_frame(&sharp, outer, Tick::from_seconds_f64(0.05), 1.0);
        let now = render_frame(&s.project, outer, Tick::from_seconds_f64(0.05), 1.0);
        assert_eq!(now.data != sharp.data, changes, "{what}: the picture");
        let (_, told) = open(&format!("blur-hidden-{i}"), &saved_by(&s, "0.26.0"));
        assert_eq!(told.iter().any(|m| m.contains("Motion blur") && m.contains("Outer")), changes, "{what}: {told:?}");
    }
}

/// The notice is said once, so what it leaves out must be somewhere.
#[test]
fn every_changed_comp_is_named_in_the_log_and_by_the_import() {
    crate::logging::install();
    let mut s = nested(&[(true, true), (false, true)]);
    let inner = s.active_comp().unwrap().layers[0].source.item().unwrap();
    let mut comps = vec!["Outer".to_owned()];
    for k in 2..7 {
        let name = format!("Full List {k}");
        s.execute("comp.new", json!({"name": name, "width": 100, "height": 100, "frameRate": 30, "duration": 2})).unwrap();
        let cid = s.active_comp_id().unwrap();
        add(&mut s, cid, LayerSource::Comp { item: inner }, |_, l| l.switches.motion_blur = true);
        project(&mut s).comp_mut(cid).unwrap().enable_motion_blur = true;
        comps.push(name);
    }
    let names_all = |text: &str| comps.iter().all(|name| text.contains(name));
    let text = saved_by(&s, "0.26.0");
    let (_, told) = open("full-list", &text);
    let logged = crate::logging::recent();
    assert!(logged.iter().any(|line| line.contains("Motion blur") && names_all(line)), "{logged:?}");
    assert!(
        told.iter().any(|m| m.contains("Motion blur") && !names_all(m) && m.contains("Reveal Logging File")),
        "short, and says where the rest is: {told:?}"
    );

    let dir = std::env::temp_dir().join(format!("ec-earlier-look-{}-import-list", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Old.ecproj");
    std::fs::write(&path, text).unwrap();
    let r = Session::default().execute("file.importProject", json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| names_all(w.as_str().unwrap())), "{r}");
}

/// A template is a project too, saved without the version that wrote it.
#[test]
fn a_template_of_an_older_version_tells_what_changed_when_it_is_used() {
    let mut s = nested(&[(true, true), (false, true)]);
    let outer = s.active_comp_id().unwrap();
    let precomp = s.active_comp().unwrap().layers[0].id;
    s.execute("essential.addProperty", json!({"layer": precomp.0, "path": "transform/opacity"})).unwrap();
    let dir = std::env::temp_dir().join(format!("ec-earlier-look-{}-template", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Old.ectemplate").to_string_lossy().into_owned();
    s.execute("essential.exportTemplate", json!({"comp": outer.0, "path": path})).unwrap();
    let use_it = |command: &str| {
        let mut into = Session::default();
        into.execute(command, json!({"path": path})).unwrap();
        told(&mut into).iter().any(|m| m.contains("Motion blur") && m.contains("Outer"))
    };
    for command in ["templates.create", "essential.importTemplate"] {
        assert!(!use_it(command), "{command}: a template of this version is up to date");
    }
    let mut entries = effectcraft_lottie::zip::read_stored(&std::fs::read(&path).unwrap());
    let project = &mut entries.iter_mut().find(|(name, _)| name == "project.ecproj").unwrap().1;
    let mut old: serde_json::Value = serde_json::from_slice(project).unwrap();
    old.as_object_mut().unwrap().remove("picture_rules").unwrap();
    *project = old.to_string().into_bytes();
    std::fs::write(&path, effectcraft_lottie::zip::store(&entries)).unwrap();
    for command in ["templates.create", "essential.importTemplate"] {
        assert!(use_it(command), "{command}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_imported_older_project_tells_what_changed() {
    let dir = std::env::temp_dir().join(format!("ec-earlier-look-{}-import-told", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Old.ecproj");
    std::fs::write(&path, saved_by(&nested(&[(true, true), (false, true)]), "0.26.0")).unwrap();
    let mut into = Session::default();
    let r = into.execute("file.importProject", json!({"path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    let warned = r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("Outer"));
    assert!(warned && told(&mut into).iter().any(|m| m.contains("Motion blur") && m.contains("Outer")), "{r}");
}

#[test]
fn a_reverse_path_expression_that_cannot_be_turned_is_told() {
    let (mut s, cid) = session([200, 200]);
    let square = [[50.0, 50.0], [150.0, 50.0], [150.0, 150.0], [50.0, 150.0]];
    let ring = ShapePath { vertices: square.to_vec(), in_tangents: vec![[0.0; 2]; 4], out_tangents: vec![[0.0; 2]; 4], closed: true, feather: Vec::new() };
    let id = add(&mut s, cid, LayerSource::Text, |ids, l| {
        l.props.sub_mut("masks").unwrap().children.push(build::mask(ids, "Mask 1", ring, MaskMode::None, [255, 255, 0]).into());
        l.props.prop_mut("text/pathOptions/path").unwrap().value = KV::Enum(1);
        l.props.prop_mut("text/pathOptions/reversePath").unwrap().expr = Some(Expression { text: "time > 1".into(), enabled: true });
    });
    let (_, told) = open("path-expr", &saved_by(&s, "0.26.0"));
    assert!(told.iter().any(|m| m.contains("Reverse Path") && m.contains(&layer(&s, cid, id).name)), "{told:?}");
}
