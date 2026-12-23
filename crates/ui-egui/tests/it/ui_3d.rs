use crate::gpu_test::RenderSerial;
use crate::support::settle;
use effectcraft_engine::Session;
use effectcraft_engine::render::three_d::View3D;
use effectcraft_ui_egui::EffectcraftApp;
use effectcraft_ui_egui::state::Tool;
use egui_kittest::Harness;
use serde_json::json;

fn app() -> EffectcraftApp {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s.execute("comp.open", json!({"comp": "3D Showcase"})).unwrap();
    s.execute("time.set", json!({"time": 5.0})).unwrap();
    EffectcraftApp::new(s)
}

#[test]
fn viewer_registers_3d_controls() {
    let mut h =
        Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(|_| app());
    settle(&mut h);
    h.step();
    let ids: Vec<String> = h.state().auto.previous.iter().chain(h.state().auto.elements.iter()).map(|e| e.id.clone()).collect();
    assert!(ids.iter().any(|i| i.starts_with("viewer.light.")), "light wireframe registered");
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    h.step();
    let ids: Vec<String> = h.state().auto.previous.iter().chain(h.state().auto.elements.iter()).map(|e| e.id.clone()).collect();
    assert!(ids.iter().any(|i| i.starts_with("viewer.camera.")), "camera wireframe registered");
}

/// Click the centre of the automation element `id`.
fn click_id(h: &mut Harness<'_, EffectcraftApp>, id: &str) {
    let [x, y, w, hh] = h.state().auto.find(id).unwrap_or_else(|| panic!("{id} is registered")).rect;
    let p = egui::pos2(x + w / 2.0, y + hh / 2.0);
    h.input_mut().events.push(egui::Event::PointerMoved(p));
    h.input_mut().events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
}

/// #307: the viewer's 3D Renderer menu shows the comp's renderer (it always read "Classic 3D")
/// and switches it, as After Effects' Composition panel does.
#[test]
fn renderer_menu_shows_and_switches_the_comp_renderer() {
    let mut h =
        Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(|_| app());
    h.state_mut().session.execute("comp.settings", json!({"renderer": "classic3D"})).unwrap();
    h.run_steps(3);
    let label = |h: &Harness<'_, EffectcraftApp>| h.state().auto.find("viewer.renderer3d").map(|e| e.label.clone());
    assert_eq!(label(&h).as_deref(), Some("Classic 3D"));
    click_id(&mut h, "viewer.renderer3d");
    click_id(&mut h, "viewer.renderer3dItem.1");
    h.run_steps(2);
    assert_eq!(label(&h).as_deref(), Some("Advanced 3D"));
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().session.active_comp().unwrap().renderer, effectcraft_engine::project::Renderer::Classic3D);
}

#[test]
fn camera_and_light_dialogs_create_layers() {
    let mut h =
        Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(|_| app());
    h.step();
    let ctx = h.ctx.clone();
    let n0 = h.state().session.active_comp().unwrap().layers.len();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "layer.newCamera", json!({})).unwrap();
    h.step();
    h.key_press(egui::Key::Enter);
    h.step();
    assert!(h.state().dialog.is_none());
    assert_eq!(h.state().session.active_comp().unwrap().layers.len(), n0 + 1);
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "layer.newLight", json!({})).unwrap();
    h.step();
    h.key_press(egui::Key::Enter);
    h.step();
    assert_eq!(h.state().session.active_comp().unwrap().layers.len(), n0 + 2);
}

/// MV.13: the 4-view layout as a person sees it, with AE + Blender keys: one pane on a saved
/// preset, one locked pane, and a selected 3D layer showing arrows, rings and scale handles.
#[test]
#[ignore = "renders with wgpu; run with --ignored (set EC_SNAPSHOT_DIR to keep PNGs)"]
fn four_views_look() {
    let _device = crate::gpu_test::lock();
    let dir = std::env::var("EC_SNAPSHOT_DIR").ok();
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s.execute("comp.open", json!({"comp": "3D Showcase"})).unwrap();
    s.execute("time.set", json!({"time": 5.0})).unwrap();
    s.execute("layer.select", json!({"layers": ["Card Blue"]})).unwrap();
    s.execute("view.layout", json!({"views": 4})).unwrap();
    s.execute("prefs.set", json!({"key": "threeD.navigation", "value": "aeBlender"})).unwrap();
    s.execute("camera.orbit", json!({"yaw": 25.0, "position": 1})).unwrap();
    s.execute("view.savePreset", json!({"name": "Hero", "position": 1})).unwrap();
    s.execute("view.lock", json!({"position": 2, "value": true})).unwrap();
    s.execute("view.activatePane", json!({"position": 0})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_pixels_per_point(1.0)
        .wgpu()
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    let img = h.render_serialized().expect("render");
    if let Some(d) = &dir {
        img.save(format!("{d}/ui3d_four_views.png")).unwrap();
    }
}

/// Settings ▸ 3D ▸ Extended Viewer: a custom 3D view renders the pasteboard around the comp
/// frame, and 3D layers reaching past the frame draw pixels there.
#[test]
fn extended_viewer_renders_past_the_comp_frame() {
    let mut h =
        Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(|_| app());
    h.state_mut().session.execute("view.3d.custom1", json!({})).unwrap();
    h.state_mut().ui.viewer.zoom = Some(0.15);
    settle(&mut h);
    assert_eq!(h.state_mut().session.execute("view.extendedViewer", json!({"value": true})).unwrap(), json!(true));
    h.step();
    settle(&mut h);
    h.step();
    settle(&mut h);
    let region = h.state().ui.viewer.extended.expect("extended region in a custom view");
    let (cw, ch) = {
        let c = h.state().session.active_comp().unwrap();
        (c.width as f64, c.height as f64)
    };
    assert!(region[0] < 0.0 && region[1] < 0.0 && region[0] + region[2] > cw && region[1] + region[3] > ch, "{region:?}");
    let img = h.state_mut().viewer_pixels().expect("frame");
    let s = img.size[0] as f64 / region[2];
    assert!((img.size[1] as f64 / region[3] - s).abs() < 0.05, "frame covers the region");
    let (fx0, fy0) = (-region[0] * s, -region[1] * s);
    let (fx1, fy1) = (fx0 + cw * s, fy0 + ch * s);
    let mut outside = 0;
    for y in 0..img.size[1] {
        for x in 0..img.size[0] {
            let (xf, yf) = (x as f64 + 0.5, y as f64 + 0.5);
            if (xf < fx0 - 1.0 || xf > fx1 + 1.0 || yf < fy0 - 1.0 || yf > fy1 + 1.0) && img.pixels[y * img.size[0] + x].a() > 0 {
                outside += 1;
            }
        }
    }
    assert!(outside > 50, "pixels drawn on the pasteboard: {outside}");
    h.state_mut().session.execute("view.3d.activeCamera", json!({})).unwrap();
    h.step();
    h.step();
    assert!(h.state().ui.viewer.extended.is_none());
}

/// #875: the Top / Front / Right views of a 4-view layout draw the camera wireframe (they drew
/// none, so moving the camera showed nothing there), and it follows the camera's Position.
#[test]
fn layout_views_draw_the_camera_and_follow_its_position() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let solid = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 200, "height": 200})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
    let cam = s.execute("layer.newCamera", json!({"position": [320, 180, -300], "poi": [320, 180, 0]})).unwrap()["layer"].as_u64().unwrap();
    s.execute("view.layout", json!({"views": 4})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    let centre = |h: &Harness<'_, EffectcraftApp>, view: &str| {
        let id = format!("viewer.view.{view}.camera.{cam}");
        let [x, y, w, hh] = h.state().auto.find(&id).unwrap_or_else(|| panic!("{id} is registered")).rect;
        (x + w / 2.0, y + hh / 2.0)
    };
    for v in ["top", "front", "right"] {
        centre(&h, v);
    }
    let before = centre(&h, "top");
    h.state_mut().session.execute("prop.set", json!({"layer": cam, "path": "transform/position", "value": [480, 180, -300]})).unwrap();
    settle(&mut h);
    let after = centre(&h, "top");
    assert!(after.0 - before.0 > 10.0, "the camera moves right in the Top view: {before:?} -> {after:?}");
    assert!((after.1 - before.1).abs() < 1.0, "{before:?} -> {after:?}");
}

