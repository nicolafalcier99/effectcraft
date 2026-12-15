//! How a message is written to and read from a byte stream.
//!
//! A message is one line of JSON, a newline, and then its payload. The JSON holds no raw newline
//! (inside a string a newline is written as `\n`), so the first newline byte ends the line. Only a
//! response has a payload: its `bytes` field says how many bytes follow the newline, and the next
//! message starts right after them.
//!
//! ```text
//! {"id":7,"op":"frame","project":"/a/b.ecproj","target":"12","frame":40}\n
//! {"id":7,"bytes":8294400,"kind":"frame","stamp":{...},"width":1920,...}\n<8294400 bytes>
//! ```
//!
//! A reader never trusts the other side with its memory: a line longer than [`MAX_HEADER`] and a
//! payload longer than [`MAX_PAYLOAD`] are refused before they are read.

use std::io::{self, BufRead, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::proto::{Request, Response};

/// The longest JSON line, in bytes, without its newline.
pub const MAX_HEADER: usize = 1 << 20;
/// The longest payload, in bytes.
pub const MAX_PAYLOAD: u64 = 1 << 31;

/// How much of a line that could not be read is quoted in the error.
const QUOTED: usize = 80;
/// The most room made for a payload before any of it has arrived.
const RESERVED: usize = 64 << 20;

/// Writes a request as one line and flushes.
///
/// A request whose line would be longer than [`MAX_HEADER`] is refused with `InvalidInput` and
/// nothing is written.
pub fn write_request(w: &mut impl Write, req: &Request) -> io::Result<()> {
    let line = to_line(req, "request")?;
    w.write_all(&line)?;
    w.flush()
}

/// Reads the next request.
///
/// `Ok(None)` when the input ends before the first byte of a request: the client is gone. A line
/// that is not a request (not UTF-8, not JSON, not this protocol, or longer than [`MAX_HEADER`])
/// is `InvalidData`; the whole line is consumed, so the next call reads the line after it. Input
/// that ends inside a line is `UnexpectedEof`.
pub fn read_request(r: &mut impl BufRead) -> io::Result<Option<Request>> {
    match read_line(r)? {
        Line::End => Ok(None),
        Line::Whole(line) => from_line(&line, "request").map(Some),
        Line::TooLong => {
            // Drop the rest of the line, so one bad line is one error and not several.
            r.skip_until(b'\n')?;
            Err(invalid(format!("the request line is longer than {MAX_HEADER} bytes")))
        }
    }
}

/// Writes a response as one line followed by `payload`, and flushes.
///
/// The line's `bytes` is the length of `payload`, whatever `resp.bytes` holds. A response whose
/// line would be longer than [`MAX_HEADER`] or whose payload is longer than [`MAX_PAYLOAD`] is
/// refused with `InvalidInput` and nothing is written, so the stream stays usable (for an error
/// response in its place).
pub fn write_response(w: &mut impl Write, resp: &Response, payload: &[u8]) -> io::Result<()> {
    let bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
    if bytes > MAX_PAYLOAD {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("a payload of {bytes} bytes is more than the {MAX_PAYLOAD} a response can carry")));
    }
    let mut resp = resp.clone();
    resp.bytes = bytes;
    let line = to_line(&resp, "response")?;
    w.write_all(&line)?;
    w.write_all(payload)?;
    w.flush()
}

/// Reads the next response and its payload (`payload.len() == response.bytes`).
///
/// A line that is not a response, a line longer than [`MAX_HEADER`] and a payload announced as
/// longer than [`MAX_PAYLOAD`] are `InvalidData`. Input that ends before the response is whole,
/// also before its first byte, is `UnexpectedEof`. After any error the stream is not at the start
/// of a message any more: the caller ends the helper.
pub fn read_response(r: &mut impl BufRead) -> io::Result<(Response, Vec<u8>)> {
    let line = match read_line(r)? {
        Line::Whole(line) => line,
        Line::End => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the input ended where a response was expected")),
        Line::TooLong => return Err(invalid(format!("the response line is longer than {MAX_HEADER} bytes"))),
    };
    let resp: Response = from_line(&line, "response")?;
    if resp.bytes > MAX_PAYLOAD {
        return Err(invalid(format!("the response announces a payload of {} bytes, more than the {MAX_PAYLOAD} allowed", resp.bytes)));
    }
    let payload = read_payload(r, resp.bytes)?;
    Ok((resp, payload))
}

