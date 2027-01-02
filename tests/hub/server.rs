//! A stand-in for the Hugging Face Hub on this machine: the preupload, LFS batch, multipart
//! completion, verify and commit endpoints of one model repository, and a second server in the
//! place of the storage the Hub hands uploads to. It keeps the files a real Hub would and every
//! request it got, so a test can check both what arrived and where the token went.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const REPO: &str = "ana/gpt-small";
pub const TOKEN: &str = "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01";
/// Files from this size travel as LFS objects, and from twice it in parts of this size.
pub const LFS_FROM: usize = 1 << 20;

#[derive(Clone, Debug)]
pub struct Request {
    pub storage: bool,
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    /// Whether it carried the header the stand-in asks whole uploads to carry.
    pub marked: bool,
    pub chunked: bool,
    pub length: usize,
}

#[derive(Default)]
pub struct State {
    pub requests: Vec<Request>,
    /// LFS objects received whole and checked against their SHA-256.
    pub objects: HashMap<String, Vec<u8>>,
    parts: HashMap<String, BTreeMap<usize, Vec<u8>>>,
    /// The repository's files after the last commit.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Each commit's summary and description.
    pub commits: Vec<(String, String)>,
    /// Paths the repository's .gitignore leaves out.
    pub ignored: Vec<String>,
    /// An error every Hub request gets instead of its answer.
    pub refuse: Option<(u16, String)>,
}

#[derive(Clone)]
pub struct StandIn {
    pub endpoint: String,
    storage: String,
    pub state: Arc<Mutex<State>>,
}

