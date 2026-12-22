//! The compositions of a project as link targets, and a target's text back to a composition.
//!
//! A target is named by the composition's item id as text (`"12"`), which stays the same across
//! saves and renames, or, where no id matches, by the composition's exact name.
//!
//! Frames of a target are counted at [`rate`]: nearly always the composition's own frame rate.
//! [`frame_count`] and [`frame_time`] use that same rate, so the frame a client asks for by
//! number is the composition time the listing promised.

use craft_link::{AudioInfo, LinkError, Rate, TargetInfo};
use effectcraft_engine::Session;
use effectcraft_engine::project::{Comp, ItemId, Project, limits};
use effectcraft_engine::time::{FrameRate, Tick};

/// What names a composition in a project: its item id.
pub type CompId = ItemId;

/// Sample rate a target's sound is listed with. A client may ask for any rate; the mix is made at
/// the rate asked for.
pub const SAMPLE_RATE: u32 = 48_000;
/// A composition's mix is stereo.
pub const CHANNELS: u16 = 2;

/// Every composition of the session's project, in id order.
pub fn targets(session: &Session) -> Vec<TargetInfo> {
    targets_in(&session.project)
}

/// The composition `target` names in the session's project: first by id, then by exact name.
pub fn resolve(session: &Session, target: &str) -> Result<CompId, LinkError> {
    resolve_in(&session.project, target)
}

/// Show the composition `target` names in the session's project, as Edit Original in the other
/// application asked ([`craft_link::proto::OPEN_TARGET_ENV`]): it opens in the Composition panel
/// and the Timeline, in front of the one the project was saved with.
pub fn open_target(session: &mut Session, target: &str) -> Result<CompId, LinkError> {
    let comp = resolve(session, target)?;
    session.execute("comp.open", serde_json::json!({"comp": comp.0})).map_err(|e| LinkError::Remote(e.to_string()))?;
    Ok(comp)
}

/// [`open_target`] for the composition this application was started to show
/// ([`craft_link::proto::OPEN_TARGET_ENV`]); `None` when it was started without one.
pub fn open_requested_target(session: &mut Session) -> Option<Result<CompId, LinkError>> {
    let target = std::env::var(craft_link::proto::OPEN_TARGET_ENV).ok().filter(|t| !t.is_empty())?;
    Some(open_target(session, &target))
}

/// Every composition of `project`, in id order (folders, footage and solids are not targets).
pub fn targets_in(project: &Project) -> Vec<TargetInfo> {
    project
        .items
        .values()
        .filter_map(|item| {
            let comp = item.as_comp()?;
            let sound = effectcraft_engine::render::audio::comp_has_audio(project, item.id);
            Some(TargetInfo {
                id: item.id.0.to_string(),
                name: item.name.clone(),
                width: comp.width,
                height: comp.height,
                frame_rate: rate(comp),
                frames: frame_count(comp),
                has_alpha: true,
                audio: sound.then_some(AudioInfo { sample_rate: SAMPLE_RATE, channels: CHANNELS }),
            })
        })
        .collect()
}

/// The composition `target` names in `project`: the one with that id, else the first one (in id
/// order) with exactly that name. Never the active composition: a helper has none.
///
/// The id is tried first, so a composition named `12` does not hide composition 12, which the
/// link file means. Only the spelling a listing gives counts as an id: `012` is a name.
pub fn resolve_in(project: &Project, target: &str) -> Result<CompId, LinkError> {
    let by_id = digits_id(target).map(ItemId).filter(|id| project.comp(*id).is_some());
    by_id
        .or_else(|| project.items.values().find(|item| item.name == target && item.as_comp().is_some()).map(|item| item.id))
        .ok_or_else(|| LinkError::Remote(no_composition(target)))
}

/// Most characters of an unknown target repeated in the error: a request may carry any text.
const SHOWN: usize = 80;

/// The sentence for a target that names no composition. English, as every `LinkError` text is;
/// the sentence is constant and the target follows the colon, so a client can translate it.
fn no_composition(target: &str) -> String {
    let shown: String = target.chars().take(SHOWN).collect();
    format!("no composition with this id or name in the EffectCraft project: {shown:?}")
}

/// The frame rate a composition is listed with.
pub fn rate(comp: &Comp) -> Rate {
    link_rate(comp).1
}

/// Length of a composition in frames at [`rate`], at least one: every frame that starts inside it,
/// as an export counts them, so a part of a frame at the end is a frame of its own.
pub fn frame_count(comp: &Comp) -> i64 {
    let rate = link_rate(comp).0;
    let whole = rate.frame_at(comp.duration);
    whole.saturating_add(i64::from(rate.tick_of(whole) < comp.duration)).max(1)
}