/// What [`read_line`] found.
enum Line {
    /// The input ended before any byte.
    End,
    /// A line, without its newline.
    Whole(Vec<u8>),
    /// More than [`MAX_HEADER`] bytes came with no newline. The reader stands inside the line.
    TooLong,
}

/// Reads up to the next newline, holding at most [`MAX_HEADER`] + 1 bytes.
fn read_line(r: &mut impl BufRead) -> io::Result<Line> {
    // The longest line and its newline.
    let most = u64::try_from(MAX_HEADER).unwrap_or(u64::MAX).saturating_add(1);
    let mut line = Vec::new();
    Read::take(&mut *r, most).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(Line::End);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        return Ok(Line::Whole(line));
    }
    if line.len() > MAX_HEADER {
        return Ok(Line::TooLong);
    }
    Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the input ended inside a line"))
}

/// Reads exactly `bytes` bytes of payload.
fn read_payload(r: &mut impl BufRead, bytes: u64) -> io::Result<Vec<u8>> {
    let want = usize::try_from(bytes).map_err(|_| invalid(format!("a payload of {bytes} bytes does not fit in memory here")))?;
    let mut payload = Vec::new();
    // One allocation for a frame up to 4096 x 4096. A header that announces more gets no more
    // room than this before its bytes have come: the vector then grows with what arrives.
    payload
        .try_reserve_exact(want.min(RESERVED))
        .map_err(|e| io::Error::new(io::ErrorKind::OutOfMemory, format!("no memory for a payload of {bytes} bytes: {e}")))?;
    Read::take(&mut *r, bytes).read_to_end(&mut payload)?;
    if payload.len() != want {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("the input ended after {} of {want} bytes of payload", payload.len())));
    }
    Ok(payload)
}

/// One message as its JSON line, newline included.
fn to_line(message: &impl Serialize, what: &str) -> io::Result<Vec<u8>> {
    // serde_json writes a newline inside a string as the two characters `\n`, never raw.
    let mut line =
        serde_json::to_vec(message).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("the {what} cannot be written as JSON: {e}")))?;
    if line.len() > MAX_HEADER {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("the {what} line would be {} bytes, more than the {MAX_HEADER} allowed", line.len())));
    }
    line.push(b'\n');
    Ok(line)
}

/// One message from its line (without the newline).
fn from_line<T: DeserializeOwned>(line: &[u8], what: &str) -> io::Result<T> {
    let text = std::str::from_utf8(line).map_err(|e| invalid(format!("the {what} line is not valid UTF-8 ({e}); it starts {}", quoted(line))))?;
    serde_json::from_str(text).map_err(|e| invalid(format!("the line is not a {what} ({e}); it starts {}", quoted(line))))
}