/// A 4-view layout over a comp with a 3D solid and two cameras: "Wide" (lower, behind) and "Tele"
/// (on top, so the active one).
fn four_views() -> Harness<'static, EffectcraftApp> {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let solid = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 200, "height": 200})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
    s.execute("layer.newCamera", json!({"name": "Wide", "position": [320, 180, -800], "poi": [320, 180, 0]})).unwrap();
    s.execute("layer.newCamera", json!({"name": "Tele", "position": [320, 180, -300], "poi": [320, 180, 0]})).unwrap();
    s.execute("view.layout", json!({"views": 4})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    h
}

/// Click the row that reads `label` in the open view menu `menu` (its rows are `{menu}.item.<id>`).
fn click_row(h: &mut Harness<'_, EffectcraftApp>, menu: &str, label: &str) {
    let rows = h.state().auto.query(&format!("{menu}.item."));
    let id = rows.iter().find(|e| e.label == label).unwrap_or_else(|| panic!("{menu} lists {label}")).id.clone();
    click_id(h, &id);
}

#[test]
fn each_layout_pane_chooses_its_own_view() {
    let mut h = four_views();
    let present = |h: &Harness<'_, EffectcraftApp>, view: &str| h.state().auto.find(&format!("viewer.view.{view}")).is_some();
    // Whether the wireframe of camera layer `name` is drawn in `view` (`viewer.camera.<id>` for the main view).
    let drawn = |h: &Harness<'_, EffectcraftApp>, view: &str, name: &str| {
        let id = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.name == name).unwrap().id.0;
        let prefix = if view.is_empty() { "viewer.".to_string() } else { format!("viewer.view.{view}.") };
        h.state().auto.find(&format!("{prefix}camera.{id}")).is_some()
    };
    for p in 0..3 {
        assert!(h.state().auto.find(&format!("viewer.pane.{p}.view")).is_some(), "position {p} has a selector");
    }
    assert!(present(&h, "front") && drawn(&h, "front", "Wide") && drawn(&h, "front", "Tele"));
    // Pane 2 (the Front view) becomes the Left view.
    click_id(&mut h, "viewer.pane.1.view");
    click_id(&mut h, "viewer.pane.1.menu.flat");
    click_id(&mut h, "viewer.pane.1.menu.item.left");
    settle(&mut h);
    assert_eq!(h.state().auto.find("viewer.pane.1.view").unwrap().label, "View of pane");
    assert!(present(&h, "left") && drawn(&h, "left", "Wide") && drawn(&h, "left", "Tele"), "pane 2 shows the Left view with its wireframes");
    assert!(!present(&h, "front"), "pane 2 no longer shows Front");
    assert!(present(&h, "top") && present(&h, "right"), "the other panes keep their views");
    let cid = h.state().session.active_comp_id().unwrap();
    assert_eq!(h.state().session.state.views3d[&cid].pane(1), View3D::Left);
    // The first pane picks the lower, non-active camera by name from its view menu: it looks
    // through Wide, so it draws Tele's wireframe and not Wide's.
    click_id(&mut h, "viewer.pane.0.view");
    click_row(&mut h, "viewer.pane.0.menu", "Wide");
    settle(&mut h);
    assert_eq!(h.state().auto.find("viewer.view.activeCamera").unwrap().label, "Wide");
    assert!(drawn(&h, "activeCamera", "Tele") && !drawn(&h, "activeCamera", "Wide"));
    // The bottom bar's 3D View popup picks it for the main view and sends the layer.
    click_id(&mut h, "viewer.view3d");
    click_row(&mut h, "viewer.view3d", "Wide");
    settle(&mut h);
    let wide = h.state().session.active_comp().unwrap().layers.iter().find(|l| l.name == "Wide").unwrap().id;
    let main = h.state().session.state.views3d[&cid].active();
    assert_eq!(h.state().session.state.views3d[&cid].cameras.get(&main), Some(&wide));
    assert!(drawn(&h, "", "Tele") && !drawn(&h, "", "Wide"), "the main view looks through Wide");
    // The Active Camera view of a pane does not draw the camera it looks through.
    h.state_mut().session.execute("view.setPaneView", json!({"pane": 1, "view": "activeCamera"})).unwrap();
    settle(&mut h);
    assert!(present(&h, "activeCamera") && !drawn(&h, "activeCamera", "Tele"));
    assert!(!h.state().session.state.views3d[&cid].cameras.contains_key(&0));
}

fn drag(h: &mut Harness<'_, EffectcraftApp>, from: egui::Pos2, to: egui::Pos2) {
    h.event(egui::Event::PointerMoved(from));
    h.step();
    h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    for k in 1..=8 {
        h.event(egui::Event::PointerMoved(from + (to - from) * (k as f32 / 8.0)));
        h.step();
    }
    h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
}

/// A selected 3D solid (`w` x `h`) in an empty 640x360 comp seen by the default camera.
fn gizmo_harness(w: u32, h: u32) -> (Harness<'static, EffectcraftApp>, u64) {
    gizmo_harness_in(Session::default(), w, h)
}

fn gizmo_harness_in(mut s: Session, w: u32, h: u32) -> (Harness<'static, EffectcraftApp>, u64) {
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let solid = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": w, "height": h})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": true})).unwrap();
    s.execute("layer.select", json!({"layers": [solid]})).unwrap();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut harness);
    (harness, solid)
}

fn transform(h: &mut Harness<'_, EffectcraftApp>, layer: u64, prop: &str) -> Vec<f64> {
    let v = h.state_mut().session.execute("prop.get", json!({"layer": layer, "path": format!("transform/{prop}")})).unwrap()["value"].clone();
    serde_json::from_value(v).unwrap()
}

