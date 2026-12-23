//! The sound of a composition for the other application: `craft_link::Op::Audio`.
//!
//! The mix is the one the preview and the exporter play ([`try_mix_comp`]: Audio switch, solo,
//! Audio Levels, audio effects, precompositions, time stretch), asked for by sample index at the rate
//! the client names, always stereo. Outside the composition, `[0, duration)`, it is silence, and
//! so is a composition with nothing audible: [`try_mix_comp`] alone would go on playing layers
//! whose in and out points reach past the composition's ends. A linked sequence that does not
//! answer is an error, as in an export, not silence.

use craft_link::{AudioData, LinkError};
use effectcraft_engine::project::{ItemId, Project};
use effectcraft_engine::render::audio::{comp_has_audio, try_mix_comp};
use effectcraft_engine::render::{ExprHost, FootageSource, RuledFootage};
use effectcraft_engine::time::{TICKS_PER_SECOND, Tick};

use crate::project_cache::Loaded;
use crate::targets;

/// Channels of every answer: the mix is stereo.
pub const CHANNELS: u16 = 2;

/// The longest piece of audio one request is answered with, in seconds. A longer request gets
/// its first [`MAX_SECONDS`] seconds: `AudioData::frames` says how many frames came back.
pub const MAX_SECONDS: u32 = 10;

/// The lowest sample rate mixed.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// The highest sample rate mixed. With [`MAX_SECONDS`] it bounds what one answer holds (about
/// 30 MB of samples).
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// The most audio frames one request at `sample_rate` is answered with.
pub fn max_frames(sample_rate: u32) -> u32 {
    sample_rate.saturating_mul(MAX_SECONDS)
}

/// `frames` audio frames (at most [`max_frames`]) of composition `target` from sample index
/// `start` at `sample_rate`, as interleaved stereo. Silence before the composition's start, past
/// its end, and for a composition with no sound.
///
/// `target` is a composition's id or name, as `targets::resolve` takes it. The stamp is the
/// loaded project's: the caller reloads a changed project file before it calls this.
pub fn audio(loaded: &mut Loaded, target: &str, start: i64, frames: u32, sample_rate: u32) -> Result<AudioData, LinkError> {
    if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
        // A constant sentence, the number after the colon: the client can translate the sentence.
        return Err(LinkError::Remote(format!("EffectCraft mixes audio at {MIN_SAMPLE_RATE} to {MAX_SAMPLE_RATE} Hz only, not at: {sample_rate}")));
    }
    let session = &loaded.session;
    let comp = targets::resolve(session, target)?;
    let frames = frames.min(max_frames(sample_rate));
    let samples = mix_range(&session.project, session.footage.as_ref(), session.expr.as_deref(), comp, start, frames, sample_rate)?;
    Ok(AudioData { stamp: loaded.stamp, sample_rate, channels: CHANNELS, frames, samples })
}

/// The mix of `comp` for sample indices `start .. start + frames` at `rate` Hz, interleaved
/// stereo, `frames * 2` values long. Samples outside the composition's `[0, duration)` are
/// silence. Fails when `comp` is not a composition of `project`, or when a linked sequence it
/// plays did not answer twice.
///
/// The range is mixed in blocks of a second, as the exporter mixes a sound file, so memory stays
/// small whatever the length. A sample that is not a number (a broken effect) is sent as silence.
pub fn mix_range(
    project: &Project,
    footage: &dyn FootageSource,
    expr: Option<&dyn ExprHost>,
    comp: ItemId,
    start: i64,
    frames: u32,
    rate: u32,
) -> Result<Vec<f32>, LinkError> {
    let Some(c) = project.comp(comp) else {
        return Err(LinkError::Remote(format!("composition {} is not in the project", comp.0)));
    };
    let n = usize::try_from(frames).unwrap_or(usize::MAX);
    let mut out = vec![0.0f32; n.saturating_mul(2)];
    if rate == 0 || n == 0 {
        return Ok(out);
    }
    // The part of the request that falls inside the composition, as sample indices.
    let a = start.max(0);
    let b = start.saturating_add(i64::from(frames)).min(samples_ceil(c.duration, rate));
    if a >= b || !comp_has_audio(project, comp) {
        return Ok(out);
    }
    // One rule for the whole request: after its first failure nothing is waited for.
    let linked = RuledFootage { inner: footage, failure: Default::default(), stop: None };
    let block = i64::from(rate);
    let mut at = a;
    while at < b {
        let k = (b - at).min(block);
        let want = usize::try_from(k).unwrap_or(0);
        let mixed = try_mix_comp(project, &linked, expr, comp, (sample_tick(at, rate), want), rate, linked.rule()).map_err(LinkError::Remote)?;
        // `at - start` is within 0..frames here: `at` is at least `start` and below `b`.
        let offset = usize::try_from(at - start).unwrap_or(usize::MAX).saturating_mul(2);
        if let Some(dst) = out.get_mut(offset..offset.saturating_add(want.saturating_mul(2))) {
            for (d, s) in dst.iter_mut().zip(&mixed) {
                *d = if s.is_finite() { *s } else { 0.0 };
            }
        }
        at += k;
    }
    Ok(out)
}