/// The start of a line, for an error message.
fn quoted(line: &[u8]) -> String {
    let start = line.get(..QUOTED).unwrap_or(line);
    format!("{:?}", String::from_utf8_lossy(start))
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use std::io::{self, BufReader, ErrorKind, Read, Write};

    use super::{MAX_HEADER, MAX_PAYLOAD, read_request, read_response, write_request, write_response};
    use crate::proto::{Alpha, App, AudioInfo, CreateLayer, CreateSpec, Op, PROTOCOL, Rate, Reply, Request, Response, Stamp, TargetInfo};

    const PROJECT: &str = "/a/b.ecproj";

    fn stamp() -> Stamp {
        Stamp { size: 4096, mtime_ns: 1_797_350_400_123_456_789 }
    }

    fn every_op() -> Vec<Op> {
        let layer = |name: &str, track: i32, has_audio: bool| CreateLayer {
            path: format!("/footage/{name}.mov"),
            name: name.to_owned(),
            start_frame: 12,
            source_in_seconds: 3.25,
            duration_frames: 100,
            track,
            has_video: true,
            has_audio,
        };
        let spec = CreateSpec {
            name: "Intro".to_owned(),
            width: 1920,
            height: 1080,
            frame_rate: Rate { num: 30000, den: 1001 },
            frames: 250,
            layers: vec![layer("street", 0, true), layer("title", 1, false)],
        };
        vec![
            Op::Hello,
            Op::Open { project: PROJECT.to_owned() },
            Op::Frame { project: PROJECT.to_owned(), target: "12".to_owned(), frame: -3, max_side: 960, transparent: true },
            Op::Audio { project: PROJECT.to_owned(), target: "Intro".to_owned(), start: -48_000, frames: 1920, sample_rate: 48_000 },
            Op::Create { project: "/a/new.ecproj".to_owned(), spec },
            Op::Close { project: PROJECT.to_owned() },
            Op::Quit,
        ]
    }

    /// Every reply with a payload to send after it. The payloads hold newlines, quotes and bytes
    /// that are not UTF-8: a reader that looked for lines in them would lose its place.
    fn every_reply() -> Vec<(Reply, Vec<u8>)> {
        let target = |id: &str, audio: Option<AudioInfo>| TargetInfo {
            id: id.to_owned(),
            name: format!("Comp {id}"),
            width: 1920,
            height: 1080,
            frame_rate: Rate { num: 25, den: 1 },
            frames: 250,
            has_alpha: true,
            audio,
        };
        let pixels: Vec<u8> = b"\n{\"id\":1}\n\xff\x00\n\n\xfe\x0a\x0d\"".to_vec();
        let samples: Vec<u8> = [0.5f32, -0.5, 1.0, -1.0, 0.0, 0.25].iter().flat_map(|s| s.to_le_bytes()).collect();
        vec![
            (Reply::Hello { protocol: PROTOCOL, app: App::Effectcraft, version: "0.9.1".to_owned() }, Vec::new()),
            (
                Reply::Opened { stamp: stamp(), targets: vec![target("12", Some(AudioInfo { sample_rate: 48_000, channels: 2 })), target("13", None)] },
                Vec::new(),
            ),
            (Reply::Frame { stamp: Stamp { size: u64::MAX, mtime_ns: u64::MAX }, width: 2, height: 2, alpha: Alpha::Premultiplied }, pixels),
            (Reply::Audio { stamp: stamp(), sample_rate: 48_000, channels: 2, frames: 3 }, samples),
            (Reply::Closed, Vec::new()),
            (Reply::Bye, Vec::new()),
            (Reply::Error { message: "no composition \"12\"\nin this project".to_owned() }, Vec::new()),
        ]
    }

    fn request_bytes(req: &Request) -> Vec<u8> {
        let mut out = Vec::new();
        write_request(&mut out, req).unwrap();
        out
    }

    fn response_bytes(resp: &Response, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_response(&mut out, resp, payload).unwrap();
        out
    }

    fn kind_of<T>(result: io::Result<T>) -> Option<ErrorKind> {
        result.err().map(|e| e.kind())
    }

    /// An `open` request whose line is exactly `len` bytes long.
    fn open_request_of(len: usize) -> Request {
        let empty = request_bytes(&Request { id: 1, op: Op::Open { project: String::new() } }).len() - 1;
        Request { id: 1, op: Op::Open { project: "a".repeat(len - empty) } }
    }

    /// A writer that remembers how much was written when it was last flushed.
    #[derive(Default)]
    struct Pipe {
        written: Vec<u8>,
        flushed: usize,
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed = self.written.len();
            Ok(())
        }
    }

    /// A reader that gives one byte a call, as a slow pipe may.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match (self.0.split_first(), buf.first_mut()) {
                (Some((byte, rest)), Some(slot)) => {
                    *slot = *byte;
                    self.0 = rest;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }

    #[test]
    fn every_op_round_trips() {
        let requests: Vec<Request> = every_op().into_iter().zip(1u64..).map(|(op, id)| Request { id, op }).collect();
        let mut stream: Vec<u8> = Vec::new();
        for req in &requests {
            write_request(&mut stream, req).unwrap();
        }
        let mut input = stream.as_slice();
        for req in &requests {
            assert_eq!(read_request(&mut input).unwrap().as_ref(), Some(req));
        }
        assert_eq!(read_request(&mut input).unwrap(), None);
    }

    #[test]
    fn every_reply_round_trips_with_its_payload() {
        let sent: Vec<(Response, Vec<u8>)> =
            every_reply().into_iter().zip(1u64..).map(|((reply, payload), id)| (Response { id, bytes: 0, reply }, payload)).collect();
        let mut stream: Vec<u8> = Vec::new();
        for (resp, payload) in &sent {
            write_response(&mut stream, resp, payload).unwrap();
        }
        let mut input = stream.as_slice();
        for (resp, payload) in &sent {
            let (got, got_payload) = read_response(&mut input).unwrap();
            assert_eq!(got.id, resp.id);
            assert_eq!(got.reply, resp.reply);
            assert_eq!(got.bytes, payload.len() as u64);
            assert_eq!(&got_payload, payload);
        }
        assert!(input.is_empty());
    }

    #[test]
    fn a_request_is_one_line_of_camel_case_json() {
        let req = Request { id: 7, op: Op::Frame { project: PROJECT.to_owned(), target: "12".to_owned(), frame: 40, max_side: 960, transparent: true } };
        let expected = "{\"id\":7,\"op\":\"frame\",\"project\":\"/a/b.ecproj\",\"target\":\"12\",\"frame\":40,\"maxSide\":960,\"transparent\":true}\n";
        assert_eq!(String::from_utf8(request_bytes(&req)).unwrap(), expected);
    }

    #[test]
    fn a_response_is_one_line_of_camel_case_json_and_then_its_payload() {
        let resp = Response { id: 7, bytes: 0, reply: Reply::Audio { stamp: Stamp { size: 10, mtime_ns: 20 }, sample_rate: 48_000, channels: 2, frames: 1 } };
        let payload = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut expected =
            b"{\"id\":7,\"bytes\":8,\"kind\":\"audio\",\"stamp\":{\"size\":10,\"mtimeNs\":20},\"sampleRate\":48000,\"channels\":2,\"frames\":1}\n".to_vec();
        expected.extend_from_slice(&payload);
        assert_eq!(response_bytes(&resp, &payload), expected);
    }

    #[test]
    fn a_request_without_the_optional_fields_reads_with_their_defaults() {
        let mut input: &[u8] = b"{\"id\":7,\"op\":\"frame\",\"project\":\"/a/b.ecproj\",\"target\":\"12\",\"frame\":40}\n";
        let expected = Request { id: 7, op: Op::Frame { project: PROJECT.to_owned(), target: "12".to_owned(), frame: 40, max_side: 0, transparent: false } };
        assert_eq!(read_request(&mut input).unwrap(), Some(expected));
    }

    #[test]
    fn a_newline_in_a_string_stays_inside_the_line() {
        let project = "/a/two\nlines\r\n/\u{52d5}\u{753b}/\u{30a4}\u{30f3}\u{30c8}\u{30ed}.ecproj";
        let req = Request { id: 3, op: Op::Open { project: project.to_owned() } };
        let bytes = request_bytes(&req);
        assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), 1);
        assert_eq!(bytes.last(), Some(&b'\n'));
        assert_eq!(read_request(&mut bytes.as_slice()).unwrap(), Some(req));

        let resp = Response { id: 3, bytes: 0, reply: Reply::Error { message: "first\nsecond".to_owned() } };
        let bytes = response_bytes(&resp, &[]);
        assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), 1);
        assert_eq!(read_response(&mut bytes.as_slice()).unwrap(), (resp, Vec::new()));
    }

    #[test]
    fn write_response_sets_bytes_from_the_payload() {
        let resp = Response { id: 9, bytes: 999, reply: Reply::Frame { stamp: stamp(), width: 1, height: 1, alpha: Alpha::Opaque } };
        let bytes = response_bytes(&resp, &[1, 2, 3, 255]);
        let (got, payload) = read_response(&mut bytes.as_slice()).unwrap();
        assert_eq!(got.bytes, 4);
        assert_eq!(payload, [1, 2, 3, 255]);

        let bytes = response_bytes(&resp, &[]);
        let (got, payload) = read_response(&mut bytes.as_slice()).unwrap();
        assert_eq!(got.bytes, 0);
        assert!(payload.is_empty());
    }

    #[test]
    fn writing_flushes_everything_written() {
        let mut pipe = Pipe::default();
        write_request(&mut pipe, &Request { id: 1, op: Op::Hello }).unwrap();
        assert!(!pipe.written.is_empty());
        assert_eq!(pipe.flushed, pipe.written.len());

        let mut pipe = Pipe::default();
        write_response(&mut pipe, &Response { id: 1, bytes: 0, reply: Reply::Closed }, &[7; 100]).unwrap();
        assert!(pipe.written.len() > 100);
        assert_eq!(pipe.flushed, pipe.written.len());
    }

    #[test]
    fn messages_that_arrive_a_byte_at_a_time_read_whole() {
        let req = Request { id: 5, op: Op::Close { project: PROJECT.to_owned() } };
        let bytes = request_bytes(&req);
        let mut input = BufReader::with_capacity(3, Trickle(&bytes));
        assert_eq!(read_request(&mut input).unwrap(), Some(req));
        assert_eq!(read_request(&mut input).unwrap(), None);

        let resp = Response { id: 5, bytes: 0, reply: Reply::Frame { stamp: stamp(), width: 5, height: 5, alpha: Alpha::Straight } };
        let payload: Vec<u8> = (0..100u8).collect();
        let mut bytes = response_bytes(&resp, &payload);
        bytes.extend_from_slice(&response_bytes(&Response { id: 6, bytes: 0, reply: Reply::Bye }, &[]));
        let mut input = BufReader::with_capacity(3, Trickle(&bytes));
        let (got, got_payload) = read_response(&mut input).unwrap();
        assert_eq!(got.reply, resp.reply);
        assert_eq!(got_payload, payload);
        assert_eq!(read_response(&mut input).unwrap().0.reply, Reply::Bye);
    }

    #[test]
    fn the_end_of_input_before_a_request_is_none() {
        assert_eq!(read_request(&mut io::empty()).unwrap(), None);
    }

    #[test]
    fn the_end_of_input_inside_a_request_line_is_unexpected_eof() {
        let mut bytes = request_bytes(&Request { id: 1, op: Op::Hello });
        bytes.pop();
        assert_eq!(kind_of(read_request(&mut bytes.as_slice())), Some(ErrorKind::UnexpectedEof));
        assert_eq!(kind_of(read_request(&mut &b"{\"id\":1,"[..])), Some(ErrorKind::UnexpectedEof));
    }

    #[test]
    fn a_line_that_is_not_a_request_is_invalid_data_and_the_next_line_still_reads() {
        let next = Request { id: 2, op: Op::Quit };
        let bad_lines: [&[u8]; 8] = [
            b"\xff\xfe\x00",
            b"{\"id\":1,\"op\":\"open\",\"project\":\"/a/\xff.ecproj\"}",
            b"",
            b"hello",
            b"{\"id\":1,\"op\":\"open\",",
            b"{\"id\":1}",
            b"{\"id\":1,\"op\":\"dance\"}",
            b"{\"id\":-1,\"op\":\"hello\"}",
        ];
        for bad in bad_lines {
            let mut bytes = bad.to_vec();
            bytes.push(b'\n');
            bytes.extend_from_slice(&request_bytes(&next));
            let mut input = bytes.as_slice();
            assert_eq!(kind_of(read_request(&mut input)), Some(ErrorKind::InvalidData), "line {:?}", String::from_utf8_lossy(bad));
            assert_eq!(read_request(&mut input).unwrap().as_ref(), Some(&next), "after line {:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn a_request_line_up_to_the_limit_reads_and_a_longer_one_is_refused() {
        let longest = open_request_of(MAX_HEADER);
        let bytes = request_bytes(&longest);
        assert_eq!(bytes.len(), MAX_HEADER + 1);
        assert_eq!(read_request(&mut bytes.as_slice()).unwrap(), Some(longest));

        let too_long = open_request_of(MAX_HEADER + 1);
        assert_eq!(kind_of(write_request(&mut Vec::<u8>::new(), &too_long)), Some(ErrorKind::InvalidInput));

        // What a writer without the guard would send: the whole line is dropped, the next reads.
        let next = Request { id: 2, op: Op::Quit };
        let mut bytes = serde_json::to_vec(&too_long).unwrap();
        assert_eq!(bytes.len(), MAX_HEADER + 1);
        bytes.push(b'\n');
        bytes.extend_from_slice(&request_bytes(&next));
        let mut input = bytes.as_slice();
        assert_eq!(kind_of(read_request(&mut input)), Some(ErrorKind::InvalidData));
        assert_eq!(read_request(&mut input).unwrap(), Some(next));

        // The same for a line many times the limit, and for one the input ends in.
        let mut bytes = vec![b'a'; MAX_HEADER * 3];
        assert_eq!(kind_of(read_request(&mut bytes.as_slice())), Some(ErrorKind::InvalidData));
        bytes.push(b'\n');
        let mut input = bytes.as_slice();
        assert_eq!(kind_of(read_request(&mut input)), Some(ErrorKind::InvalidData));
        assert_eq!(read_request(&mut input).unwrap(), None);
    }

    #[test]
    fn a_refused_write_writes_nothing() {
        let mut pipe = Pipe::default();
        assert!(write_request(&mut pipe, &open_request_of(MAX_HEADER + 1)).is_err());
        assert!(pipe.written.is_empty());

        let long = Response { id: 1, bytes: 0, reply: Reply::Error { message: "a".repeat(MAX_HEADER) } };
        assert_eq!(kind_of(write_response(&mut pipe, &long, &[1, 2, 3])), Some(ErrorKind::InvalidInput));
        assert!(pipe.written.is_empty());
    }

    #[test]
    fn the_end_of_input_before_or_inside_a_response_is_unexpected_eof() {
        assert_eq!(kind_of(read_response(&mut io::empty())), Some(ErrorKind::UnexpectedEof));

        let resp = Response { id: 1, bytes: 0, reply: Reply::Frame { stamp: stamp(), width: 2, height: 2, alpha: Alpha::Straight } };
        let whole = response_bytes(&resp, &[9; 16]);
        assert!(read_response(&mut whole.as_slice()).is_ok());
        // Cut anywhere (inside the line, after the newline, inside the payload) it is the same error.
        for cut in 1..whole.len() {
            let mut part = whole.get(..cut).unwrap();
            assert_eq!(kind_of(read_response(&mut part)), Some(ErrorKind::UnexpectedEof), "cut at {cut}");
        }
    }

    #[test]
    fn a_line_that_is_not_a_response_is_invalid_data() {
        let bad_lines: [&[u8]; 6] = [
            b"\xff\xfe\x00\n",
            b"\n",
            b"loading the project...\n",
            b"{\"id\":1,\"bytes\":0}\n",
            b"{\"id\":1,\"bytes\":0,\"kind\":\"dance\"}\n",
            b"{\"id\":1,\"bytes\":-4,\"kind\":\"bye\"}\n",
        ];
        for bad in bad_lines {
            let mut input = bad;
            assert_eq!(kind_of(read_response(&mut input)), Some(ErrorKind::InvalidData), "line {:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn a_response_line_over_the_limit_is_refused() {
        let message = |len: usize| Response { id: 1, bytes: 0, reply: Reply::Error { message: "a".repeat(len) } };
        let empty = response_bytes(&message(0), &[]).len() - 1;

        let longest = message(MAX_HEADER - empty);
        let bytes = response_bytes(&longest, &[]);
        assert_eq!(bytes.len(), MAX_HEADER + 1);
        assert_eq!(read_response(&mut bytes.as_slice()).unwrap().0, longest);

        let too_long = message(MAX_HEADER - empty + 1);
        assert_eq!(kind_of(write_response(&mut Vec::<u8>::new(), &too_long, &[])), Some(ErrorKind::InvalidInput));
        let mut bytes = serde_json::to_vec(&too_long).unwrap();
        bytes.push(b'\n');
        assert_eq!(kind_of(read_response(&mut bytes.as_slice())), Some(ErrorKind::InvalidData));
    }

    #[test]
    fn a_payload_announced_over_the_limit_is_refused_before_it_is_read() {
        let line = |bytes: u64| {
            format!("{{\"id\":1,\"bytes\":{bytes},\"kind\":\"frame\",\"stamp\":{{\"size\":1,\"mtimeNs\":2}},\"width\":1,\"height\":1,\"alpha\":\"opaque\"}}\n")
        };
        assert_eq!(kind_of(read_response(&mut line(MAX_PAYLOAD + 1).as_bytes())), Some(ErrorKind::InvalidData));
        assert_eq!(kind_of(read_response(&mut line(u64::MAX).as_bytes())), Some(ErrorKind::InvalidData));
        // The limit itself is allowed: the line is taken, and the payload that never comes is the error.
        assert_eq!(kind_of(read_response(&mut line(MAX_PAYLOAD).as_bytes())), Some(ErrorKind::UnexpectedEof));
        // The same line with a small payload reads: it was the size that was refused.
        let mut input = line(4).into_bytes();
        input.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(read_response(&mut input.as_slice()).unwrap().1, [1, 2, 3, 4]);
    }
}
