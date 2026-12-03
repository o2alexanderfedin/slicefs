//! A tiny S3 server in this process, for the gate. It knows only what the
//! world sends. An ETag comes from the bytes, as on S3.
//!
//! The bytes are on disk, in one file with no name. It only grows, so a span
//! of it never changes. The memory has one small buffer for each request.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const MIN_PART: u64 = 5 << 20;
/// The bytes that are in memory at a time.
const CHUNK: usize = 64 << 10;

/// Bytes in the file.
#[derive(Clone, Copy, Default)]
struct Span {
    off: u64,
    len: u64,
}

impl Span {
    /// The bytes from `a`, before `b`.
    fn part(self, a: u64, b: u64) -> Span {
        assert!(a <= b && b <= self.len);
        Span {
            off: self.off + a,
            len: b - a,
        }
    }
}

struct Blob {
    span: Span,
    etag: String,
}

/// The file with all bytes.
struct Disk {
    file: File,
    end: AtomicU64,
}

impl Disk {
    fn new() -> Disk {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("mini-{}-{n}", std::process::id());
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let mut how = File::options();
        // A process that was killed here can leave the name.
        let how = how.read(true).write(true).create(true).truncate(true);
        let file = how.open(&path).unwrap();
        fs::remove_file(path).unwrap();
        Disk {
            file,
            end: AtomicU64::new(0),
        }
    }

    /// Copies `len` bytes of `from` to a new span.
    fn write(&self, from: &mut impl Read, len: u64) -> io::Result<Span> {
        let off = self.end.fetch_add(len, Ordering::Relaxed);
        let mut buf = vec![0; len.min(CHUNK as u64) as usize];
        let mut at = 0;
        while at < len {
            let n = (len - at).min(CHUNK as u64) as usize;
            from.read_exact(&mut buf[..n])?;
            self.file.write_all_at(&buf[..n], off + at)?;
            at += n as u64;
        }
        Ok(Span { off, len })
    }

    /// Gives the bytes of a span to `each`, in order.
    fn read(&self, s: Span, mut each: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
        let mut buf = vec![0; s.len.min(CHUNK as u64) as usize];
        let mut at = 0;
        while at < s.len {
            let n = (s.len - at).min(CHUNK as u64) as usize;
            self.file.read_exact_at(&mut buf[..n], s.off + at)?;
            each(&buf[..n])?;
            at += n as u64;
        }
        Ok(())
    }

    /// Copies the spans to one new span.
    fn join(&self, spans: &[Span]) -> Span {
        let len = spans.iter().map(|s| s.len).sum();
        let off = self.end.fetch_add(len, Ordering::Relaxed);
        let mut at = off;
        for s in spans {
            self.read(*s, |piece| {
                self.file.write_all_at(piece, at)?;
                at += piece.len() as u64;
                Ok(())
            })
            .unwrap();
        }
        Span { off, len }
    }

    /// The blob of these bytes.
    fn blob(&self, span: Span) -> Blob {
        let mut h = DefaultHasher::new();
        self.read(span, |piece| {
            h.write(piece);
            Ok(())
        })
        .unwrap();
        let etag = format!("\"{:032x}\"", h.finish());
        Blob { span, etag }
    }

    /// A list that a request sent.
    fn text(&self, s: Span) -> String {
        let mut out = Vec::new();
        self.read(s, |piece| out.write_all(piece)).unwrap();
        String::from_utf8(out).unwrap()
    }
}

