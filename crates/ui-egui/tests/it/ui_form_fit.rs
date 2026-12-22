//! A form keeps its fields and its buttons inside the dialog, whatever a choice's text is (#978).
use effectcraft_engine::Session;
use effectcraft_ui_egui::{Dialog, EffectcraftApp, menus};
use egui::{Rect, pos2, vec2};
use egui_kittest::Harness;
use serde_json::json;

fn rect(h: &Harness<'_, EffectcraftApp>, id: &str) -> Rect {
    let e = h.state().auto.find(id).unwrap_or_else(|| panic!("missing {id}"));
    Rect::from_min_size(pos2(e.rect[0], e.rect[1]), vec2(e.rect[2], e.rect[3]))
}

#[test]
fn project_settings_fits_the_form_width() {
    let mut session = Session::default();
    session.prefs.disk.disk_cache_enabled = false;
    let mut h = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(session));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    menus::invoke(h.state_mut(), &ctx, "file.projectSettings", json!({})).unwrap();
    h.run_steps(4);
    assert_eq!(h.state().dialog, Some(Dialog::Form));
    // The renderer's choice names the GPU (or its absence): longer than the 240 px column.
    let (ok, cancel, depth, renderer) = (rect(&h, "form.ok"), rect(&h, "form.cancel"), rect(&h, "form.field.bitDepth"), rect(&h, "form.field.renderer"));
    assert!((renderer.width() - depth.width()).abs() < 1.0, "a long choice does not widen its popup: {renderer:?} vs {depth:?}");
    // The dialog is 480 px wide and centred; nothing reaches past its 18 px margin.
    let dialog = Rect::from_center_size(ctx.content_rect().center(), vec2(480.0 - 36.0, f32::INFINITY));
    for (id, r) in [("form.ok", ok), ("form.cancel", cancel), ("form.field.renderer", renderer)] {
        assert!(r.left() >= dialog.left() - 1.0 && r.right() <= dialog.right() + 1.0, "{id} inside the dialog: {r:?} in {dialog:?}");
    }
    assert!(ok.top() > renderer.bottom(), "the buttons sit under the fields");
}

fn click_at(h: &mut Harness<'_, EffectcraftApp>, id: &str) {
    let pos = rect(h, id).center();
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
}

/// The unit a field's label names may be typed after the number.
#[test]
fn a_form_number_is_read_with_the_unit_of_its_label() {
    let mut session = Session::default();
    session.execute("comp.new", json!({"name": "Main", "width": 64, "height": 36, "duration": 2})).unwrap();
    session.execute("layer.newSolid", json!({})).unwrap();
    let mut h = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_context_setup(effectcraft_ui_egui::framework::install_headless)
        .build_eframe(|_| EffectcraftApp::new(session));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    menus::invoke(h.state_mut(), &ctx, "layer.setTransform", json!({"prop": "opacity"})).unwrap();
    h.run_steps(4);
    assert_eq!(h.state().dialog, Some(Dialog::Form));
    h.input_mut().events.push(egui::Event::Text("50%".into()));
    h.run_steps(3);
    click_at(&mut h, "form.ok");
    let s = &h.state().session;
    let layer = s.active_comp().and_then(|c| c.layers.first()).expect("the solid");
    let opacity = layer.transform().and_then(|t| t.get("opacity")).map(|p| p.value_at(s.time()).as_vec3()[0]);
    assert_eq!(opacity, Some(50.0));
}

/// The Import window's frame rate reads its unit and a decimal comma.
#[test]
fn the_import_window_reads_a_typed_frame_rate() {
    let dir = tempfile::tempdir().unwrap();
    for (typed, read) in [("25 fps", "25"), ("23,976", "23.976")] {
        let mut session = Session::default();
        session.state.media_browser.folder = Some(dir.path().to_string_lossy().into_owned());
        let mut h =
            Harness::builder().with_size(vec2(1600.0, 1000.0)).with_context_setup(effectcraft_ui_egui::framework::install_headless).build_eframe(|_| {
                let mut app = EffectcraftApp::new(session);
                app.hooks.import_browser = true;
                app
            });
        h.run_steps(4);
        let ctx = h.ctx.clone();
        menus::invoke(h.state_mut(), &ctx, "file.import", json!({})).unwrap();
        h.run_steps(4);
        assert_eq!(h.state().dialog, Some(Dialog::ImportFile));
        click_at(&mut h, "importDialog.frameRate");
        h.input_mut().events.push(egui::Event::Text(typed.into()));
        h.run_steps(3);
        assert_eq!(h.state().auto.find("importDialog.frameRate").map(|e| e.label.as_str()), Some(read), "{typed}");
    }
}
