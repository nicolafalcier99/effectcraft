//! Original synthetic shutter paths for composition-space shape effects (#4324).
use super::{BitDepth, Image, Pattern, RenderOpts, Renderer, Scene, Tick, Value, gpu, set};
use effectcraft_keyframe::Keyframe;
use effectcraft_project::{LayerSource, build};
use effectcraft_render::{Backend, LayerCache};

fn scene(parented: bool, excursion: f64) -> (Scene, Tick) {
    let mut s = Scene::new(BitDepth::Bpc32);
    let mut layer = build::layer(&mut s.p, &s.comp, "Shape", LayerSource::Shape, (s.comp.width, s.comp.height), None);
    let mut ids = build::Ids(&mut s.p.next_id);
    let rect = build::shape_rect(&mut ids, [30.0, 20.0], [0.0; 2], 0.0);
    let fill = build::shape_fill(&mut ids, [1.0; 4]);
    let group = build::shape_group(&mut ids, "Rectangle", vec![rect, fill]);
    layer.props.sub_mut("contents").unwrap().children.push(group.into());
    s.effect(&mut layer, "ec.generate.gradientramp", &[]);
    let time = Tick::from_seconds_f64(1.0 / 30.0);
    let keys = |base: f64| {
        [-0.5, -0.25, 0.0, 0.25, 0.5]
            .into_iter()
            .zip([0.0, excursion, 0.0, -excursion, 0.0])
            .map(|(fraction, x)| Keyframe::new(time + Tick::from_seconds_f64(fraction / 30.0), Value::Vec3([base + x, if parented { 0.0 } else { 30.5 }, 0.0])))
            .collect()
    };
    if parented {
        let mut parent = build::layer(&mut s.p, &s.comp, "Parent", LayerSource::Null, (100, 100), None);
        set(&mut parent, "transform/anchor", Value::Vec3([0.0; 3]));
        parent.props.prop_mut("transform/position").unwrap().keys = keys(0.0);
        layer.parent = Some(parent.id);
        s.push(parent);
    } else {
        layer.props.prop_mut("transform/position").unwrap().keys = keys(48.5);
    }
    layer.switches.motion_blur = true;
    s.push(layer);
    let comp = s.p.comp_mut(s.cid).unwrap();
    comp.enable_motion_blur = true;
    comp.shutter_angle = 360.0;
    comp.shutter_phase = -180.0;
    comp.motion_blur_samples = 9;
    (s, time)
}

/// The plain average of `samples` sharp frames across the shutter.
fn expected(s: &Scene, time: Tick, samples: usize) -> Image {
    let mut out = Image::new(s.comp.width, s.comp.height);
    let r = Renderer::new(&s.p, &Pattern, RenderOpts { motion_blur: false, ..Default::default() });
    for i in 0..samples {
        let image = r.comp_frame_cpu(s.cid, time + Tick::from_seconds_f64((i as f64 / (samples - 1) as f64 - 0.5) / 30.0));
        for (dst, src) in out.data.iter_mut().zip(image.data) {
            for c in 0..4 {
                dst[c] += src[c] / samples as f32;
            }
        }
    }
    out
}

fn same(a: &Image, b: &Image) {
    assert_eq!((a.width, a.height), (b.width, b.height));
    for (i, (a, b)) in a.data.iter().zip(&b.data).enumerate() {
        assert!((0..4).all(|c| (a[c] - b[c]).abs() < 2e-4), "pixel {i}: {a:?} != {b:?}");
    }
}

