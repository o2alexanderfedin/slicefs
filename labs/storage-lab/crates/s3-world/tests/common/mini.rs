//! A tiny S3 server in this process, for the gate. It knows only what the
//! world sends. An ETag comes from the bytes, as on S3.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

const MIN_PART: usize = 5 << 20;

/// What goes wrong with one request.
#[derive(Clone, Copy)]
pub enum Fault {
    /// The work is done, but the connection closes with no reply.
    LostReply,
    /// Nothing is done, and this is the status line.
    Status(&'static str),
}

/// The key, the number of the upload, and the parts.
type Uploads = BTreeMap<(String, String), BTreeMap<u32, Vec<u8>>>;

#[derive(Default)]
struct Store {
    blobs: BTreeMap<String, Vec<u8>>,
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
    body: Vec<u8>,
}

struct Reply {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// The length of a HEAD reply.
    len: Option<usize>,
}

fn reply(status: &'static str) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: Vec::new(),
        len: None,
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

fn etag(data: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    format!("\"{:032x}\"", h.finish())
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
    let len = headers
        .get("content-length")
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; len];
    input.read_exact(&mut body).ok()?;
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
        let now = self.blobs.get(&r.key).map(|d| etag(d));
        let failed = || error("412 Precondition Failed", "PreconditionFailed");
        match (r.headers.get("if-none-match"), r.headers.get("if-match")) {
            (Some(_), _) if now.is_some() => Some(failed()),
            (_, Some(_)) if now.is_none() => Some(error("404 Not Found", "NoSuchKey")),
            (_, Some(v)) if now.as_ref() != Some(v) => Some(failed()),
            _ => None,
        }
    }

    fn get(&self, r: &Request) -> Reply {
        let Some(data) = self.blobs.get(&r.key) else {
            return error("404 Not Found", "NoSuchKey");
        };
        let tag = ("etag", etag(data));
        if r.method == "HEAD" {
            return Reply {
                headers: vec![tag],
                len: Some(data.len()),
                ..reply("200 OK")
            };
        }
        let Some(range) = r.headers.get("range") else {
            return Reply {
                headers: vec![tag],
                body: data.clone(),
                ..reply("200 OK")
            };
        };
        let (a, b) = range["bytes=".len()..].split_once('-').unwrap();
        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        if a >= data.len() {
            return error("416 Range Not Satisfiable", "InvalidRange");
        }
        let end = data.len().min(b + 1);
        let span = format!("bytes {a}-{}/{}", end - 1, data.len());
        Reply {
            headers: vec![tag, ("content-range", span)],
            body: data[a..end].to_vec(),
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
                let (k, n) = (escape(k), d.len());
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
                    None => r.body.clone(),
                    Some(src) => {
                        let src = decode(src);
                        let (_, key) = src.split_once('/').unwrap();
                        let Some(d) = self.blobs.get(key) else {
                            return error("404 Not Found", "NoSuchKey");
                        };
                        let range = &r.headers["x-amz-copy-source-range"]["bytes=".len()..];
                        let (a, b) = range.split_once('-').unwrap();
                        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
                        d[a..b + 1].to_vec()
                    }
                };
                let tag = etag(&data);
                parts.insert(r.query["partNumber"].parse().unwrap(), data);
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
                let xml = String::from_utf8(r.body.clone()).unwrap();
                let numbers = tags(&xml, "PartNumber");
                let mut data = Vec::new();
                for (i, (n, tag)) in numbers.iter().zip(tags(&xml, "ETag")).enumerate() {
                    let tag = tag.replace("&quot;", "\"");
                    match parts.get(&n.parse().unwrap()) {
                        Some(p) if etag(p) != tag => {
                            return error("400 Bad Request", "InvalidPart");
                        }
                        None => return error("400 Bad Request", "InvalidPart"),
                        Some(p) if i + 1 < numbers.len() && p.len() < MIN_PART => {
                            return error("400 Bad Request", "EntityTooSmall");
                        }
                        Some(p) => data.extend_from_slice(p),
                    }
                }
                if let Some(bad) = self.condition(r) {
                    return bad;
                }
                let tag = etag(&data);
                self.blobs.insert(r.key.clone(), data);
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
                for key in tags(&String::from_utf8(r.body.clone()).unwrap(), "Key") {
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
                    let tag = etag(&r.body);
                    self.blobs.insert(r.key.clone(), r.body.clone());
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

fn serve(conn: TcpStream, store: &Mutex<Store>) {
    let mut input = BufReader::new(conn);
    let Some(r) = read_request(&mut input) else {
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
    let len = answer.len.unwrap_or(answer.body.len());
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
    }
}

impl Mini {
    pub fn start() -> Mini {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let store = Arc::<Mutex<Store>>::default();
        let shared = store.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let store = shared.clone();
                std::thread::spawn(move || serve(conn.unwrap(), &store));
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