impl StandIn {
    pub fn start() -> StandIn {
        let hub = TcpListener::bind("127.0.0.1:0").unwrap();
        let store = TcpListener::bind("127.0.0.1:0").unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let stand_in = StandIn {
            endpoint: format!("http://{}", hub.local_addr().unwrap()),
            storage: format!("http://{}", store.local_addr().unwrap()),
            state,
        };
        for (listener, storage) in [(hub, false), (store, true)] {
            let served = stand_in.clone();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let served = served.clone();
                    thread::spawn(move || served.serve(stream.unwrap(), storage));
                }
            });
        }
        stand_in
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn serve(&self, stream: TcpStream, storage: bool) {
        let mut reader = BufReader::new(stream);
        let (request, body) = read_request(&mut reader, storage);
        self.state().requests.push(request.clone());
        let (status, reply, etag) = if storage {
            self.store(&request, body)
        } else {
            let (status, reply) = self.answer(&request, &body);
            (status, reply, None)
        };
        let mut stream = reader.into_inner();
        let etag = etag.map_or(String::new(), |e| format!("etag: \"{e}\"\r\n"));
        let head = format!(
            "HTTP/1.1 {status} Reply\r\ncontent-type: application/json\r\n{etag}content-length: {}\r\nconnection: close\r\n\r\n",
            reply.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(reply.as_bytes());
    }

    fn answer(&self, request: &Request, body: &[u8]) -> (u16, String) {
        if let Some((status, text)) = self.state().refuse.clone() {
            return (status, json!({ "error": text }).to_string());
        }
        if request.authorization.as_deref() != Some(&format!("Bearer {TOKEN}")) {
            return (401, json!({"error": "Invalid credentials"}).to_string());
        }
        let api = format!("/api/models/{REPO}/");
        let lfs = format!("/{REPO}.git/info/lfs/");
        let path = request.path.as_str();
        let reply = if path == format!("{api}preupload/main") {
            self.preupload(body)
        } else if path == format!("{lfs}objects/batch") {
            self.batch(body)
        } else if let Some(oid) = path.strip_prefix(&format!("{lfs}complete/")) {
            self.complete(oid, body)
        } else if path == format!("{lfs}objects/verify") {
            self.verify(body)
        } else if path == format!("{api}commit/main") {
            self.commit(body)
        } else {
            Err((404, "Repository not found".to_owned()))
        };
        match reply {
            Ok(value) => (200, value.to_string()),
            Err((status, text)) => (status, json!({ "error": text }).to_string()),
        }
    }

    fn preupload(&self, body: &[u8]) -> Result<Value, (u16, String)> {
        let asked: Value =
            serde_json::from_slice(body).map_err(|_| (400, "not JSON".to_owned()))?;
        let ignored = self.state().ignored.clone();
        let files: Vec<Value> = asked["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| {
                let path = file["path"].as_str().unwrap();
                let sample = decode_base64(file["sample"].as_str().unwrap());
                let large =
                    file["size"].as_u64().unwrap() >= LFS_FROM as u64 || sample.contains(&0);
                json!({
                    "path": path,
                    "uploadMode": if large { "lfs" } else { "regular" },
                    "shouldIgnore": ignored.iter().any(|i| i == path),
                })
            })
            .collect();
        Ok(json!({ "files": files }))
    }

    fn batch(&self, body: &[u8]) -> Result<Value, (u16, String)> {
        let asked: Value =
            serde_json::from_slice(body).map_err(|_| (400, "not JSON".to_owned()))?;
        if asked["ref"]["name"] != "main" || asked["hash_algo"] != "sha256" {
            return Err((422, "unexpected batch request".to_owned()));
        }
        let lfs = format!("{}/{REPO}.git/info/lfs", self.endpoint);
        let state = self.state();
        let objects: Vec<Value> = asked["objects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|object| {
                let oid = object["oid"].as_str().unwrap();
                let size = object["size"].as_u64().unwrap() as usize;
                if state.objects.contains_key(oid) {
                    return json!({"oid": oid, "size": size});
                }
                let verify = json!({"href": format!("{lfs}/objects/verify")});
                let upload = if size < 2 * LFS_FROM {
                    json!({"href": format!("{}/upload/{oid}", self.storage), "header": {"x-stand-in": "whole"}})
                } else {
                    let mut header = json!({"chunk_size": LFS_FROM.to_string()});
                    for part in 1..=size.div_ceil(LFS_FROM) {
                        header[format!("{part:05}")] = json!(format!("{}/part/{oid}/{part}", self.storage));
                    }
                    json!({"href": format!("{lfs}/complete/{oid}"), "header": header})
                };
                json!({"oid": oid, "size": size, "actions": {"upload": upload, "verify": verify}})
            })
            .collect();
        Ok(json!({"transfer": "basic", "objects": objects}))
    }

    fn store(&self, request: &Request, body: Vec<u8>) -> (u16, String, Option<String>) {
        let mut state = self.state();
        let names: Vec<&str> = request.path.split('/').collect();
        match names[..] {
            ["", "upload", oid] if request.method == "PUT" => {
                if sha256(&body) != oid {
                    return (400, "wrong content".to_owned(), None);
                }
                state.objects.insert(oid.to_owned(), body);
                (200, String::new(), None)
            }
            ["", "part", oid, part] if request.method == "PUT" => {
                let part: usize = part.parse().unwrap();
                state
                    .parts
                    .entry(oid.to_owned())
                    .or_default()
                    .insert(part, body);
                (200, String::new(), Some(format!("etag-{part}")))
            }
            _ => (404, String::new(), None),
        }
    }

    fn complete(&self, oid: &str, body: &[u8]) -> Result<Value, (u16, String)> {
        let asked: Value =
            serde_json::from_slice(body).map_err(|_| (400, "not JSON".to_owned()))?;
        let mut state = self.state();
        let parts = state.parts.remove(oid).unwrap_or_default();
        let listed: Vec<(usize, String)> = asked["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["partNumber"].as_u64().unwrap() as usize,
                    p["etag"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let expected: Vec<(usize, String)> = parts
            .keys()
            .map(|n| (*n, format!("\"etag-{n}\"")))
            .collect();
        let bytes: Vec<u8> = parts.into_values().flatten().collect();
        if asked["oid"] != oid || listed != expected || sha256(&bytes) != oid {
            return Err((400, "the parts do not make the object".to_owned()));
        }
        state.objects.insert(oid.to_owned(), bytes);
        Ok(json!({}))
    }

    fn verify(&self, body: &[u8]) -> Result<Value, (u16, String)> {
        let asked: Value =
            serde_json::from_slice(body).map_err(|_| (400, "not JSON".to_owned()))?;
        let oid = asked["oid"].as_str().unwrap_or_default();
        match self.state().objects.get(oid) {
            Some(bytes) if asked["size"].as_u64() == Some(bytes.len() as u64) => Ok(json!({})),
            _ => Err((404, "object not found".to_owned())),
        }
    }

    fn commit(&self, body: &[u8]) -> Result<Value, (u16, String)> {
        let mut state = self.state();
        let mut files = state.files.clone();
        let mut header = None;
        for line in body.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
            let line: Value =
                serde_json::from_slice(line).map_err(|_| (400, "not NDJSON".to_owned()))?;
            let value = &line["value"];
            match line["key"].as_str() {
                Some("header") => header = Some(value.clone()),
                Some("file") if value["encoding"] == "base64" => {
                    let path = value["path"].as_str().unwrap().to_owned();
                    files.insert(path, decode_base64(value["content"].as_str().unwrap()));
                }
                Some("lfsFile") if value["algo"] == "sha256" => {
                    let oid = value["oid"].as_str().unwrap();
                    let bytes = state
                        .objects
                        .get(oid)
                        .ok_or((400, format!("no LFS object {oid}")))?;
                    if value["size"].as_u64() != Some(bytes.len() as u64) {
                        return Err((400, "wrong size".to_owned()));
                    }
                    files.insert(value["path"].as_str().unwrap().to_owned(), bytes.clone());
                }
                _ => return Err((400, "unknown operation".to_owned())),
            }
        }
        let header = header.ok_or((400, "no header".to_owned()))?;
        let summary = header["summary"].as_str().unwrap_or_default().to_owned();
        let description = header["description"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        state.commits.push((summary, description));
        state.files = files;
        let oid = format!("{:040x}", state.commits.len());
        Ok(json!({"commitOid": oid, "commitUrl": format!("{}/{REPO}/commit/{oid}", self.endpoint)}))
    }
}

fn read_request(reader: &mut BufReader<TcpStream>, storage: bool) -> (Request, Vec<u8>) {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut words = line.split_whitespace();
    let (method, path) = (
        words.next().unwrap().to_owned(),
        words.next().unwrap().to_owned(),
    );
    let (mut length, mut chunked, mut authorization, mut marked) = (0, false, None, false);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':').unwrap();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap(),
            "transfer-encoding" => chunked = value.trim().eq_ignore_ascii_case("chunked"),
            "authorization" => authorization = Some(value.trim().to_owned()),
            "x-stand-in" => marked = value.trim() == "whole",
            _ => {}
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).unwrap();
            let size = usize::from_str_radix(size.trim(), 16).unwrap();
            let mut chunk = vec![0; size + 2];
            reader.read_exact(&mut chunk).unwrap();
            body.extend_from_slice(&chunk[..size]);
            if size == 0 {
                break;
            }
        }
    } else {
        body.resize(length, 0);
        reader.read_exact(&mut body).unwrap();
    }
    let request = Request {
        storage,
        method,
        path,
        authorization,
        marked,
        chunked,
        length: body.len(),
    };
    (request, body)
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn decode_base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut bits, mut held) = (0u32, 0);
    for byte in text.bytes().filter(|b| *b != b'=') {
        let value = ALPHABET.iter().position(|a| *a == byte).unwrap() as u32;
        bits = bits << 6 | value;
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}