/// Composition time of frame `frame` counted from 0 at [`rate`]. A frame before 0 is the first
/// frame and one past the end is the last, as the protocol says.
pub fn frame_time(comp: &Comp, frame: i64) -> Tick {
    let last = frame_count(comp) - 1;
    link_rate(comp).0.tick_of(frame.clamp(0, last))
}

/// The rate the link counts a composition's frames in, as the engine's fraction and as the
/// protocol's.
///
/// It is the composition's own rate. The protocol holds a rate in two 32-bit numbers and the
/// engine in two 64-bit ones, so a rate whose reduced fraction does not fit (every preset fits)
/// is replaced by the nearest rate in thousandths of a frame a second, and the frames are counted
/// at that rate, since that is the rate the client plays them at.
fn link_rate(comp: &Comp) -> (FrameRate, Rate) {
    let own = limits::frame_rate(comp.frame_rate, FrameRate::FPS_29_97);
    let own = FrameRate::new(own.num, own.den);
    if let Some(rate) = as_rate(own) {
        return (own, rate);
    }
    let near = FrameRate::from_f64(own.as_f64());
    match as_rate(near) {
        Some(rate) => (near, rate),
        None => (FrameRate::FPS_29_97, Rate { num: 30_000, den: 1001 }),
    }
}

/// `r` in the protocol's 32-bit numbers, when both are positive and fit.
fn as_rate(r: FrameRate) -> Option<Rate> {
    let num = u32::try_from(r.num).ok().filter(|n| *n > 0)?;
    let den = u32::try_from(r.den).ok().filter(|d| *d > 0)?;
    Some(Rate { num, den })
}