/// What goes wrong with one request.
#[derive(Clone, Copy)]
pub enum Fault {
    /// The work is done, but the connection closes with no reply.
    LostReply,
    /// Nothing is done, and this is the status line.
    Status(&'static str),
}

/// The key, the number of the upload, and the parts.
type Uploads = BTreeMap<(String, String), BTreeMap<u32, Blob>>;

struct Store {
    disk: Arc<Disk>,
    blobs: BTreeMap<String, Blob>,
    uploads: Uploads,
    next_upload: u32,
    fault: Option<Fault>,
    /// The method and the target of each request.
    seen: Vec<String>,
}

pub struct Mini {
    pub url: String,
    store: Arc<Mutex<Store>>,
}

struct Request {
    method: String,
    /// The path after the bucket.
    key: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    body: Span,
}

struct Reply {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// The bytes of a blob, after the body.
    span: Span,
}

fn reply(status: &'static str) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: Vec::new(),
        span: Span::default(),
    }
}

fn ok(xml: String) -> Reply {
    Reply {
        body: xml.into_bytes(),
        ..reply("200 OK")
    }
}

fn error(status: &'static str, code: &str) -> Reply {
    Reply {
        body: format!("<Error><Code>{code}</Code></Error>").into_bytes(),
        ..reply(status)
    }
}