/// The centre of the automation element `id`.
fn centre(h: &Harness<'_, EffectcraftApp>, id: &str) -> egui::Pos2 {
    let [x, y, w, hh] = h.state().auto.find(id).unwrap_or_else(|| panic!("{id} is registered")).rect;
    egui::pos2(x + w / 2.0, y + hh / 2.0)
}

/// #1618: the gizmo's arrows drag a 3D layer along one axis. Z, which points at the default
/// camera, still has a grabbable arrow and pushes the layer in depth, as one undo step.
#[test]
fn gizmo_arrows_move_a_3d_layer_along_one_axis() {
    let (mut h, solid) = gizmo_harness(200, 200);
    let p0 = transform(&mut h, solid, "position");

    let z = centre(&h, &format!("viewer.gizmo.{solid}.z"));
    drag(&mut h, z, z + egui::vec2(30.0, -30.0));
    let p1 = transform(&mut h, solid, "position");
    assert_eq!(&p1[..2], &p0[..2], "x and y stay put");
    assert!(p1[2] > p0[2] + 10.0, "pushed back in depth: {p0:?} -> {p1:?}");

    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.x"));
    drag(&mut h, x, x + egui::vec2(40.0, 25.0));
    let p2 = transform(&mut h, solid, "position");
    assert!(p2[0] > p1[0] + 10.0, "moved along x: {p1:?} -> {p2:?}");
    assert_eq!(&p2[1..], &p1[1..], "only x changes");

    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(transform(&mut h, solid, "position"), p1, "the x drag is one undo step");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(transform(&mut h, solid, "position"), p0, "the z drag is one undo step");
}

/// With several layers selected, the arrow of one of them moves them all along that axis by the
/// same amount (After Effects), as one undo step; a locked layer stays where it is.
#[test]
fn a_gizmo_arrow_moves_every_selected_3d_layer_together() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let mut solid = |x: f64, y: f64| {
        let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 80, "height": 60})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": [x, y, 0.0]})).unwrap();
        id
    };
    let (a, b, locked) = (solid(120.0, 90.0), solid(420.0, 250.0), solid(300.0, 180.0));
    s.execute("layer.setSwitch", json!({"layer": locked, "switch": "lock", "value": true})).unwrap();
    s.execute("layer.select", json!({"layers": [a, b, locked]})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    let (a0, b0, l0) = (transform(&mut h, a, "position"), transform(&mut h, b, "position"), transform(&mut h, locked, "position"));

    let x = centre(&h, &format!("viewer.gizmo.{a}.x"));
    drag(&mut h, x, x + egui::vec2(40.0, 0.0));
    let (a1, b1) = (transform(&mut h, a, "position"), transform(&mut h, b, "position"));
    let moved = a1[0] - a0[0];
    assert!(moved > 10.0, "the grabbed layer moves along x: {a0:?} -> {a1:?}");
    assert!((b1[0] - b0[0] - moved).abs() < 1e-6, "the other selected layer moves by the same amount: {b0:?} -> {b1:?}");
    assert_eq!(&b1[1..], &b0[1..], "only x changes");
    assert_eq!(transform(&mut h, locked, "position"), l0, "a locked layer stays");

    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!((transform(&mut h, a, "position"), transform(&mut h, b, "position")), (a0, b0), "one undo step puts both back");
}

/// A selected 2D layer stays where it is when a 3D layer's arrow is dragged: an arrow moves the
/// selected 3D layers only, and a 2D layer has no such axis.
#[test]
fn a_gizmo_arrow_leaves_a_selected_2d_layer() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let mut solid = |x: f64, y: f64, three_d: bool| {
        let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 80, "height": 60})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": three_d})).unwrap();
        let position = if three_d { json!([x, y, 0.0]) } else { json!([x, y]) };
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": position})).unwrap();
        id
    };
    let (solid3d, solid2d) = (solid(120.0, 90.0, true), solid(420.0, 250.0, false));
    s.execute("layer.select", json!({"layers": [solid3d, solid2d]})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    let (a0, b0) = (transform(&mut h, solid3d, "position"), transform(&mut h, solid2d, "position"));

    let x = centre(&h, &format!("viewer.gizmo.{solid3d}.x"));
    drag(&mut h, x, x + egui::vec2(40.0, 0.0));
    let a1 = transform(&mut h, solid3d, "position");
    assert!(a1[0] - a0[0] > 10.0, "the grabbed 3D layer moves along x: {a0:?} -> {a1:?}");
    assert_eq!(transform(&mut h, solid2d, "position"), b0, "the selected 2D layer stays");
}

/// #1627 review: an arrow drawn over a box handle is what the pointer grabs (it scaled the
/// layer). At 100% a 120 px wide layer has its right-edge handle under the X arrow's tip.
#[test]
fn a_gizmo_arrow_wins_over_the_box_handle_under_it() {
    let (mut h, solid) = gizmo_harness(120, 200);
    h.state_mut().ui.viewer.zoom = Some(1.0);
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{solid}.x"));
    assert!(x.distance(centre(&h, &format!("viewer.handle.{solid}.5"))) < 2.0, "the right-edge handle is under the X tip");

    h.event(egui::Event::PointerMoved(x));
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Move, "hover shows the move cursor, not resize");

    let p0 = transform(&mut h, solid, "position");
    drag(&mut h, x, x + egui::vec2(30.0, 0.0));
    let p1 = transform(&mut h, solid, "position");
    assert_eq!(transform(&mut h, solid, "scale"), vec![100.0, 100.0, 100.0], "not scaled");
    assert!((p1[0] - p0[0] - 30.0).abs() < 1e-6, "moved 30 px along x: {p0:?} -> {p1:?}");
    assert_eq!(&p1[1..], &p0[1..]);
}

