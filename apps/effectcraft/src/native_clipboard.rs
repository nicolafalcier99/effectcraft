use craft_host::Wake;
use craft_platform::clipboard::{Clipboard, ClipboardLimits, ClipboardProbe, SVG, SystemClipboard};
use effectcraft_ui_egui::{ClipboardSvgOffer, ClipboardSvgRead, Hooks};
use std::sync::{Arc, mpsc};
use winit::window::Window;

pub fn install(hooks: &mut Hooks, ctx: &egui::Context, window: Option<Arc<Window>>) -> Option<ClipboardProbe> {
    let read_window = window.clone();
    let mut limits = ClipboardLimits::DEFAULT;
    limits.text_bytes = 64 << 20;
    let mut clipboard = Clipboard::new(SystemClipboard::new().with_wayland_display(read_window)).limits(limits);
    let repaint = ctx.clone();
    hooks.clipboard_svg = Some(serve(
        move |event_text, bitmap| read_offer(&mut clipboard, event_text, bitmap),
        move || repaint.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden),
    )?);
    let repaint = ctx.clone();
    ClipboardProbe::start(
        Box::new(move || Box::new(SystemClipboard::new().with_wayland_display(window))),
        vec![SVG],
        Wake::new(move || repaint.request_repaint()),
    )
}

/// The paste hook: `read` runs for each Paste and `repaint` once its answer can be taken.
///
/// Not on macOS: NSPasteboard is not safe to use from two threads, and the menu bar reads it on the
/// thread that draws, so a paste is read there too, inside the call.
#[cfg(target_os = "macos")]
fn serve(
    mut read: impl FnMut(Option<&str>, Option<&egui::ColorImage>) -> ClipboardSvgOffer + 'static,
    repaint: impl Fn() + 'static,
) -> Option<ClipboardSvgRead> {
    Some(Box::new(move |event_text, bitmap| {
        let (answer, result) = mpsc::channel();
        answer.send(read(event_text.as_deref(), bitmap.as_deref())).ok()?;
        repaint();
        Some(result)
    }))
}

/// The paste hook: `read` runs on a worker for each Paste, so a clipboard owner that is slow to
/// answer never stalls a frame, and `repaint` runs once its answer can be taken.
#[cfg(not(target_os = "macos"))]
fn serve(
    mut read: impl FnMut(Option<&str>, Option<&egui::ColorImage>) -> ClipboardSvgOffer + Send + 'static,
    repaint: impl Fn() + Send + 'static,
) -> Option<ClipboardSvgRead> {
    let (requests, pending) = mpsc::sync_channel::<(Option<String>, Option<Arc<egui::ColorImage>>, mpsc::Sender<ClipboardSvgOffer>)>(1);
    std::thread::Builder::new()
        .name("effectcraft-svg-clipboard".into())
        .spawn(move || {
            while let Ok((event_text, bitmap, answer)) = pending.recv() {
                let result = read(event_text.as_deref(), bitmap.as_deref());
                if answer.send(result).is_ok() {
                    repaint();
                }
            }
        })
        .ok()?;
    Some(Box::new(move |event_text, bitmap| {
        let (answer, result) = mpsc::channel();
        requests.try_send((event_text, bitmap, answer)).ok()?;
        Some(result)
    }))
}

fn read_offer(clipboard: &mut Clipboard, event_text: Option<&str>, bitmap: Option<&egui::ColorImage>) -> ClipboardSvgOffer {
    let (text, text_error) = match clipboard.read_text() {
        Ok(text) => (text, None),
        Err(error) => (None, Some(error.to_string())),
    };
    let matches_event = |current: Option<&str>| event_text.is_none_or(|event| current.is_some_and(|current| event.lines().eq(current.lines())));
    if text_error.is_none() && !matches_event(text.as_deref()) {
        return ClipboardSvgOffer { changed: true, ..Default::default() };
    }
    let read = clipboard.try_read_later(&[SVG]);
    if let Some(image) = bitmap
        && (read.as_ref().is_ok_and(Option::is_some) || text.is_some())
        && !original_bitmap(clipboard, image)
    {
        return ClipboardSvgOffer { changed: true, ..Default::default() };
    }
    let svg = read.and_then(|read| read.map_or(Ok(None), |read| read()));
    if svg.as_ref().is_ok_and(Option::is_some) {
        if let Ok(current) = clipboard.read_text()
            && (!matches_event(current.as_deref()) || text_error.is_none() && text != current)
        {
            return ClipboardSvgOffer { changed: true, ..Default::default() };
        }
        if bitmap.is_some_and(|image| !original_bitmap(clipboard, image)) {
            return ClipboardSvgOffer { changed: true, ..Default::default() };
        }
    }
    let svg =
        svg.map_err(|error| error.to_string()).and_then(|svg| svg.map(|flavor| String::from_utf8(flavor.data)).transpose().map_err(|error| error.to_string()));
    match svg {
        Ok(None) => ClipboardSvgOffer { text, error: text_error, ..Default::default() },
        Ok(svg) => ClipboardSvgOffer { svg, text, ..Default::default() },
        Err(error) => ClipboardSvgOffer { text, error: Some(error), ..Default::default() },
    }
}

fn original_bitmap(clipboard: &mut Clipboard, image: &egui::ColorImage) -> bool {
    let Ok(Some(current)) = clipboard.read_image() else { return false };
    image.size == [current.width as usize, current.height as usize]
        && image.pixels.iter().copied().eq(current.rgba.as_chunks::<4>().0.iter().map(|&[r, g, b, a]| egui::Color32::from_rgba_unmultiplied(r, g, b, a)))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    // NSPasteboard is not safe to use from two threads: reading a paste off the thread that draws, while that
    // thread looked at the clipboard, crashes. The reader here stands in for the pasteboard one and reads nothing.
    #[test]
    fn a_paste_reads_the_clipboard_on_the_thread_that_asked() {
        let (ran, readers) = mpsc::channel();
        let (repaint, repainted) = mpsc::channel();
        let mut paste = serve(
            move |_, _| {
                ran.send(std::thread::current().id()).unwrap();
                ClipboardSvgOffer { text: Some("pasted".into()), ..Default::default() }
            },
            move || repaint.send(()).unwrap(),
        )
        .unwrap();
        let answer = paste(None, None).unwrap().recv().unwrap();
        assert_eq!(answer.text.as_deref(), Some("pasted"));
        repainted.recv().unwrap();
        assert_eq!(readers.recv().unwrap(), std::thread::current().id(), "the pasteboard was read off the calling thread");
    }
}