fn decode(text: &str) -> String {
    let (mut out, b) = (Vec::new(), text.as_bytes());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The texts between `<tag>` and `</tag>`.
fn tags(xml: &str, tag: &str) -> Vec<String> {
    xml.split(&format!("<{tag}>"))
        .skip(1)
        .map(|s| unescape(s.split("</").next().unwrap()))
        .collect()
}

fn read_request(input: &mut BufReader<TcpStream>, disk: &Disk) -> Option<Request> {
    let mut line = String::new();
    input.read_line(&mut line).ok().filter(|n| *n > 0)?;
    let mut words = line.split(' ');
    let (method, target) = (words.next()?.to_string(), words.next()?.to_string());
    let mut headers = BTreeMap::new();
    loop {
        let mut h = String::new();
        input.read_line(&mut h).ok()?;
        match h.trim_end().split_once(": ") {
            Some((k, v)) => headers.insert(k.to_lowercase(), v.to_string()),
            None => break,
        };
    }
    if headers.contains_key("expect") {
        let out = input.get_mut();
        out.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
    }
    let len = headers
        .get("content-length")
        .map_or(0, |n| n.parse().unwrap());
    let body = disk.write(input, len).ok()?;
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .map(|(k, v)| (k.to_string(), decode(v)))
        .collect();
    let path = path.trim_start_matches('/');
    let key = path.split_once('/').map_or("", |(_, key)| key);
    Some(Request {
        method,
        key: decode(key),
        query,
        headers,
        body,
    })
}

impl Store {
    fn condition(&self, r: &Request) -> Option<Reply> {
        let now = self.blobs.get(&r.key).map(|b| &b.etag);
        let failed = || error("412 Precondition Failed", "PreconditionFailed");
        match (r.headers.get("if-none-match"), r.headers.get("if-match")) {
            (Some(_), _) if now.is_some() => Some(failed()),
            (_, Some(_)) if now.is_none() => Some(error("404 Not Found", "NoSuchKey")),
            (_, Some(v)) if now != Some(v) => Some(failed()),
            _ => None,
        }
    }

    fn get(&self, r: &Request) -> Reply {
        let Some(blob) = self.blobs.get(&r.key) else {
            return error("404 Not Found", "NoSuchKey");
        };
        let tag = ("etag", blob.etag.clone());
        let len = blob.span.len;
        let range = r.headers.get("range").filter(|_| r.method != "HEAD");
        let Some(range) = range else {
            return Reply {
                headers: vec![tag],
                span: blob.span,
                ..reply("200 OK")
            };
        };
        let (a, b) = range["bytes=".len()..].split_once('-').unwrap();
        let (a, b): (u64, u64) = (a.parse().unwrap(), b.parse().unwrap());
        if a >= len {
            return error("416 Range Not Satisfiable", "InvalidRange");
        }
        let end = len.min(b + 1);
        let span = format!("bytes {a}-{}/{}", end - 1, len);
        Reply {
            headers: vec![tag, ("content-range", span)],
            span: blob.span.part(a, end),
            ..reply("206 Partial Content")
        }
    }

    fn list(&self, r: &Request) -> Reply {
        let text = |name: &str| r.query.get(name).map_or("", String::as_str);
        let max: usize = text("max-keys").parse().unwrap();
        let mut found = self
            .blobs
            .iter()
            .filter(|(k, _)| k.starts_with(text("prefix")) && k.as_str() > text("start-after"));
        let items: String = found
            .by_ref()
            .take(max)
            .map(|(k, d)| {
                let (k, n) = (escape(k), d.span.len);
                format!("<Contents><Key>{k}</Key><Size>{n}</Size></Contents>")
            })
            .collect();
        let more = found.next().is_some();
        ok(format!(
            "<ListBucketResult>{items}<IsTruncated>{more}</IsTruncated></ListBucketResult>"
        ))
    }

    fn list_uploads(&self, r: &Request) -> Reply {
        let text = |name: &str| r.query.get(name).cloned().unwrap_or_default();
        let max: usize = text("max-uploads").parse().unwrap();
        let after = (text("key-marker"), text("upload-id-marker"));
        let mut found = self
            .uploads
            .keys()
            .filter(|u| u.0.starts_with(&text("prefix")) && **u > after);
        let items: String = found
            .by_ref()
            .take(max)
            .map(|(k, id)| {
                let k = escape(k);
                format!("<Upload><Key>{k}</Key><UploadId>{id}</UploadId></Upload>")
            })
            .collect();
        let more = found.next().is_some();
        ok(format!(
            "<ListMultipartUploadsResult>{items}<IsTruncated>{more}</IsTruncated></ListMultipartUploadsResult>"
        ))
    }

    fn upload_call(&mut self, r: &Request, id: &str) -> Reply {
        let at = (r.key.clone(), id.to_string());
        let Some(parts) = self.uploads.get_mut(&at) else {
            return error("404 Not Found", "NoSuchUpload");
        };
        match r.method.as_str() {
            "DELETE" => {
                self.uploads.remove(&at);
                reply("204 No Content")
            }
            "PUT" => {
                let copy = r.headers.get("x-amz-copy-source");
                let data = match copy {
                    None => r.body,
                    Some(src) => {
                        let src = decode(src);
                        let (_, key) = src.split_once('/').unwrap();
                        let Some(d) = self.blobs.get(key) else {
                            return error("404 Not Found", "NoSuchKey");
                        };
                        let range = &r.headers["x-amz-copy-source-range"]["bytes=".len()..];
                        let (a, b) = range.split_once('-').unwrap();
                        let (a, b): (u64, u64) = (a.parse().unwrap(), b.parse().unwrap());
                        d.span.part(a, b + 1)
                    }
                };
                let part = self.disk.blob(data);
                let tag = part.etag.clone();
                parts.insert(r.query["partNumber"].parse().unwrap(), part);
                match copy {
                    None => Reply {
                        headers: vec![("etag", tag)],
                        ..reply("200 OK")
                    },
                    Some(_) => ok(format!(
                        "<CopyPartResult><ETag>{tag}</ETag></CopyPartResult>"
                    )),
                }
            }
            _ => {
                let xml = self.disk.text(r.body);
                let numbers = tags(&xml, "PartNumber");
                let mut used = Vec::new();
                for (i, (n, tag)) in numbers.iter().zip(tags(&xml, "ETag")).enumerate() {
                    let tag = tag.replace("&quot;", "\"");
                    match parts.get(&n.parse().unwrap()) {
                        Some(p) if p.etag != tag => {
                            return error("400 Bad Request", "InvalidPart");
                        }
                        None => return error("400 Bad Request", "InvalidPart"),
                        Some(p) if i + 1 < numbers.len() && p.span.len < MIN_PART => {
                            return error("400 Bad Request", "EntityTooSmall");
                        }
                        Some(p) => used.push(p.span),
                    }
                }
                if let Some(bad) = self.condition(r) {
                    return bad;
                }
                let blob = self.disk.blob(self.disk.join(&used));
                let tag = blob.etag.clone();
                self.blobs.insert(r.key.clone(), blob);
                self.uploads.remove(&at);
                ok(format!(
                    "<CompleteMultipartUploadResult><ETag>{tag}</ETag></CompleteMultipartUploadResult>"
                ))
            }
        }
    }

    fn answer(&mut self, r: &Request) -> Reply {
        let has = |name: &str| r.query.contains_key(name);
        if let Some(id) = r.query.get("uploadId") {
            return self.upload_call(r, id);
        }
        match (r.method.as_str(), r.key.is_empty()) {
            ("PUT", true) => reply("200 OK"),
            ("POST", true) if has("delete") => {
                for key in tags(&self.disk.text(r.body), "Key") {
                    self.blobs.remove(&key);
                }
                ok("<DeleteResult></DeleteResult>".into())
            }
            ("GET", true) if has("uploads") => self.list_uploads(r),
            ("GET", true) => self.list(r),
            ("POST", false) if has("uploads") => {
                self.next_upload += 1;
                let id = format!("{:08}", self.next_upload);
                let xml = format!(
                    "<InitiateMultipartUploadResult><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"
                );
                self.uploads.insert((r.key.clone(), id), BTreeMap::new());
                ok(xml)
            }
            ("PUT", false) => match self.condition(r) {
                Some(bad) => bad,
                None => {
                    let blob = self.disk.blob(r.body);
                    let tag = blob.etag.clone();
                    self.blobs.insert(r.key.clone(), blob);
                    Reply {
                        headers: vec![("etag", tag)],
                        ..reply("200 OK")
                    }
                }
            },
            ("GET" | "HEAD", false) => self.get(r),
            _ => error("400 Bad Request", "NotKnown"),
        }
    }
}

fn serve(conn: TcpStream, store: &Mutex<Store>, disk: &Disk) {
    let mut input = BufReader::new(conn);
    let Some(r) = read_request(&mut input, disk) else {
        return;
    };
    let answer = {
        let mut s = store.lock().unwrap();
        s.seen.push(format!("{} {}", r.method, r.key));
        match s.fault.take() {
            None => s.answer(&r),
            Some(Fault::Status(status)) => reply(status),
            Some(Fault::LostReply) => {
                s.answer(&r);
                return;
            }
        }
    };
    let len = answer.body.len() as u64 + answer.span.len;
    let mut head = format!(
        "HTTP/1.1 {}\r\ncontent-length: {len}\r\nconnection: close\r\n",
        answer.status
    );
    for (k, v) in answer.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let out = input.get_mut();
    let _ = out.write_all(format!("{head}\r\n").as_bytes());
    if r.method != "HEAD" {
        let _ = out.write_all(&answer.body);
        // The client can go away.
        let _ = disk.read(answer.span, |piece| out.write_all(piece));
    }
}

impl Mini {
    pub fn start() -> Mini {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let disk = Arc::new(Disk::new());
        let store = Arc::new(Mutex::new(Store {
            disk: disk.clone(),
            blobs: BTreeMap::new(),
            uploads: Uploads::new(),
            next_upload: 0,
            fault: None,
            seen: Vec::new(),
        }));
        let shared = store.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let (store, disk) = (shared.clone(), disk.clone());
                std::thread::spawn(move || serve(conn.unwrap(), &store, &disk));
            }
        });
        Mini { url, store }
    }

    /// The next request goes wrong.
    pub fn fault(&self, f: Fault) {
        self.store.lock().unwrap().fault = Some(f);
    }

    /// True when no fault waits.
    pub fn fault_used(&self) -> bool {
        self.store.lock().unwrap().fault.is_none()
    }

    /// The requests since the last look.
    pub fn seen(&self) -> Vec<String> {
        std::mem::take(&mut self.store.lock().unwrap().seen)
    }
}