#[test]
fn returning_shape_transform_effects_keep_native_cpu_gpu_motion_blur_and_cache() {
    let Some(gpu) = gpu() else { return };
    let mut failures = vec![];
    for parented in [false, true] {
        let cache = LayerCache::default();
        for excursion in [10.0, 27.0] {
            let (s, time) = scene(parented, excursion);
            let mut cpu = Renderer::new(&s.p, &Pattern, RenderOpts { backend: Backend::Cpu, ..Default::default() });
            cpu.cache = Some(&cache);
            let image = cpu.comp_frame_cpu(s.cid, time);
            let mut r = Renderer::new(&s.p, &Pattern, RenderOpts { backend: Backend::Gpu, ..Default::default() });
            r.cache = Some(&cache);
            r.accel = Some(gpu);
            let before = gpu.ctx.transfer_stats();
            let device = gpu.render(&r, s.cid, time).expect("GPU frame");
            if gpu.ctx.name.ends_with("(Vulkan)") {
                assert_eq!(gpu.ctx.transfer_stats().readbacks - before.readbacks, 1, "the effect remains native until final frame readback");
            }
            // Within the adaptive cap (past it the samples are one smear, not a plain average):
            // one sample a pixel of travel, of which the eight probes see 6/7 on this path.
            let reference = expected(&s, time, (excursion * 4.0 * 6.0 / 7.0).ceil() as usize);
            for (backend, actual) in [("CPU", &image), ("GPU", &device)] {
                let error = actual.data.iter().zip(&reference.data).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0.0f32, f32::max);
                if error >= 2e-4 {
                    failures.push(format!("{backend}, parented={parented}, excursion={excursion}: shutter image error {error}"));
                }
            }
            same(&image, &device);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Original small collapsed-shape fixtures: counter-motion cancels, co-motion must still blur.
#[test]
fn collapsed_shape_effect_motion_pairs_native_cpu_gpu_samples() {
    let Some(gpu) = gpu() else { return };
    let cache = LayerCache::default();
    for direction in [1.0, -1.0] {
        let (mut s, time) = scene(false, 0.0);
        let half_frame = Tick::from_seconds_f64(0.5 / 30.0);
        let keys =
            |start: [f64; 3], end: [f64; 3]| vec![Keyframe::new(time - half_frame, Value::Vec3(start)), Keyframe::new(time + half_frame, Value::Vec3(end))];
        let inner_id = s.cid;
        let inner = s.p.comp_mut(inner_id).unwrap();
        inner.motion_blur_samples = 16;
        inner.motion_blur_adaptive_limit = 16;
        inner.layers[0].props.prop_mut("transform/position").unwrap().keys = keys([36.5, 30.5, 0.0], [60.5, 30.5, 0.0]);
        let mut outer = inner.clone();
        let mut precomp = build::layer(&mut s.p, &outer, "Paired precomp", LayerSource::Comp { item: inner_id }, (outer.width, outer.height), None);
        precomp.switches.collapse = true;
        precomp.switches.motion_blur = true;
        set(&mut precomp, "transform/anchor", Value::Vec3([0.0; 3]));
        precomp.props.prop_mut("transform/position").unwrap().keys = keys([12.0 * direction, 0.0, 0.0], [-12.0 * direction, 0.0, 0.0]);
        outer.layers = vec![precomp].into();
        s.cid = s.p.add_item("Paired motion", effectcraft_color::Label::Sandstone, None, effectcraft_project::ItemKind::Comp(outer.into()));
        let sharp = Renderer::new(&s.p, &Pattern, RenderOpts { motion_blur: false, ..Default::default() });
        let mut reference = Image::new(s.comp.width, s.comp.height);
        for i in 0..16 {
            let frame = sharp.comp_frame_cpu(s.cid, time + Tick::from_seconds_f64((i as f64 / 15.0 - 0.5) / 30.0));
            for (dst, src) in reference.data.iter_mut().zip(frame.data) {
                for channel in 0..4 {
                    dst[channel] += src[channel] / 16.0;
                }
            }
        }
        let mut cpu = Renderer::new(&s.p, &Pattern, RenderOpts { backend: Backend::Cpu, ..Default::default() });
        cpu.cache = Some(&cache);
        let host = cpu.comp_frame_cpu(s.cid, time);
        let mut renderer = Renderer::new(&s.p, &Pattern, RenderOpts { backend: Backend::Gpu, ..Default::default() });
        renderer.cache = Some(&cache);
        renderer.accel = Some(gpu);
        let before = gpu.ctx.transfer_stats();
        let device = gpu.render(&renderer, s.cid, time).expect("resident paired frame");
        if gpu.ctx.name.ends_with("(Vulkan)") {
            assert_eq!(gpu.ctx.transfer_stats().readbacks - before.readbacks, 1, "paired effects remain resident until final readback");
        }
        if direction > 0.0 {
            assert!(device.get(48, 30)[3] > 0.99 && device.get(20, 30)[3] < 0.01, "counter-motion has no ghost coverage");
        } else {
            assert!(reference.get(20, 30)[3] > 0.05 && device.get(20, 30)[3] > 0.05, "real net motion must still blur");
        }
        same(&host, &reference);
        same(&device, &reference);
    }
}

/// Original bounded density scene: two preferred samples must adapt to the fast child, not only the slow parent.
#[test]
fn paired_shape_effect_density_covers_fast_child_on_resident_gpu() {
    let Some(gpu) = gpu() else { return };
    let (mut s, time) = scene(false, 0.0);
    let half = Tick::from_seconds_f64(0.5 / 30.0);
    let keys = |a, b, y| vec![Keyframe::new(time - half, Value::Vec3([a, y, 0.0])), Keyframe::new(time + half, Value::Vec3([b, y, 0.0]))];
    let inner_id = s.cid;
    let inner = s.p.comp_mut(inner_id).unwrap();
    inner.motion_blur_samples = 2;
    inner.motion_blur_adaptive_limit = 128;
    inner.layers[0].props.prop_mut("transform/position").unwrap().keys = keys(18.5, 78.5, 30.5);
    let mut outer = inner.clone();
    let mut precomp = build::layer(&mut s.p, &outer, "Slow precomp", LayerSource::Comp { item: inner_id }, (outer.width, outer.height), None);
    precomp.switches.collapse = true;
    precomp.switches.motion_blur = true;
    set(&mut precomp, "transform/anchor", Value::Vec3([0.0; 3]));
    precomp.props.prop_mut("transform/position").unwrap().keys = keys(1.0, 2.0, 0.0);
    outer.layers = vec![precomp].into();
    s.cid = s.p.add_item("Adaptive paired motion", effectcraft_color::Label::Sandstone, None, effectcraft_project::ItemKind::Comp(outer.into()));
    let cpu = Renderer::new(&s.p, &Pattern, RenderOpts::default()).comp_frame_cpu(s.cid, time);
    let mut renderer = Renderer::new(&s.p, &Pattern, RenderOpts { backend: Backend::Gpu, ..Default::default() });
    renderer.accel = Some(gpu);
    let before = gpu.ctx.transfer_stats();
    let device = gpu.render(&renderer, s.cid, time).expect("resident adaptive frame");
    if gpu.ctx.name.ends_with("(Vulkan)") {
        assert_eq!(gpu.ctx.transfer_stats().readbacks - before.readbacks, 1, "adaptive samples stay resident until final readback");
    }
    for x in 40..59 {
        assert!(
            cpu.get(x, 30)[3] > 0.2 && device.get(x, 30)[3] > 0.2,
            "the interior trail must not disappear at {x}: CPU {:?}, GPU {:?}",
            cpu.get(x, 30),
            device.get(x, 30)
        );
    }
    same(&cpu, &device);
}

/// Past the sample limit a paired move is one streak, the same on both backends.
#[test]
fn paired_shape_effect_motion_past_the_sample_limit_is_one_smear_on_both_backends() {
    let Some(gpu) = gpu() else { return };
    let (mut s, time) = scene(false, 0.0);
    let half = Tick::from_seconds_f64(0.5 / 30.0);
    let keys = |a, b, y| vec![Keyframe::new(time - half, Value::Vec3([a, y, 0.0])), Keyframe::new(time + half, Value::Vec3([b, y, 0.0]))];
    let inner_id = s.cid;
    let inner = s.p.comp_mut(inner_id).unwrap();
    inner.motion_blur_samples = 2;
    inner.motion_blur_adaptive_limit = 16;
    set(&mut inner.layers[0], "transform/scale", Value::Vec3([5.0, 100.0, 100.0]));
    inner.layers[0].props.prop_mut("transform/position").unwrap().keys = keys(-11.5, 108.5, 30.5);
    let mut outer = inner.clone();
    let mut precomp = build::layer(&mut s.p, &outer, "Capped precomp", LayerSource::Comp { item: inner_id }, (outer.width, outer.height), None);
    precomp.switches.collapse = true;
    precomp.switches.motion_blur = true;
    set(&mut precomp, "transform/anchor", Value::Vec3([0.0; 3]));
    precomp.props.prop_mut("transform/position").unwrap().keys = keys(4.0, -4.0, 0.0);
    outer.layers = vec![precomp].into();
    s.cid = s.p.add_item("Capped paired motion", effectcraft_color::Label::Sandstone, None, effectcraft_project::ItemKind::Comp(outer.into()));
    let cpu = Renderer::new(&s.p, &Pattern, RenderOpts::default()).comp_frame_cpu(s.cid, time);
    let mut renderer = Renderer::new(&s.p, &Pattern, RenderOpts { backend: Backend::Gpu, ..Default::default() });
    renderer.accel = Some(gpu);
    let device = gpu.render(&renderer, s.cid, time).expect("resident capped frame");
    for x in 10..87 {
        assert!(cpu.get(x, 30)[3] > 0.005 && device.get(x, 30)[3] > 0.005, "a hole at {x}: CPU {:?}, GPU {:?}", cpu.get(x, 30), device.get(x, 30));
    }
    same(&cpu, &device);
}

/// A 2 px shape about 4.7 px from one sample to the next is one streak, not separate copies.
#[test]
fn a_thin_paired_move_past_the_sample_limit_is_one_smear_on_both_backends() {
    let Some(gpu) = gpu() else { return };
    let (mut s, time) = scene(false, 0.0);
    let half = Tick::from_seconds_f64(0.5 / 30.0);
    let keys = |a, b, y| vec![Keyframe::new(time - half, Value::Vec3([a, y, 0.0])), Keyframe::new(time + half, Value::Vec3([b, y, 0.0]))];
    let inner_id = s.cid;
    let inner = s.p.comp_mut(inner_id).unwrap();
    inner.motion_blur_samples = 2;
    inner.motion_blur_adaptive_limit = 16;
    // 30 px at 20/3 percent; the shape moves 40 px and the precomp 30 px the same way
    set(&mut inner.layers[0], "transform/scale", Value::Vec3([20.0 / 3.0, 100.0, 100.0]));
    inner.layers[0].props.prop_mut("transform/position").unwrap().keys = keys(28.5, 68.5, 30.5);
    let mut outer = inner.clone();
    let mut precomp = build::layer(&mut s.p, &outer, "Thin precomp", LayerSource::Comp { item: inner_id }, (outer.width, outer.height), None);
    precomp.switches.collapse = true;
    precomp.switches.motion_blur = true;
    set(&mut precomp, "transform/anchor", Value::Vec3([0.0; 3]));
    precomp.props.prop_mut("transform/position").unwrap().keys = keys(-15.0, 15.0, 0.0);
    outer.layers = vec![precomp].into();
    s.cid = s.p.add_item("Thin paired motion", effectcraft_color::Label::Sandstone, None, effectcraft_project::ItemKind::Comp(outer.into()));
    let image = both(gpu, &s, time);
    for x in 16..82 {
        assert!(image.get(x, 30)[3] > 0.005, "separate copies, a hole at {x}: {:?}", image.get(x, 30));
    }
}

/// A collapsed shape 180 px wide whose paired move is past the sample limit (16, the least it can
/// be): its centre goes from `from + 2` to `from + 150`, about 10 px between samples, so from -28
/// every sample covers x = 32..64.
fn capped(from: f64) -> (Scene, effectcraft_project::ItemId, Tick) {
    let (mut s, time) = scene(false, 0.0);
    let half = Tick::from_seconds_f64(0.5 / 30.0);
    let keys = |a, b, y| vec![Keyframe::new(time - half, Value::Vec3([a, y, 0.0])), Keyframe::new(time + half, Value::Vec3([b, y, 0.0]))];
    let inner_id = s.cid;
    let inner = s.p.comp_mut(inner_id).unwrap();
    inner.motion_blur_samples = 2;
    inner.motion_blur_adaptive_limit = 16;
    set(&mut inner.layers[0], "transform/scale", Value::Vec3([600.0, 100.0, 100.0]));
    inner.layers[0].props.prop_mut("transform/position").unwrap().keys = keys(from, from + 152.0, 30.5);
    let mut outer = inner.clone();
    let mut precomp = build::layer(&mut s.p, &outer, "Capped precomp", LayerSource::Comp { item: inner_id }, (outer.width, outer.height), None);
    precomp.switches.collapse = true;
    precomp.switches.motion_blur = true;
    set(&mut precomp, "transform/anchor", Value::Vec3([0.0; 3]));
    precomp.props.prop_mut("transform/position").unwrap().keys = keys(2.0, -2.0, 0.0);
    outer.layers = vec![precomp].into();
    s.cid = s.p.add_item("Capped paired motion", effectcraft_color::Label::Sandstone, None, effectcraft_project::ItemKind::Comp(outer.into()));
    (s, inner_id, time)
}

/// The frame on the CPU and on the GPU, which must be the same.
fn both(gpu: &crate::Gpu, s: &Scene, time: Tick) -> Image {
    let cpu = Renderer::new(&s.p, &Pattern, RenderOpts::default()).comp_frame_cpu(s.cid, time);
    let mut renderer = Renderer::new(&s.p, &Pattern, RenderOpts { backend: Backend::Gpu, ..Default::default() });
    renderer.accel = Some(gpu);
    let device = gpu.render(&renderer, s.cid, time).expect("GPU frame");
    same(&cpu, &device);
    device
}

#[test]
fn a_sharp_backdrop_stays_hidden_under_a_capped_paired_move_on_both_backends() {
    use effectcraft_color::BlendMode;
    let Some(gpu) = gpu() else { return };
    for (case, mode, style) in
        [("Drop Shadow", BlendMode::Normal, true), ("Multiply", BlendMode::Multiply, false), ("Stencil Alpha", BlendMode::StencilAlpha, false)]
    {
        let (mut s, inner_id, time) = capped(-28.0);
        let mut next = s.p.next_id;
        let shape = &mut s.p.comp_mut(inner_id).unwrap().layers[0];
        shape.blend_mode = mode;
        let effectcraft_project::Node::Group(ramp) = &mut shape.props.sub_mut("effects").unwrap().children[0] else { panic!("ramp") };
        ramp.prop_mut("endColor").unwrap().value = Value::Color([0.0, 0.0, 0.0, 1.0]);
        if style {
            effectcraft_project::styles::add_style(shape, &mut effectcraft_project::build::Ids(&mut next), "dropShadow", &s.comp.global_light, true).unwrap();
        }
        s.p.next_id = next;
        let mut line = s.solid([1.0; 3], 1, 61);
        set(&mut line, "transform/position", Value::Vec3([48.5, 30.5, 0.0]));
        s.p.comp_mut(s.cid).unwrap().layers.push(line);
        let image = both(gpu, &s, time);
        let covered = image.get(48, 30);
        if mode == BlendMode::StencilAlpha {
            // (a stencil shows the line where it covers it, as sharp as it is)
            assert!(covered[0] > 0.98 && covered[3] > 0.99, "{case}: the stencil keeps the line: {covered:?}");
            assert!(image.get(50, 30)[3] < 1e-4, "{case}: the line stays sharp: {:?}", image.get(50, 30));
            assert!(image.get(48, 5)[3] < 1e-4, "{case}: the line is left off the layer: {:?}", image.get(48, 5));
        } else {
            assert!(covered[0] < 0.02 && covered[3] > 0.99, "{case}: the line shows through: {covered:?}");
        }
    }
}

#[test]
fn a_capped_paired_smear_stays_inside_its_track_matte_on_both_backends() {
    let Some(gpu) = gpu() else { return };
    let (mut s, inner_id, time) = capped(-28.0);
    // a 10 px matte at x = 43.5..53.5, moved at most 2 px by the precomp
    let mut matte = s.solid([1.0; 3], 10, 61);
    set(&mut matte, "transform/position", Value::Vec3([48.5, 30.5, 0.0]));
    matte.switches.video = false;
    let inner = s.p.comp_mut(inner_id).unwrap();
    inner.layers[0].track_matte = Some(effectcraft_project::TrackMatte { layer: matte.id, kind: effectcraft_project::MatteKind::Alpha });
    inner.layers.push(matte);
    let image = both(gpu, &s, time);
    assert!(image.get(48, 30)[3] > 0.99, "the matte keeps the shape: {:?}", image.get(48, 30));
    for x in (0..=40).chain(57..97) {
        assert!(image.get(x, 30)[3] < 1e-4, "light past the matte at {x}: {:?}", image.get(x, 30));
    }
}

/// Samples that land past the frame's edge are drawn and spread back into it, alike on both.
#[test]
fn a_capped_paired_smear_across_the_frame_edge_matches_on_both_backends() {
    let Some(gpu) = gpu() else { return };
    // its centre goes from 72 to 220 in a 97 px frame
    let (mut s, inner_id, time) = capped(70.0);
    set(&mut s.p.comp_mut(inner_id).unwrap().layers[0], "transform/scale", Value::Vec3([10.0, 100.0, 100.0]));
    let image = both(gpu, &s, time);
    assert!(image.get(96, 30)[3] > 0.005, "the streak reaches the edge: {:?}", image.get(96, 30));
}