/// With a camera driven by expressions (a shake layer, and a Focus Distance that reads
/// `toWorld`), dragging a 3D layer's blue arrow shifted the layer off its axis, and two layers'
/// blue arrows pointed different ways.
#[test]
fn a_gizmo_arrow_moves_along_its_axis_under_an_expression_driven_camera() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let shake = s.execute("layer.newNull", json!({})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.rename", json!({"layer": shake, "name": "Shake"})).unwrap();
    s.execute(
        "prop.setExpression",
        json!({"layer": shake, "path": "transform/position", "expression": "[320 + 15 * Math.sin(time * 9), 180 + 10 * Math.cos(time * 7), 0]"}),
    )
    .unwrap();
    let mut solid = |name: &str, x: f64, y: f64, z: f64| {
        let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 80, "height": 60})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.rename", json!({"layer": id, "name": name})).unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": [x, y, z]})).unwrap();
        id
    };
    // Read by the camera's Focus Distance expression.
    solid("Focus", 200.0, 160.0, 150.0);
    let virus = solid("Virus", 420.0, 220.0, -100.0);
    let cam = s.execute("layer.newCamera", json!({"name": "Cam", "type": "oneNode"})).unwrap()["layer"].as_u64().unwrap();
    s.execute(
        "prop.setExpression",
        json!({"layer": cam, "path": "transform/position", "expression": "var s = thisComp.layer(\"Shake\").transform.position; [value[0] + s[0] - 320, value[1] + s[1] - 180, value[2]]"}),
    )
    .unwrap();
    s.execute(
        "prop.setExpression",
        json!({"layer": cam, "path": "cameraOptions/focusDistance", "expression": "var m = thisComp.layer(\"Focus\"); var c = toWorld([0, 0, 0]); var f = normalize(sub(toWorld([0, 0, 1]), c)); dot(sub(m.toWorld(m.transform.anchorPoint), c), f)"}),
    )
    .unwrap();
    s.execute("layer.select", json!({"layers": [virus]})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    h.state_mut().session.set_time(effectcraft_engine::time::Tick::from_seconds_f64(0.4));
    settle(&mut h);

    let v0 = transform(&mut h, virus, "position");
    let z = centre(&h, &format!("viewer.gizmo.{virus}.z"));
    let anchor = centre(&h, &format!("viewer.gizmo.{virus}.x"));
    drag(&mut h, z, z + (z - anchor).normalized() * 40.0);
    let v1 = transform(&mut h, virus, "position");
    assert!((v1[2] - v0[2]).abs() > 5.0, "the blue arrow moves the layer in depth: {v0:?} -> {v1:?}");
    assert!((v1[0] - v0[0]).abs() < 1e-6 && (v1[1] - v0[1]).abs() < 1e-6, "and only in depth: {v0:?} -> {v1:?}");
}

/// A layer far from the view's camera showed one blue arrow at 45 degrees. Its arrows were
/// sized in world units, so all three projected under 12 points and each became the same
/// diagonal stub. They keep their size on screen now: red and green stay visible.
#[test]
fn a_far_3d_layer_keeps_three_readable_gizmo_arrows() {
    let (mut h, solid) = gizmo_harness(80, 60);
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/position", "value": [320.0, 180.0, 40000.0]})).unwrap();
    settle(&mut h);
    let (x, y, z) =
        (centre(&h, &format!("viewer.gizmo.{solid}.x")), centre(&h, &format!("viewer.gizmo.{solid}.y")), centre(&h, &format!("viewer.gizmo.{solid}.z")));
    assert!(x.distance(y) > 20.0 && x.distance(z) > 20.0 && y.distance(z) > 20.0, "three separate arrow tips: x {x:?}, y {y:?}, z {z:?}");
    assert!((x.y - y.y).abs() > 20.0 && (x.x - y.x).abs() > 20.0, "x points sideways and y up or down: x {x:?}, y {y:?}");
}

/// A selected layer far from the view's camera follows the arrow of a near one along the same
/// axis. Its gizmo is sized for its distance, and so is the probe that turns the drag into its
/// movement: it took the weights of the short diagonal stub its arrows used to be, so it crept
/// along behind the pointer and a drag across the axis moved it too.
#[test]
fn a_far_selected_3d_layer_follows_another_layers_arrow_along_the_axis() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let mut solid = |x: f64, y: f64, z: f64| {
        let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 80, "height": 60})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": [x, y, z]})).unwrap();
        id
    };
    let (near, far) = (solid(120.0, 90.0, 0.0), solid(320.0, 180.0, 40000.0));
    s.execute("layer.select", json!({"layers": [near, far]})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);

    // Across the near layer's X arrow: neither layer moves.
    let (n0, f0) = (transform(&mut h, near, "position"), transform(&mut h, far, "position"));
    let x = centre(&h, &format!("viewer.gizmo.{near}.x"));
    drag(&mut h, x, x + egui::vec2(0.0, 40.0));
    assert_eq!(transform(&mut h, near, "position"), n0, "a drag across the arrow leaves the grabbed layer");
    let f1 = transform(&mut h, far, "position");
    assert!((0..3).all(|i| (f1[i] - f0[i]).abs() < 1e-6), "and the far layer: {f0:?} -> {f1:?}");

    // Along it: the far layer stays under the pointer as the near one does.
    settle(&mut h);
    let x = centre(&h, &format!("viewer.gizmo.{near}.x"));
    let tip = centre(&h, &format!("viewer.gizmo.{far}.x"));
    drag(&mut h, x, x + egui::vec2(40.0, 0.0));
    settle(&mut h);
    let f2 = transform(&mut h, far, "position");
    assert_eq!(&f2[1..], &f1[1..], "only x changes: {f1:?} -> {f2:?}");
    let travelled = centre(&h, &format!("viewer.gizmo.{far}.x")).x - tip.x;
    assert!((travelled - 40.0).abs() < 8.0, "the far layer follows the pointer's 40 points on screen, it moved {travelled}");
}

fn run_app(s: Session) -> Harness<'static, EffectcraftApp> {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    settle(&mut h);
    h
}

/// X held in a drag that began on the Y arrow does not take the arrow's place.
#[test]
fn an_axis_key_leaves_an_arrow_drag_on_its_axis() {
    let (mut h, solid) = gizmo_harness(200, 200);
    let p0 = transform(&mut h, solid, "position");
    let y = centre(&h, &format!("viewer.gizmo.{solid}.y"));
    crate::ui_multiview::drag_with(&mut h, y, y + egui::vec2(20.0, 40.0), egui::PointerButton::Primary, egui::Modifiers::NONE, &[], &[egui::Key::X]);
    let p1 = transform(&mut h, solid, "position");
    assert!((p1[1] - p0[1]).abs() > 10.0, "moved along Y: {p0:?} -> {p1:?}");
    assert_eq!((p1[0], p1[2]), (p0[0], p0[2]), "only along Y");
}

/// A drag whose release the viewer never saw (a dialog opened under it) is over: the axis keys
/// run their shortcuts again.
#[test]
fn an_axis_key_runs_its_shortcut_after_a_lost_release() {
    let (mut h, solid) = gizmo_harness(200, 200);
    // X is Scroll to Layer by default: clear that, so the key has one thing to do that shows.
    h.state_mut().session.execute("shortcuts.set", json!({"command": "timeline.scrollToLayer", "keys": null})).unwrap();
    h.state_mut().session.execute("shortcuts.set", json!({"command": "edit.duplicate", "keys": "X"})).unwrap();
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    h.event(egui::Event::PointerMoved(a));
    h.step();
    h.event(egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    h.event(egui::Event::PointerMoved(a + egui::vec2(30.0, 20.0)));
    h.step();
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "layer.newCamera", json!({})).unwrap();
    h.run_steps(2);
    h.event(egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    let n = h.state().session.active_comp().unwrap().layers.len();
    h.key_press(egui::Key::X);
    h.run_steps(3);
    assert_eq!(h.state().session.active_comp().unwrap().layers.len(), n + 1, "X is a shortcut again");
}

/// Shift takes nothing off a drag on a slanted arrow (Z in the default view is a diagonal).
#[test]
fn shift_leaves_an_arrow_drag_its_whole_travel() {
    let (mut h, solid) = gizmo_harness(200, 200);
    let p0 = transform(&mut h, solid, "position");
    let mut moved = vec![];
    for mods in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
        let z = centre(&h, &format!("viewer.gizmo.{solid}.z"));
        crate::ui_multiview::drag_with(&mut h, z, z + egui::vec2(30.0, -30.0), egui::PointerButton::Primary, mods, &[], &[]);
        moved.push(transform(&mut h, solid, "position")[2] - p0[2]);
        h.state_mut().session.execute("edit.undo", json!({})).unwrap();
        settle(&mut h);
    }
    assert!(moved[0] > 10.0 && (moved[0] - moved[1]).abs() < 1e-6, "{moved:?}");
}