/// The first sample index at `rate` that is at or after time `t`: a composition of length `t`
/// holds the samples below it.
fn samples_ceil(t: Tick, rate: u32) -> i64 {
    let n = i128::from(t.0) * i128::from(rate);
    let d = i128::from(TICKS_PER_SECOND);
    let q = n.div_euclid(d) + i128::from(n.rem_euclid(d) != 0);
    i64::try_from(q).unwrap_or(if q < 0 { i64::MIN } else { i64::MAX })
}

/// The time [`try_mix_comp`] starts sample `i` at: it floors its start to a sample, and
/// [`Tick::from_units`] rounds down, so at a rate that does not divide the tick clock the
/// earliest tick of sample `i` is one further (the exporter does the same).
fn sample_tick(i: i64, rate: u32) -> Tick {
    let t = Tick::from_units(i, i64::from(rate));
    if t.to_units_floor(i64::from(rate)) < i { Tick(t.0.saturating_add(1)) } else { t }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use effectcraft_engine::color::Label;
    use effectcraft_engine::project::{Comp, Footage, FootageKind, ItemKind, LayerSource, build};
    use effectcraft_engine::render::Image;
    use effectcraft_engine::time::FrameRate;

    use super::*;

    /// Sound that never ends: every sample is 0.25 (left) and -0.25 (right).
    struct Dc;
    impl FootageSource for Dc {
        fn frame(&self, _: ItemId, _: &Footage, _: Tick) -> Option<Arc<Image>> {
            None
        }
        fn audio(&self, _: ItemId, _: &Footage, _: Tick, frames: usize, _: u32) -> Option<Vec<f32>> {
            Some((0..frames).flat_map(|_| [0.25, -0.25]).collect())
        }
    }

    /// A project with a two second composition. With `sound`, it holds one sound layer that
    /// starts a second before the composition and ends eight seconds after it.
    fn project(sound: bool) -> (Project, ItemId) {
        let mut p = Project::default();
        let mut comp = Comp::new(64, 64, FrameRate::new(25, 1), Tick::from_seconds_f64(2.0));
        if sound {
            let f = Footage {
                path: "x.wav".into(),
                kind: FootageKind::Audio,
                duration: Tick::from_seconds_f64(60.0),
                has_video: false,
                has_audio: true,
                ..Default::default()
            };
            let fid = p.add_item("x.wav", Label::SeaFoam, None, ItemKind::Footage(f));
            let mut l = build::layer(&mut p, &comp, "a", LayerSource::Footage { item: fid }, (0, 0), None);
            l.in_point = Tick::from_seconds_f64(-1.0);
            l.out_point = Tick::from_seconds_f64(10.0);
            comp.layers = vec![l].into();
        }
        let cid = p.add_item("C", Label::Sandstone, None, ItemKind::Comp(comp.into()));
        (p, cid)
    }

    #[test]
    fn sound_inside_the_composition_silence_outside() {
        let (p, cid) = project(true);
        // Half a second before the composition to half a second after it, at 1000 Hz.
        let m = mix_range(&p, &Dc, None, cid, -500, 3000, 1000).expect("the composition is there");
        assert_eq!(m.len(), 6000);
        for (i, f) in m.as_chunks::<2>().0.iter().enumerate() {
            let inside = (500..2500).contains(&i);
            let (l, r) = if inside { (0.25, -0.25) } else { (0.0, 0.0) };
            assert!((f[0] - l).abs() < 1e-4 && (f[1] - r).abs() < 1e-4, "frame {i}: {} {}", f[0], f[1]);
        }
    }

    #[test]
    fn a_request_wholly_outside_is_silence_of_the_length_asked_for() {
        let (p, cid) = project(true);
        for start in [-10_000, 2000, i64::MAX - 5] {
            let m = mix_range(&p, &Dc, None, cid, start, 480, 1000).expect("the composition is there");
            assert_eq!(m.len(), 960);
            assert!(m.iter().all(|s| *s == 0.0), "from {start}");
        }
    }

    #[test]
    fn a_composition_with_no_sound_is_silence() {
        let (p, cid) = project(false);
        let m = mix_range(&p, &Dc, None, cid, 0, 1000, 48_000).expect("the composition is there");
        assert_eq!(m.len(), 2000);
        assert!(m.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn a_rate_that_does_not_divide_the_tick_clock_keeps_its_samples() {
        let (p, cid) = project(true);
        // 2 s at 7001 Hz: samples 0..14002 are inside.
        let m = mix_range(&p, &Dc, None, cid, 14_000, 4, 7001).expect("the composition is there");
        assert!((m[0] - 0.25).abs() < 1e-4 && (m[2] - 0.25).abs() < 1e-4, "{m:?}");
        assert!(m[4] == 0.0 && m[6] == 0.0, "{m:?}");
    }

    /// A linked sequence whose first `.0` sound reads are not answered.
    struct Unanswered(std::sync::atomic::AtomicUsize);

    impl FootageSource for Unanswered {
        fn frame(&self, _: ItemId, _: &Footage, _: Tick) -> Option<Arc<Image>> {
            None
        }
        fn try_audio(&self, _: ItemId, _: &Footage, _: Tick, frames: usize, _: u32) -> Result<Option<Vec<f32>>, String> {
            use std::sync::atomic::Ordering::SeqCst;
            if self.0.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok() {
                effectcraft_engine::render::note_link_failure("FilmCraft did not answer", std::time::Duration::from_millis(5));
                return Err("I/O error: FilmCraft did not answer".into());
            }
            Ok(Some(vec![0.25; frames * 2]))
        }
    }

    #[test]
    fn sound_without_its_linked_sequence_is_an_error_not_silence() {
        let (p, cid) = project(true);
        let once = Unanswered(1.into());
        let m = mix_range(&p, &once, None, cid, 0, 100, 1000).expect("the second answer completes the sound");
        assert!(m.iter().all(|s| (s - 0.25).abs() < 1e-4), "{m:?}");
        let never = Unanswered(usize::MAX.into());
        let why = mix_range(&p, &never, None, cid, 0, 100, 1000).expect_err("the sound is missing").to_string();
        assert!(why.contains("x.wav") && why.contains("did not answer"), "{why}");
    }

    #[test]
    fn an_unknown_composition_is_an_error() {
        let (p, _) = project(true);
        assert!(matches!(mix_range(&p, &Dc, None, ItemId(999_999), 0, 10, 48_000), Err(LinkError::Remote(_))));
    }

    #[test]
    fn sample_times() {
        assert_eq!(samples_ceil(Tick::from_seconds_f64(2.0), 48_000), 96_000);
        assert_eq!(samples_ceil(Tick(1), 48_000), 1);
        assert_eq!(samples_ceil(Tick::ZERO, 48_000), 0);
        for rate in [44_100u32, 48_000, 7001, 1000] {
            for i in [0i64, 1, 7, 12_345] {
                assert_eq!(sample_tick(i, rate).to_units_floor(i64::from(rate)), i, "sample {i} at {rate} Hz");
            }
        }
    }
}