/// An id as a listing spells it (`"98"` is 98): ASCII digits with no zero in front. Anything else
/// (a name, a sign, `"010"`, which only a composition's name can be) is `None`.
fn digits_id(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if text.len() > 1 && text.starts_with('0') {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use craft_link::LinkError;
    use effectcraft_engine::color::Label;
    use effectcraft_engine::project::{Comp, Footage, FootageKind, ItemId, ItemKind, LayerSource, Project, Solid, build};
    use effectcraft_engine::time::{FrameRate, Tick};

    use super::{frame_count, frame_time, open_target, rate, resolve_in, targets_in};

    fn comp(seconds: f64) -> Comp {
        Comp::new(320, 180, FrameRate::FPS_25, Tick::from_seconds_f64(seconds))
    }

    fn add_comp(p: &mut Project, name: &str, c: Comp) -> ItemId {
        p.add_item(name, Label::Red, None, ItemKind::Comp(c.into()))
    }

    /// A composition holding one layer of a sound file.
    fn comp_with_sound(p: &mut Project) -> Comp {
        let sound = Footage { path: "x.wav".into(), kind: FootageKind::Audio, duration: Tick::from_seconds_f64(2.0), has_audio: true, ..Default::default() };
        let item = p.add_item("x.wav", Label::Red, None, ItemKind::Footage(sound));
        let mut c = comp(2.0);
        let layer = build::layer(p, &c, "x.wav", LayerSource::Footage { item }, (0, 0), None);
        c.layers = vec![layer].into();
        c
    }

    #[test]
    fn only_compositions_are_targets_and_each_listed_id_resolves_to_its_own() {
        let mut p = Project::default();
        p.add_item("Folder", Label::Red, None, ItemKind::Folder);
        let solid = p.add_item("Solid", Label::Red, None, ItemKind::Solid(Solid { color: [1.0; 3], width: 8, height: 8, pixel_aspect: 1.0 }));
        let a = add_comp(&mut p, "Intro", comp(2.0));
        let b = add_comp(&mut p, "Outro", comp(4.0));

        let listed = targets_in(&p);
        assert_eq!(listed.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Intro", "Outro"]);
        assert_eq!(resolve_in(&p, &listed[0].id), Ok(a));
        assert_eq!(resolve_in(&p, &listed[1].id), Ok(b));
        assert_eq!((listed[0].width, listed[0].height), (320, 180));
        assert!(listed[1].frames > listed[0].frames, "the longer composition has more frames");
        assert!(listed.iter().all(|t| t.has_alpha));
        // A solid has an id and a name too, but it is not a composition.
        assert!(resolve_in(&p, &solid.0.to_string()).is_err());
        assert!(resolve_in(&p, "Solid").is_err());
    }

    #[test]
    fn a_target_is_an_id_first_and_a_name_where_no_id_matches() {
        let mut p = Project::default();
        let first = add_comp(&mut p, "Intro", comp(2.0));
        // Named with the digits of the first one's id: the id still means the first one.
        let named_like_an_id = add_comp(&mut p, &first.0.to_string(), comp(2.0));
        let twin = add_comp(&mut p, "Intro", comp(2.0));
        assert_ne!(first, named_like_an_id);

        assert_eq!(resolve_in(&p, &first.0.to_string()), Ok(first));
        assert_eq!(resolve_in(&p, "Intro"), Ok(first), "of two compositions with one name, the lower id");
        assert_eq!(resolve_in(&p, &twin.0.to_string()), Ok(twin));
        // The exact name only, and no number that is not a composition's.
        for unknown in ["intro", "Intro ", "", "999999", "+1", "-1"] {
            match resolve_in(&p, unknown) {
                Err(LinkError::Remote(message)) => assert!(message.starts_with("no composition"), "{message}"),
                other => panic!("{unknown:?} resolved to {other:?}"),
            }
        }
        // A request may carry any text as a target: the answer does not grow with it.
        let long = "x".repeat(100_000);
        assert!(matches!(resolve_in(&p, &long), Err(LinkError::Remote(message)) if message.len() < long.len()));
        // An id is spelled as the listing spells it: with a zero in front the text is a name (a
        // shot named `010` is not hidden by item 10).
        let padded = format!("0{}", first.0);
        assert!(resolve_in(&p, &padded).is_err());
        let shot = add_comp(&mut p, &padded, comp(2.0));
        assert_eq!(resolve_in(&p, &padded), Ok(shot));
    }

    #[test]
    fn a_composition_is_listed_with_sound_only_when_a_layer_has_some() {
        let mut p = Project::default();
        let silent = add_comp(&mut p, "Silent", comp(2.0));
        let c = comp_with_sound(&mut p);
        let loud = add_comp(&mut p, "Loud", c);

        let listed = targets_in(&p);
        let of = |id: ItemId| listed.iter().find(|t| t.id == id.0.to_string()).map(|t| t.audio);
        assert_eq!(of(silent), Some(None));
        let audio = of(loud).flatten().expect("the composition with a sound layer lists audio");
        assert!(audio.sample_rate > 0 && audio.channels > 0);
    }

    #[test]
    fn frames_are_counted_at_the_listed_rate_and_stay_inside_the_composition() {
        // 29.97: the fraction is kept, not rounded to 30.
        let ntsc = Comp::new(320, 180, FrameRate::FPS_29_97, Tick::from_seconds_f64(10.0));
        assert_eq!((rate(&ntsc).num, rate(&ntsc).den), (30_000, 1001));
        // A rate whose fraction does not fit the protocol's numbers is listed by a near one.
        let odd = Comp::new(320, 180, FrameRate { num: 10_000_000_000, den: 400_000_001 }, Tick::from_seconds_f64(10.0));
        assert!(rate(&odd).den > 0 && (rate(&odd).fps() - odd.frame_rate.as_f64()).abs() < 0.01);

        for c in [comp(2.0), ntsc, odd, comp(0.0)] {
            let n = frame_count(&c);
            assert!(n >= 1);
            assert_eq!(frame_time(&c, 0), Tick::ZERO);
            assert_eq!(frame_time(&c, -5), frame_time(&c, 0), "before the start is the first frame");
            assert_eq!(frame_time(&c, n + 5), frame_time(&c, n - 1), "past the end is the last frame");
            assert!(frame_time(&c, n - 1) < c.duration.max(Tick(1)), "the last frame starts inside the composition");
            if n > 1 {
                assert!(frame_time(&c, 1) > frame_time(&c, 0));
            }
        }
    }

    #[test]
    fn a_part_of_a_frame_at_the_end_is_a_frame() {
        // 25 fps: two seconds are 50 frames, and 10 ms more start a 51st.
        assert_eq!(frame_count(&comp(2.0)), 50);
        let longer = comp(2.01);
        assert_eq!(frame_count(&longer), 51);
        assert!(frame_time(&longer, 50) < longer.duration);
    }

    #[test]
    fn edit_original_shows_the_linked_composition_not_the_one_saved_in_front() {
        let mut p = Project::default();
        let linked = add_comp(&mut p, "Title", comp(2.0));
        let other = add_comp(&mut p, "Main", comp(4.0));
        let mut s = effectcraft_engine::Session { project: p.into(), ..Default::default() };
        s.execute("comp.open", serde_json::json!({"comp": other.0})).unwrap();
        assert_eq!(s.state.active_comp, Some(other));

        assert_eq!(open_target(&mut s, &linked.0.to_string()), Ok(linked));
        assert_eq!(s.state.active_comp, Some(linked));
        // A target the project does not hold leaves the panels as they were.
        assert!(open_target(&mut s, "999999").is_err());
        assert_eq!(s.state.active_comp, Some(linked));
    }
}