/// Layers left and right of the view's centre have mirrored Z arrows on screen: the grabbed one's
/// arrow moves both the same way.
#[test]
fn a_z_arrow_moves_layers_on_both_sides_of_the_centre_the_same_way() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let mut solid = |x: f64| {
        let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 40, "height": 40})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": [x, 180.0, 0.0]})).unwrap();
        id
    };
    let (a, b) = (solid(40.0), solid(600.0));
    s.execute("layer.select", json!({"layers": [a, b]})).unwrap();
    let mut h = run_app(s);
    let (a0, b0) = (transform(&mut h, a, "position"), transform(&mut h, b, "position"));
    let z = centre(&h, &format!("viewer.gizmo.{a}.z"));
    let along = (z - centre(&h, &format!("viewer.anchor.{a}"))).normalized();
    drag(&mut h, z, z + along * 20.0);
    let (da, db) = (transform(&mut h, a, "position")[2] - a0[2], transform(&mut h, b, "position")[2] - b0[2]);
    assert!(da.abs() > 1.0 && (da - db).abs() < 1e-6, "the same way and as far: {da} {db}");
}

/// A parent with a Scale of 0 on an axis has no way into its space: its child is left alone.
#[test]
fn an_arrow_drag_leaves_a_child_of_a_flattened_parent() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let mut solid = |x: f64, y: f64| {
        let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 60, "height": 40})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": [x, y, 0.0]})).unwrap();
        id
    };
    let (free, child, parent) = (solid(120.0, 90.0), solid(420.0, 250.0), solid(320.0, 180.0));
    s.execute("layer.setParent", json!({"layers": [child], "parent": parent})).unwrap();
    s.execute("prop.set", json!({"layer": parent, "path": "transform/scale", "value": [100.0, 100.0, 0.0]})).unwrap();
    s.execute("layer.select", json!({"layers": [free, child]})).unwrap();
    let mut h = run_app(s);
    let (f0, c0) = (transform(&mut h, free, "position"), transform(&mut h, child, "position"));
    let x = centre(&h, &format!("viewer.gizmo.{free}.x"));
    drag(&mut h, x, x + egui::vec2(40.0, 0.0));
    assert!(transform(&mut h, free, "position")[0] - f0[0] > 10.0, "the free layer moves");
    assert_eq!(transform(&mut h, child, "position"), c0, "the child is left alone");
}

/// World or Object arrows of a layer scaled to 15% stay apart, and a drag on one moves a 100%
/// layer selected with it by the same amount, about as far as the pointer goes.
#[test]
fn the_arrows_of_a_small_layer_stay_apart_and_move_the_others_alike() {
    for space in ["world", "object"] {
        small_and_large_arrows(space);
    }
}

fn small_and_large_arrows(space: &str) {
    let mut s = Session::default();
    s.execute("view.axisSpace", json!({"value": space})).unwrap();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let mut solid = |x: f64, scale: f64| {
        let id = s.execute("layer.newSolid", json!({"color": "#ff0000", "width": 200, "height": 200})).unwrap()["layer"].as_u64().unwrap();
        s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/position", "value": [x, 180.0, 0.0]})).unwrap();
        s.execute("prop.set", json!({"layer": id, "path": "transform/scale", "value": [scale, scale, scale]})).unwrap();
        id
    };
    let (small, large) = (solid(200.0, 15.0), solid(440.0, 100.0));
    s.execute("layer.select", json!({"layers": [small, large]})).unwrap();
    let mut h = run_app(s);
    let [x, y, z] = ["x", "y", "z"].map(|a| centre(&h, &format!("viewer.gizmo.{small}.{a}")));
    assert!(x.distance(y) > 10.0 && x.distance(z) > 5.0 && y.distance(z) > 5.0, "{space}: three arrows: {x:?} {y:?} {z:?}");
    let px = |h: &Harness<'_, EffectcraftApp>, x: f32| effectcraft_ui_egui::panels::viewer::comp_to_screen(&h.ctx, [x, 0.0]).unwrap().x;
    let zoom = f64::from((px(&h, 100.0) - px(&h, 0.0)) / 100.0);
    let (a0, b0) = (transform(&mut h, small, "position"), transform(&mut h, large, "position"));
    drag(&mut h, y, y + egui::vec2(0.0, 40.0));
    let (a1, b1) = (transform(&mut h, small, "position"), transform(&mut h, large, "position"));
    assert_eq!((a1[0], b1[0]), (a0[0], b0[0]), "along Y only");
    assert!(((a1[1] - a0[1]) - 40.0 / zoom).abs() < 6.0 / zoom, "as far as the pointer: {a0:?} -> {a1:?}, zoom {zoom}");
    assert!(((a1[1] - a0[1]) - (b1[1] - b0[1])).abs() < 1e-6, "both alike: {a0:?} -> {a1:?}, {b0:?} -> {b1:?}");
}

/// The value stored in `transform/rotation` of `layer`, before any expression.
fn stored_rotation(h: &Harness<'_, EffectcraftApp>, layer: u64) -> f64 {
    let comp = h.state().session.active_comp().unwrap();
    comp.layer(effectcraft_engine::project::LayerId(layer)).unwrap().props.prop("transform/rotation").unwrap().value.as_f64()
}

/// A ring drag whose release was lost under a dialog is over: a later press turns nothing.
#[test]
fn a_ring_drag_is_forgotten_after_a_lost_release() {
    let (mut h, solid) = gizmo_harness(200, 200);
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "all"})).unwrap();
    settle(&mut h);
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let to = a + (ring - a).rot90();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(egui::Event::PointerMoved(ring));
    h.step();
    h.event(button(ring, true));
    h.step();
    for k in 1..=4 {
        h.event(egui::Event::PointerMoved(ring + (to - ring) * (k as f32 / 4.0)));
        h.step();
    }
    let ctx = h.ctx.clone();
    effectcraft_ui_egui::menus::invoke(h.state_mut(), &ctx, "layer.newCamera", json!({})).unwrap();
    h.run_steps(2);
    h.event(button(to, false));
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    let turned = stored_rotation(&h, solid);
    assert!(turned.abs() > 1.0, "the ring drag turned it: {turned}");
    let p = a - (ring - a);
    h.event(egui::Event::PointerMoved(p));
    h.step();
    h.event(button(p, true));
    h.step();
    h.event(button(p, false));
    h.run_steps(3);
    assert_eq!(stored_rotation(&h, solid), turned);
}

