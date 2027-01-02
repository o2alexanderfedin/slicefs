//! A small S3 server in this process, for tests with no Docker. It knows only
//! what the backend sends. All its data is in RAM.

use std::collections::{BTreeMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const MIN_PART: usize = 5 << 20;

#[derive(Clone)]
pub struct Object {
    pub data: Vec<u8>,
    pub mark: Option<String>,
}

impl Object {
    /// As on S3, an ETag comes from the bytes.
    fn tag(&self) -> String {
        let mut h = DefaultHasher::new();
        self.data.hash(&mut h);
        format!("\"{:016x}\"", h.finish())
    }
}

pub struct Request {
    pub method: String,
    pub key: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

pub struct Reply {
    pub status: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

pub fn reply(status: &'static str) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

pub fn error(status: &'static str, code: &str) -> Reply {
    Reply {
        body: format!("<Error><Code>{code}</Code></Error>").into_bytes(),
        ..reply(status)
    }
}

pub fn ok(xml: &str) -> Reply {
    Reply {
        body: xml.as_bytes().to_vec(),
        ..reply("200 OK")
    }
}

/// A PUT of an object that the store answered (not a part of an upload):
/// its key, its conditions, and if it stored the object.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code, reason = "not each test file reads it")]
pub struct Put {
    pub key: String,
    pub if_none_match: Option<String>,
    pub if_match: Option<String>,
    pub stored: bool,
}

struct Upload {
    mark: Option<String>,
    parts: BTreeMap<u32, Object>,
}

/// What happens in place of the answer of one request. `None` closes the
/// connection with no reply.
type Fault = Box<dyn FnOnce(&mut Store, &Request) -> Option<Reply> + Send>;

#[derive(Default)]
pub struct Store {
    pub objects: BTreeMap<String, Object>,
    uploads: BTreeMap<(String, String), Upload>,
    next: u32,
    /// The start of `method key`, and the fault.
    faults: VecDeque<(String, Fault)>,
    seen: Vec<String>,
    /// The class of each request in `seen` (see [`Stub::seen_by_class`]).
    classes: Vec<&'static str>,
    /// Each PUT of an object, with its conditions. `seen` stays as it is.
    puts: Vec<Put>,
    /// The bytes of each part that an upload got.
    parts: Vec<usize>,
    /// The `If-None-Match` of each complete of an upload.
    completes: Vec<Option<String>>,
}

/// The texts between `<tag>` and `</`.
fn tags(xml: &str, tag: &str) -> Vec<String> {
    xml.split(&format!("<{tag}>"))
        .skip(1)
        .map(|s| s.split("</").next().unwrap().replace("&quot;", "\""))
        .collect()
}

/// The classes of [`Stub::seen_by_class`].
const CLASSES: [&str; 7] = ["header", "value", "lease", "snap_get", "pack_table_get", "pack_data_get", "other"];

/// The class of a request, from its key, its range and the object that is
/// there now.
fn class(s: &Store, r: &Request) -> &'static str {
    let part = |p: &str| r.key.contains(&format!("/{p}/"));
    let last = r.key.rsplit('/').next().unwrap_or("");
    let get = r.method == "GET";
    if part("lease") {
        "lease"
    } else if part("name") && last.starts_with("sys") {
        "header"
    } else if part("name") || part("branch") {
        "value"
    } else if part("snap") && get {
        "snap_get"
    } else if part("pack") && get {
        let len = s.objects.get(&r.key).map_or(0, |o| o.data.len());
        let end = r.headers.get("range").and_then(|v| v["bytes=".len()..].split_once('-')).and_then(|(_, b)| b.parse::<usize>().ok());
        match end {
            Some(b) if len > 0 && b + 1 >= len => "pack_table_get",
            _ => "pack_data_get",
        }
    } else {
        "other"
    }
}

fn decode(text: &str) -> String {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap().to_string();
    for p in parts {
        out.push(u8::from_str_radix(&p[..2], 16).unwrap() as char);
        out.push_str(&p[2..]);
    }
    out
}

impl Store {
    fn condition(&self, r: &Request) -> Option<Reply> {
        let now = self.objects.get(&r.key).map(Object::tag);
        let failed = || error("412 Precondition Failed", "PreconditionFailed");
        match (r.headers.get("if-none-match"), r.headers.get("if-match")) {
            (Some(_), _) if now.is_some() => Some(failed()),
            (_, Some(_)) if now.is_none() => Some(error("404 Not Found", "NoSuchKey")),
            (_, Some(v)) if now.as_ref() != Some(v) => Some(failed()),
            _ => None,
        }
    }

    fn get(&self, r: &Request) -> Reply {
        let Some(o) = self.objects.get(&r.key) else {
            return error("404 Not Found", "NoSuchKey");
        };
        let mut headers = vec![("etag", o.tag())];
        if let Some(m) = &o.mark {
            headers.push(("x-amz-meta-slicefs-mark", m.clone()));
        }
        let Some(range) = r.headers.get("range") else {
            return Reply {
                headers,
                body: o.data.clone(),
                ..reply("200 OK")
            };
        };
        let (a, b) = range["bytes=".len()..].split_once('-').unwrap();
        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        if a >= o.data.len() {
            return error("416 Range Not Satisfiable", "InvalidRange");
        }
        let end = o.data.len().min(b + 1);
        let span = format!("bytes {a}-{}/{}", end - 1, o.data.len());
        headers.push(("content-range", span));
        Reply {
            headers,
            body: o.data[a..end].to_vec(),
            ..reply("206 Partial Content")
        }
    }

    fn list(&self, r: &Request) -> Reply {
        let text = |name: &str| r.query.get(name).map_or("", String::as_str);
        let max: usize = text("max-keys").parse().unwrap();
        let mut found = self
            .objects
            .iter()
            .filter(|(k, _)| k.starts_with(text("prefix")) && k.as_str() > text("start-after"));
        let items: String = found
            .by_ref()
            .take(max)
            .map(|(k, o)| {
                let n = o.data.len();
                format!("<Contents><Key>{k}</Key><Size>{n}</Size></Contents>")
            })
            .collect();
        let more = found.next().is_some();
        ok(&format!(
            "<ListBucketResult>{items}<IsTruncated>{more}</IsTruncated></ListBucketResult>"
        ))
    }

    fn complete(&mut self, r: &Request, at: &(String, String)) -> Reply {
        let xml = String::from_utf8(r.body.clone()).unwrap();
        let numbers = tags(&xml, "PartNumber");
        let u = &self.uploads[at];
        let mut data = Vec::new();
        for (i, (n, tag)) in numbers.iter().zip(tags(&xml, "ETag")).enumerate() {
            match u.parts.get(&n.parse().unwrap()) {
                Some(p) if p.tag() == tag => {
                    if i + 1 < numbers.len() && p.data.len() < MIN_PART {
                        return error("400 Bad Request", "EntityTooSmall");
                    }
                    data.extend_from_slice(&p.data);
                }
                _ => return error("400 Bad Request", "InvalidPart"),
            }
        }
        if let Some(bad) = self.condition(r) {
            return bad;
        }
        let mark = u.mark.clone();
        self.objects.insert(r.key.clone(), Object { data, mark });
        self.uploads.remove(at);
        ok("<CompleteMultipartUploadResult><ETag>x</ETag></CompleteMultipartUploadResult>")
    }

    fn put(&mut self, r: &Request, stored: bool) {
        self.puts.push(Put {
            key: r.key.clone(),
            if_none_match: r.headers.get("if-none-match").cloned(),
            if_match: r.headers.get("if-match").cloned(),
            stored,
        });
    }

    /// The answer with no fault.
    pub fn answer(&mut self, r: &Request) -> Reply {
        let mark = r.headers.get("x-amz-meta-slicefs-mark").cloned();
        let data = r.body.clone();
        if let Some(id) = r.query.get("uploadId") {
            let at = (r.key.clone(), id.clone());
            let Some(u) = self.uploads.get_mut(&at) else {
                return error("404 Not Found", "NoSuchUpload");
            };
            return match r.method.as_str() {
                "DELETE" => {
                    self.uploads.remove(&at);
                    reply("204 No Content")
                }
                "PUT" => {
                    self.parts.push(data.len());
                    let part = Object { data, mark: None };
                    let headers = vec![("etag", part.tag())];
                    u.parts.insert(r.query["partNumber"].parse().unwrap(), part);
                    Reply {
                        headers,
                        ..reply("200 OK")
                    }
                }
                _ => {
                    self.completes.push(r.headers.get("if-none-match").cloned());
                    self.complete(r, &at)
                }
            };
        }
        match (r.method.as_str(), r.key.is_empty()) {
            ("PUT", true) => reply("200 OK"),
            ("POST", true) => {
                for key in tags(&String::from_utf8(data).unwrap(), "Key") {
                    self.objects.remove(&key);
                }
                ok("<DeleteResult></DeleteResult>")
            }
            ("GET", true) => self.list(r),
            ("POST", false) => {
                self.next += 1;
                let id = format!("{:08}", self.next);
                let parts = BTreeMap::new();
                self.uploads
                    .insert((r.key.clone(), id.clone()), Upload { mark, parts });
                ok(&format!(
                    "<InitiateMultipartUploadResult><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"
                ))
            }
            ("DELETE", false) => match self.condition(r) {
                // A delete of nothing is no error on S3.
                Some(bad) if self.objects.contains_key(&r.key) => bad,
                _ => {
                    self.objects.remove(&r.key);
                    reply("204 No Content")
                }
            },
            ("PUT", false) => match self.condition(r) {
                Some(bad) => {
                    self.put(r, false);
                    bad
                }
                None => {
                    self.put(r, true);
                    let o = Object { data, mark };
                    let headers = vec![("etag", o.tag())];
                    self.objects.insert(r.key.clone(), o);
                    Reply {
                        headers,
                        ..reply("200 OK")
                    }
                }
            },
            _ => self.get(r),
        }
    }
}

fn read_request(input: &mut BufReader<TcpStream>) -> Option<Request> {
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
    let len = headers.get("content-length");
    let mut body = vec![0; len.map_or(0, |n| n.parse().unwrap())];
    input.read_exact(&mut body).ok()?;
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query
        .split('&')
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .map(|(k, v)| (k.to_string(), decode(v)))
        .collect();
    let path = decode(path.trim_start_matches('/'));
    let key = path.split_once('/').map_or("", |(_, key)| key).to_string();
    Some(Request {
        method,
        key,
        query,
        headers,
        body,
    })
}

fn serve(
    conn: TcpStream, store: &Mutex<Store>, part_hook: &dyn Fn(),
    active: &AtomicUsize, peak: &AtomicUsize, abort_while_active: &AtomicBool,
) {
    let mut input = BufReader::new(conn);
    let Some(r) = read_request(&mut input) else {
        return;
    };
    let part = r.method == "PUT" && r.query.contains_key("uploadId");
    if part {
        let count = active.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(count, Ordering::SeqCst);
        part_hook();
    }
    if r.method == "DELETE" && r.query.contains_key("uploadId") && active.load(Ordering::SeqCst) != 0 {
        abort_while_active.store(true, Ordering::SeqCst);
    }
    let answer = {
        let mut s = store.lock().unwrap();
        let what = format!("{} {}", r.method, r.key);
        s.seen.push(what.clone());
        let c = class(&s, &r);
        s.classes.push(c);
        let fault = s.faults.iter().position(|(w, _)| what.starts_with(w));
        match fault.and_then(|i| s.faults.remove(i)) {
            Some((_, fault)) => fault(&mut s, &r),
            None => Some(s.answer(&r)),
        }
    };
    if part {
        active.fetch_sub(1, Ordering::SeqCst);
    }
    let Some(answer) = answer else { return };
    let mut head = format!("HTTP/1.1 {}\r\nconnection: close\r\n", answer.status);
    if !answer.headers.iter().any(|h| h.0 == "content-length") {
        head.push_str(&format!("content-length: {}\r\n", answer.body.len()));
    }
    for (k, v) in answer.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let out = input.get_mut();
    let _ = out.write_all(format!("{head}\r\n").as_bytes());
    if r.method != "HEAD" {
        let _ = out.write_all(&answer.body);
    }
}

pub struct Stub {
    pub url: String,
    store: Arc<Mutex<Store>>,
}

impl Stub {
    pub fn start() -> Stub {
        Self::start_with_part_hook(|| {}).0
    }

    /// Observe or coordinate part arrivals outside the store lock. The ordinary
    /// server does not wait; a dedicated benchmark may supply synthetic latency.
    pub fn start_with_part_hook(
        hook: impl Fn() + Send + Sync + 'static,
    ) -> (Stub, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let store = Arc::new(Mutex::new(Store::default()));
        let shared = store.clone();
        let peak = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let peak_shared = peak.clone();
        let abort_while_active = Arc::new(AtomicBool::new(false));
        let abort_shared = abort_while_active.clone();
        let hook = Arc::new(hook);
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let store = shared.clone();
                let active = active.clone();
                let peak = peak_shared.clone();
                let hook = hook.clone();
                let abort = abort_shared.clone();
                std::thread::spawn(move || serve(conn.unwrap(), &store, &*hook, &active, &peak, &abort));
            }
        });
        (Stub { url, store }, peak, abort_while_active)
    }

    /// The next request whose `method key` starts with `what` goes wrong.
    pub fn fault(
        &self,
        what: &str,
        f: impl FnOnce(&mut Store, &Request) -> Option<Reply> + Send + 'static,
    ) {
        let mut s = self.store.lock().unwrap();
        s.faults.push_back((what.to_string(), Box::new(f)));
    }

    /// The faults that nobody met.
    pub fn faults_left(&self) -> usize {
        self.store.lock().unwrap().faults.len()
    }

    /// The requests since the last look.
    pub fn seen(&self) -> Vec<String> {
        let mut s = self.store.lock().unwrap();
        s.classes.clear();
        std::mem::take(&mut s.seen)
    }

    /// The requests since the last look, counted by the class of their key
    /// and range: `header` (the `sys/` tags), `value` (name and branch
    /// records), `lease`, `snap_get` (a GET of a snapshot object),
    /// `pack_table_get` (a GET of a pack whose range ends at the end of the
    /// pack: the read of its table), `pack_data_get` (any other GET of a
    /// pack) and `other`. Each class is in the map, also with a count of 0.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn seen_by_class(&self) -> BTreeMap<&'static str, usize> {
        let mut s = self.store.lock().unwrap();
        s.seen.clear();
        let mut out: BTreeMap<&'static str, usize> = CLASSES.iter().map(|c| (*c, 0)).collect();
        for c in std::mem::take(&mut s.classes) {
            *out.entry(c).or_default() += 1;
        }
        out
    }

    /// The requests since the last look, each as its class (see
    /// [`Stub::seen_by_class`]) and its `method key` text, in order.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn seen_with_class(&self) -> Vec<(&'static str, String)> {
        let mut s = self.store.lock().unwrap();
        let seen = std::mem::take(&mut s.seen);
        let classes = std::mem::take(&mut s.classes);
        classes.into_iter().zip(seen).collect()
    }

    /// The key is there.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn objects_have(&self, key: &str) -> bool {
        self.store.lock().unwrap().objects.contains_key(key)
    }

    /// The uploads that are open: not complete and not aborted.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn open_uploads(&self) -> usize {
        self.store.lock().unwrap().uploads.len()
    }

    /// The bytes of each part that an upload got, since the start.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn parts(&self) -> Vec<usize> {
        self.store.lock().unwrap().parts.clone()
    }

    /// The `If-None-Match` of each complete of an upload, since the start.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn completes(&self) -> Vec<Option<String>> {
        self.store.lock().unwrap().completes.clone()
    }

    /// The bytes of an object.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn object(&self, key: &str) -> Option<Vec<u8>> {
        self.store.lock().unwrap().objects.get(key).map(|o| o.data.clone())
    }

    /// The keys of all objects, in order.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn keys(&self) -> Vec<String> {
        self.store.lock().unwrap().objects.keys().cloned().collect()
    }

    /// The PUTs of objects that the store answered, since the start.
    #[allow(dead_code, reason = "not each test file uses it")]
    pub fn puts(&self) -> Vec<Put> {
        self.store.lock().unwrap().puts.clone()
    }
}