/// A ring drag of a property with an expression starts from the value the drag writes, not from
/// what the expression makes of it.
#[test]
fn a_ring_on_a_property_with_an_expression_does_not_jump() {
    // (a session that evaluates expressions)
    let (mut h, solid) = gizmo_harness_in(effectcraft_host::session(), 200, 200);
    h.state_mut().session.execute("view.gizmoMode", json!({"value": "all"})).unwrap();
    h.state_mut().session.execute("prop.setExpression", json!({"layer": solid, "path": "transform/rotation", "expression": "value + 90"})).unwrap();
    settle(&mut h);
    let ring = centre(&h, &format!("viewer.gizmo.{solid}.ring.z"));
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    // A short way round the ring: 10 degrees.
    let (s, c) = 10.0_f32.to_radians().sin_cos();
    let v = ring - a;
    drag(&mut h, ring, a + egui::vec2(v.x * c - v.y * s, v.x * s + v.y * c));
    let r = stored_rotation(&h, solid);
    assert!(r.abs() > 2.0 && r.abs() < 30.0, "turned about 10 degrees from 0, not from 90: {r}");
}

/// The value stored in `transform/position` of `layer`, before any expression.
fn stored_position(h: &Harness<'_, EffectcraftApp>, layer: u64) -> [f64; 3] {
    let comp = h.state().session.active_comp().unwrap();
    comp.layer(effectcraft_engine::project::LayerId(layer)).unwrap().props.prop("transform/position").unwrap().value.as_vec3()
}

/// Screen points per comp pixel.
fn points_per_pixel(h: &Harness<'_, EffectcraftApp>) -> f64 {
    let x = |x: f32| effectcraft_ui_egui::panels::viewer::comp_to_screen(&h.ctx, [x, 0.0]).unwrap().x;
    f64::from((x(100.0) - x(0.0)) / 100.0)
}

/// An arrow moves no camera that is selected as well and that the view looks through: it used to
/// get a keyframe at the current time.
#[test]
fn a_gizmo_arrow_keys_no_camera_the_view_looks_through() {
    let (mut h, solid) = gizmo_harness(200, 200);
    let s = &mut h.state_mut().session;
    let cam = s.execute("layer.newCamera", json!({})).unwrap()["layer"].as_u64().unwrap();
    s.execute("prop.toggleAnimation", json!({"layer": cam, "path": "transform/position"})).unwrap();
    s.execute("time.set", json!({"time": 1.0})).unwrap();
    s.execute("layer.select", json!({"layers": [solid, cam]})).unwrap();
    settle(&mut h);
    let keys = |h: &Harness<'_, EffectcraftApp>| {
        let comp = h.state().session.active_comp().unwrap();
        comp.layer(effectcraft_engine::project::LayerId(cam)).unwrap().props.prop("transform/position").unwrap().keys.len()
    };
    let before = keys(&h);
    for (axis, by) in [("x", egui::vec2(40.0, 0.0)), ("z", egui::vec2(30.0, -30.0))] {
        let p0 = transform(&mut h, solid, "position");
        let at = centre(&h, &format!("viewer.gizmo.{solid}.{axis}"));
        drag(&mut h, at, at + by);
        assert_ne!(transform(&mut h, solid, "position"), p0, "{axis}: the solid moved");
        assert_eq!(keys(&h), before, "{axis}: the camera got no key");
        settle(&mut h);
    }
}

/// An arrow or free drag of a Position with an expression starts from the value the drag writes,
/// not from what the expression makes of it: the stored x grows by the pointer's travel only.
#[test]
fn a_drag_of_a_position_with_an_expression_does_not_jump() {
    // (a session that evaluates expressions)
    let (mut h, solid) = gizmo_harness_in(effectcraft_host::session(), 200, 200);
    h.state_mut().session.execute("prop.setExpression", json!({"layer": solid, "path": "transform/position", "expression": "value + [100,0,0]"})).unwrap();
    settle(&mut h);
    let zoom = points_per_pixel(&h);
    for id in [format!("viewer.gizmo.{solid}.x"), format!("viewer.anchor.{solid}")] {
        let x0 = stored_position(&h, solid)[0];
        let at = centre(&h, &id);
        drag(&mut h, at, at + egui::vec2(40.0, 0.0));
        let moved = stored_position(&h, solid)[0] - x0;
        assert!((moved - 40.0 / zoom).abs() < 15.0 / zoom, "{id}: the pointer went {} comp pixels, the stored x {moved}", 40.0 / zoom);
        settle(&mut h);
    }
    // Pan Behind too: the stored Anchor Point and Position each grow by the pointer's travel.
    h.state_mut().session.execute("prop.setExpression", json!({"layer": solid, "path": "transform/anchor", "expression": "value + [40,0,0]"})).unwrap();
    h.state_mut().ui.tool = Tool::PanBehind;
    settle(&mut h);
    let stored = |h: &Harness<'_, EffectcraftApp>| {
        let comp = h.state().session.active_comp().unwrap();
        let layer = comp.layer(effectcraft_engine::project::LayerId(solid)).unwrap();
        [layer.props.prop("transform/anchor").unwrap().value.as_vec3()[0], stored_position(h, solid)[0]]
    };
    let before = stored(&h);
    let at = centre(&h, &format!("viewer.anchor.{solid}"));
    drag(&mut h, at, at + egui::vec2(40.0, 0.0));
    for (name, (now, was)) in ["anchor", "position"].into_iter().zip(stored(&h).into_iter().zip(before)) {
        let moved = now - was;
        assert!((moved - 40.0 / zoom).abs() < 15.0 / zoom, "{name}: the pointer went {} comp pixels, the stored x {moved}", 40.0 / zoom);
    }
}

/// A layer turned a quarter turn is seen edge-on: its mask outline is not dragged, where a step of
/// the pointer used to throw the points very far away.
#[test]
fn a_mask_outline_of_a_layer_seen_edge_on_is_not_dragged() {
    let (mut h, solid) = gizmo_harness(200, 200);
    h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationY", "value": 90.0})).unwrap();
    h.state_mut().session.execute("view.3d.front", json!({})).unwrap();
    settle(&mut h);
    let a = centre(&h, &format!("viewer.anchor.{solid}"));
    let top = centre(&h, &format!("viewer.handle.{solid}.4"));
    let vertices = [[100.0, 20.0], [160.0, 20.0], [160.0, 180.0], [100.0, 180.0]];
    let s = &mut h.state_mut().session;
    let mask = s.execute("mask.new", json!({"layer": solid, "vertices": vertices, "closed": true})).unwrap()["mask"].as_u64().unwrap();
    s.execute("layer.select", json!({"layers": [solid]})).unwrap();
    s.execute("mask.selectVertices", json!({"vertices": []})).unwrap();
    settle(&mut h);
    let points = |h: &Harness<'_, EffectcraftApp>| {
        let comp = h.state().session.active_comp().unwrap();
        let l = comp.layer(effectcraft_engine::project::LayerId(solid)).unwrap();
        l.masks().unwrap().groups().find(|g| g.uid == mask).unwrap().get("path").unwrap().value.as_path().unwrap().vertices.clone()
    };
    let before = points(&h);
    // Halfway up to the top edge: on the collapsed outline, clear of its points and the handles.
    let at = a + (top - a) * 0.5;
    drag(&mut h, at, at);
    assert_eq!(h.state().session.state.selected_vertices.len(), 4, "the press is on the outline");
    settle(&mut h);
    drag(&mut h, at, at + egui::vec2(40.0, 0.0));
    assert_eq!(points(&h), before, "the mask stays");
    // Nor do the arrow keys move the selected points of it.
    settle(&mut h);
    h.key_press(egui::Key::ArrowRight);
    h.step();
    assert_eq!(points(&h), before, "the mask stays under the arrow keys");
}

/// A layer turned a quarter turn is seen edge-on: its box handles start no scale (it wrote an
/// absurd or flipped one), and the Pen draws nothing on it. A tilted layer's handle still scales.
#[test]
fn a_box_handle_or_the_pen_of_a_layer_seen_edge_on_does_nothing() {
    let (mut h, solid) = gizmo_harness(200, 300);
    let turn = |h: &mut Harness<'_, EffectcraftApp>, degrees: f64| {
        h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationY", "value": degrees})).unwrap();
        settle(h);
    };
    h.state_mut().session.execute("view.3d.front", json!({})).unwrap();
    let drag_top = |h: &mut Harness<'_, EffectcraftApp>| {
        let top = centre(h, &format!("viewer.handle.{solid}.4"));
        drag(h, top, top + egui::vec2(3.0, -20.0));
    };
    turn(&mut h, 30.0);
    let before = transform(&mut h, solid, "scale");
    drag_top(&mut h);
    assert_ne!(transform(&mut h, solid, "scale"), before, "a tilted layer scales");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();

    turn(&mut h, 90.0);
    let before = transform(&mut h, solid, "scale");
    drag_top(&mut h);
    assert_eq!(transform(&mut h, solid, "scale"), before, "seen edge-on");

    let off = centre(&h, &format!("viewer.anchor.{solid}")) + egui::vec2(60.0, 30.0);
    h.state_mut().ui.tool = Tool::Pen;
    settle(&mut h);
    drag(&mut h, off, off);
    let comp = h.state().session.active_comp().unwrap();
    let layer = comp.layer(effectcraft_engine::project::LayerId(solid)).unwrap();
    assert_eq!(layer.masks().map_or(0, |m| m.groups().count()), 0, "no mask at a far-off point");
}

/// Drag from one point of the viewer's picture to another, both in its picture pixels.
fn drag_picture(h: &mut Harness<'_, EffectcraftApp>, from: [f32; 2], to: [f32; 2]) {
    let at = |p| effectcraft_ui_egui::panels::viewer::comp_to_screen(&h.ctx, p).unwrap();
    let (a, b) = (at(from), at(to));
    drag(h, a, b);
}

fn layer_of(h: &Harness<'_, EffectcraftApp>, id: u64) -> effectcraft_engine::project::Layer {
    h.state().session.active_comp().unwrap().layer(effectcraft_engine::project::LayerId(id)).unwrap().clone()
}

/// The bounds `[left, top, right, bottom]` of the points of each mask of layer `id`.
fn mask_bounds(h: &Harness<'_, EffectcraftApp>, id: u64) -> Vec<[f64; 4]> {
    let layer = layer_of(h, id);
    let Some(masks) = layer.masks() else { return vec![] };
    masks
        .groups()
        .map(|g| {
            let path = g.get("path").unwrap().value.as_path().unwrap().clone();
            path.vertices.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, v| [b[0].min(v[0]), b[1].min(v[1]), b[2].max(v[0]), b[3].max(v[1])])
        })
        .collect()
}

/// A shape tool drag on a layer seen edge-on adds no mask (it wrote an enormous one for a quarter
/// turn, and picture pixels as layer pixels for a layer flat in a Top view). Otherwise the mask is
/// where it was drawn.
#[test]
fn a_shape_drag_on_a_layer_seen_edge_on_adds_no_mask() {
    let (mut h, solid) = gizmo_harness(200, 200);
    h.state_mut().ui.tool = Tool::Rectangle;
    settle(&mut h);
    drag_picture(&mut h, [270.0, 130.0], [370.0, 230.0]);
    let m = mask_bounds(&h, solid);
    assert_eq!(m.len(), 1);
    // The 200×200 solid's top left corner is at (220, 80).
    assert!(m[0].iter().zip([50.0, 50.0, 150.0, 150.0]).all(|(a, b)| (a - b).abs() < 1.0), "{m:?}");

    let turn = |h: &mut Harness<'_, EffectcraftApp>, degrees: f64, view: &str| {
        let s = &mut h.state_mut().session;
        s.execute("prop.set", json!({"layer": solid, "path": "transform/rotationY", "value": degrees})).unwrap();
        s.execute(view, json!({})).unwrap();
        h.state_mut().ui.status.clear();
        settle(h);
    };
    turn(&mut h, 30.0, "view.3d.front");
    drag_picture(&mut h, [290.0, 130.0], [350.0, 230.0]);
    assert_eq!(mask_bounds(&h, solid).len(), 2, "a turned layer gets its mask");
    for (degrees, view) in [(90.0, "view.3d.front"), (0.0, "view.3d.top")] {
        turn(&mut h, degrees, view);
        drag_picture(&mut h, [270.0, 130.0], [370.0, 230.0]);
        assert_eq!(mask_bounds(&h, solid).len(), 2, "{view}");
        assert!(h.state().ui.status.contains("edge-on"), "{view}: {}", h.state().ui.status);
    }
}

/// A shape tool drag goes back to the layer as the viewer draws it, an expression on its Position
/// included.
#[test]
fn a_shape_drag_on_a_layer_moved_by_an_expression_lands_under_the_pointer() {
    // (a session that runs expressions)
    let (mut h, solid) = gizmo_harness_in(effectcraft_host::session(), 200, 200);
    let s = &mut h.state_mut().session;
    s.execute("layer.setSwitch", json!({"layer": solid, "switch": "threeD", "value": false})).unwrap();
    s.execute("prop.setExpression", json!({"layer": solid, "path": "transform/position", "expression": "value + [60, 0]"})).unwrap();
    h.state_mut().ui.tool = Tool::Rectangle;
    settle(&mut h);
    drag_picture(&mut h, [320.0, 150.0], [400.0, 210.0]);
    let m = mask_bounds(&h, solid);
    assert_eq!(m.len(), 1);
    // The solid's top left corner is drawn at (280, 80).
    assert!(((m[0][0] + m[0][2]) / 2.0 - 80.0).abs() < 1.0 && ((m[0][1] + m[0][3]) / 2.0 - 100.0).abs() < 1.0, "{m:?}");
}

/// The Position and size of the top group of shape layer `id`, and how many groups it has.
fn top_group(h: &Harness<'_, EffectcraftApp>, id: u64) -> (Vec<f64>, Vec<f64>, usize) {
    let layer = layer_of(h, id);
    let contents = layer.props.sub("contents").unwrap();
    let group = contents.groups().next().unwrap();
    let position = group.sub("transform").unwrap().get("position").unwrap().value.components();
    let size = group.sub("contents").unwrap().sub("rect").unwrap().get("size").unwrap().value.components();
    (position, size, contents.groups().count())
}

/// A shape tool drag into a selected shape layer lands where it was drawn: in a 2D layer's own
/// pixels, and for a 3D layer through the pane's view rather than the comp's camera. Seen edge-on
/// the layer takes nothing.
#[test]
fn a_shape_drag_into_a_shape_layer_follows_the_panes_view() {
    let mut s = Session::default();
    s.execute("comp.new", json!({"name": "C", "width": 640, "height": 360, "duration": 2})).unwrap();
    let id = s.execute("layer.newShape", json!({"kind": "rect", "size": [100, 100], "position": [320, 180]})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.select", json!({"layers": [id]})).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(s));
    h.state_mut().ui.tool = Tool::Rectangle;
    settle(&mut h);
    drag_picture(&mut h, [200.0, 100.0], [300.0, 160.0]);
    let (position, size, groups) = top_group(&h, id);
    assert_eq!(groups, 2);
    assert!((position[0] + 70.0).abs() < 1.0 && (position[1] + 50.0).abs() < 1.0, "2D: {position:?}");
    assert!((size[0] - 100.0).abs() < 1.0 && (size[1] - 60.0).abs() < 1.0, "2D: {size:?}");

    let s = &mut h.state_mut().session;
    s.execute("layer.setSwitch", json!({"layer": id, "switch": "threeD", "value": true})).unwrap();
    s.execute("view.3d.custom1", json!({})).unwrap();
    settle(&mut h);
    drag_picture(&mut h, [290.0, 160.0], [350.0, 200.0]);
    let (position, _, groups) = top_group(&h, id);
    assert_eq!(groups, 3);
    let session = &h.state().session;
    let cid = session.active_comp_id().unwrap();
    let comp = session.active_comp().unwrap();
    let ctx = effectcraft_engine::render::EvalCtx::new(&session.project, cid, comp, session.time());
    let layer = comp.layer(effectcraft_engine::project::LayerId(id)).unwrap();
    let cam = session.view_camera(cid).unwrap();
    let m = effectcraft_engine::render::three_d::layer_to_view(&ctx, layer, &cam);
    let q = m.apply(effectcraft_engine::geom::vec2(position[0], position[1]));
    assert!((q.x - 320.0).abs() < 1.0 && (q.y - 180.0).abs() < 1.0, "under the middle of the drag: {q:?}");

    let s = &mut h.state_mut().session;
    s.execute("prop.set", json!({"layer": id, "path": "transform/rotationY", "value": 90.0})).unwrap();
    s.execute("view.3d.front", json!({})).unwrap();
    settle(&mut h);
    drag_picture(&mut h, [290.0, 160.0], [350.0, 200.0]);
    assert_eq!(top_group(&h, id).2, 3, "seen edge-on");
    assert!(h.state().ui.status.contains("edge-on"), "{}", h.state().ui.status);
}

/// Effect points and Puppet pins of a layer seen edge-on are not dragged (a step of the pointer
/// wrote an absurd coordinate), and no pin is added to it. A turned layer's still move.
#[test]
fn effect_points_and_puppet_pins_of_a_layer_seen_edge_on_stay() {
    let (mut h, solid) = gizmo_harness(200, 200);
    let s = &mut h.state_mut().session;
    let fx = s.execute("effect.apply", json!({"layer": solid, "effect": "ec.blur.ccradialfast"})).unwrap()["effects"][0].as_u64().unwrap();
    let id = effectcraft_engine::project::LayerId(solid);
    let point = s.active_comp().unwrap().layer(id).unwrap().effects().unwrap().find_group(fx).unwrap().get("center").unwrap().uid;
    s.execute("prop.set", json!({"layer": solid, "prop": point, "value": [100, 30]})).unwrap();
    s.execute("view.3d.front", json!({})).unwrap();
    s.state.selected_props = vec![(id, point)];
    let turn = |h: &mut Harness<'_, EffectcraftApp>, degrees: f64| {
        h.state_mut().session.execute("prop.set", json!({"layer": solid, "path": "transform/rotationY", "value": degrees})).unwrap();
        settle(h);
    };
    let drag_element = |h: &mut Harness<'_, EffectcraftApp>, element: &str| {
        let at = centre(h, element);
        drag(h, at, at + egui::vec2(12.0, -8.0));
        settle(h);
    };

    let center = |h: &Harness<'_, EffectcraftApp>| layer_of(h, solid).props.find(point).unwrap().value.as_vec2();
    let handle = format!("viewer.effectPoint.{point}");
    turn(&mut h, 30.0);
    let before = center(&h);
    drag_element(&mut h, &handle);
    assert_ne!(center(&h), before, "a turned layer's point moves");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    turn(&mut h, 90.0);
    drag_element(&mut h, &handle);
    assert_eq!(center(&h), before, "the point stays");

    turn(&mut h, 0.0);
    let s = &mut h.state_mut().session;
    let pin = s.execute("puppet.addPin", json!({"layer": solid, "position": [100, 50]})).unwrap()["pin"].as_u64().unwrap();
    // Not the effect's point handle: the pin alone is under the pointer.
    s.state.selected_props = vec![(id, pin)];
    h.state_mut().ui.tool = Tool::Puppet;
    let pins = |h: &mut Harness<'_, EffectcraftApp>| {
        let info = h.state_mut().session.execute("puppet.info", json!({"layer": solid})).unwrap();
        info["meshes"].as_array().unwrap().iter().flat_map(|m| m["pins"].as_array().unwrap().clone()).map(|p| p["position"].clone()).collect::<Vec<_>>()
    };
    let handle = format!("viewer.puppetPin.{pin}");
    turn(&mut h, 30.0);
    let before = pins(&mut h);
    drag_element(&mut h, &handle);
    assert_ne!(pins(&mut h), before, "a turned layer's pin moves");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    turn(&mut h, 90.0);
    drag_element(&mut h, &handle);
    assert_eq!(pins(&mut h), before, "the pin stays");
    // A click on the collapsed layer, clear of that pin.
    let at = centre(&h, &handle) + egui::vec2(0.0, 90.0);
    drag(&mut h, at, at);
    assert_eq!(pins(&mut h).len(), 1, "no pin added");
}
