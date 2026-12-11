//! A stand-in download server on loopback, serving a folder laid out like the bucket, and the
//! made-up release signing key and releases the tests publish into it. Nothing here contacts a
//! real address; every key is made when a test runs.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use zerohead_update::{ReleaseNoteEntry, Tuning, Updater};

pub const PLATFORM: &str = "linux-x86_64";

// ---------- keys and statements ----------

pub struct Key {
    pair: Ed25519KeyPair,
    pub public: [u8; 32],
}

impl Key {
    pub fn new() -> Key {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public = pair.public_key().as_ref().try_into().unwrap();
        Key { pair, public }
    }

    pub fn id(&self) -> String {
        zerohead_update::keys::key_id(&self.public)
    }

    pub fn sign(&self, bytes: &[u8]) -> String {
        STANDARD.encode(self.pair.sign(bytes).as_ref())
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The fields of a statement; `statement` signs them with `key`.
#[derive(Clone)]
pub struct Fields {
    pub key_id: String,
    pub platform: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
}

impl Fields {
    pub fn signed_part(&self) -> String {
        format!(
            "zerohead release\nkey={}\nplatform={}\nversion={}\nfile={}\nsha256={}\n",
            self.key_id, self.platform, self.version, self.file, self.sha256
        )
    }

    pub fn statement(&self, key: &Key) -> String {
        let signed = self.signed_part();
        format!("{signed}signature={}\n", key.sign(signed.as_bytes()))
    }
}

// ---------- archives ----------

pub fn file_name(version: &str) -> String {
    format!("zerohead-{version}-{PLATFORM}.tar.gz")
}

/// A tar.gz holding `zerohead-<version>-<platform>/zerohead` with `program` as its content, and
/// a LICENSE beside it.
pub fn archive(version: &str, program: &[u8]) -> Vec<u8> {
    archive_with(&format!("zerohead-{version}-{PLATFORM}/zerohead"), program)
}

pub fn archive_with(program_path: &str, program: &[u8]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, bytes, mode) in [
        (
            format!("{}/LICENSE", program_path.rsplit_once('/').unwrap().0),
            &b"MIT\n"[..],
            0o644,
        ),
        (program_path.to_owned(), program, 0o755),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        tar.append_data(&mut header, path, bytes).unwrap();
    }
    let tar = tar.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

/// A program that prints `zerohead <version>` for `--version`.
pub fn program_saying(version: &str) -> Vec<u8> {
    format!("#!/bin/sh\necho \"zerohead {version}\"\n").into_bytes()
}

// ---------- the bucket ----------

/// What a release in the bucket looks like. The defaults are a good release of `version`.
pub struct Release {
    pub version: String,
    pub archive: Vec<u8>,
    /// What `latest/` says; defaults follow the archive.
    pub latest: Option<String>,
    pub statement_fields: Option<Box<dyn Fn(Fields) -> Fields>>,
    /// Sign with another key than the one the test trusts.
    pub signer: Option<Key>,
    /// Do not publish a statement at all.
    pub no_statement: bool,
    /// Change the archive after it was signed.
    pub swap_archive_after_signing: Option<Vec<u8>>,
    /// Release notes entries to publish as signed `notes.json` + `notes.json.signed`.
    pub notes: Option<Vec<ReleaseNoteEntry>>,
}

impl Release {
    pub fn good(version: &str) -> Release {
        Release {
            version: version.to_owned(),
            archive: archive(version, &program_saying(version)),
            latest: None,
            statement_fields: None,
            signer: None,
            no_statement: false,
            swap_archive_after_signing: None,
            notes: None,
        }
    }

    pub fn with_program(version: &str, program: &[u8]) -> Release {
        Release {
            archive: archive(version, program),
            ..Release::good(version)
        }
    }
}

/// A folder laid out like the bucket, and the key the test trusts.
pub struct Bucket {
    pub dir: tempfile::TempDir,
    pub key: Key,
}

impl Bucket {
    pub fn new() -> Bucket {
        Bucket {
            dir: tempfile::tempdir().unwrap(),
            key: Key::new(),
        }
    }

    pub fn path(&self, key: &str) -> PathBuf {
        self.dir.path().join(key)
    }

    fn put(&self, key: &str, bytes: &[u8]) {
        let path = self.path(key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Publishes `release` as `releases/<version>/…` and points `latest/` at it.
    pub fn publish(&self, release: Release) {
        let version = &release.version;
        let file = file_name(version);
        let sha = sha256_hex(&release.archive);
        let fields = Fields {
            key_id: release.signer.as_ref().unwrap_or(&self.key).id(),
            platform: PLATFORM.to_owned(),
            version: version.clone(),
            file: file.clone(),
            sha256: sha.clone(),
        };
        let fields = match &release.statement_fields {
            Some(change) => change(fields),
            None => fields,
        };
        let signer = release.signer.as_ref().unwrap_or(&self.key);
        if !release.no_statement {
            self.put(
                &format!("releases/{version}/{file}.signed"),
                fields.statement(signer).as_bytes(),
            );
        }
        self.put(
            &format!("releases/{version}/{file}.sha256"),
            format!("{sha}  {file}\n").as_bytes(),
        );
        let served = release
            .swap_archive_after_signing
            .as_ref()
            .unwrap_or(&release.archive);
        self.put(&format!("releases/{version}/{file}"), served);
        let latest = release
            .latest
            .unwrap_or_else(|| format!("version={version}\nfile={file}\nsha256={sha}\n"));
        self.put(&format!("latest/{PLATFORM}"), latest.as_bytes());
        if let Some(entries) = release.notes {
            self.publish_notes(version, &entries, signer);
        }
    }

    pub fn publish_notes(&self, version: &str, entries: &[ReleaseNoteEntry], signer: &Key) {
        let json = serde_json::to_vec(entries).unwrap();
        let sum = sha256_hex(&json);
        let signed_part = format!(
            "zerohead release notes\nkey={}\nversion={version}\nfile=notes.json\nsha256={sum}\n",
            signer.id()
        );
        let stmt = format!(
            "{signed_part}signature={}\n",
            signer.sign(signed_part.as_bytes())
        );
        self.put(&format!("releases/{version}/notes.json"), &json);
        self.put(
            &format!("releases/{version}/notes.json.signed"),
            stmt.as_bytes(),
        );
    }
}

impl Bucket {
    /// Publishes a good release of another platform (`plan/19` §4): `archive` is already packed
    /// the way that platform's is, under that platform's file name.
    pub fn publish_on(&self, platform: &str, version: &str, archive: &[u8]) {
        let file = zerohead_update::archive_name(version, platform);
        let sha = sha256_hex(archive);
        let fields = Fields {
            key_id: self.key.id(),
            platform: platform.to_owned(),
            version: version.to_owned(),
            file: file.clone(),
            sha256: sha.clone(),
        };
        self.put(
            &format!("releases/{version}/{file}.signed"),
            fields.statement(&self.key).as_bytes(),
        );
        self.put(&format!("releases/{version}/{file}"), archive);
        self.put(
            &format!("latest/{platform}"),
            format!("version={version}\nfile={file}\nsha256={sha}\n").as_bytes(),
        );
    }
}

// ---------- the stand-in server ----------

#[derive(Clone, Debug)]
pub enum Behaviour {
    /// Answer with this status and no body.
    Status(u16),
    /// Wait this long before answering.
    Slow(Duration),
    /// Promise the whole body, send half of it, and close.
    CutShort,
    /// No content length: send the body until it ends, however big.
    NoLength,
}

pub struct Server {
    pub base: String,
    pub addr: SocketAddr,
    behaviours: Arc<Mutex<HashMap<String, Behaviour>>>,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn start(root: &Path) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = Server {
            base: format!("http://{addr}/download"),
            addr,
            behaviours: Arc::default(),
            requests: Arc::default(),
            stop: Arc::default(),
        };
        let (root, behaviours, requests, stop) = (
            root.to_owned(),
            server.behaviours.clone(),
            server.requests.clone(),
            server.stop.clone(),
        );
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (root, behaviours, requests) =
                            (root.clone(), behaviours.clone(), requests.clone());
                        std::thread::spawn(move || serve(stream, &root, &behaviours, &requests));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        server
    }

    /// Changes how a path (`latest/linux-x86_64`, `releases/…`) is answered.
    pub fn behave(&self, path: &str, behaviour: Behaviour) {
        self.behaviours
            .lock()
            .unwrap()
            .insert(path.to_owned(), behaviour);
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    pub fn updater(&self, running: &str, trusted: &[[u8; 32]]) -> Updater {
        Updater::for_test(running, &self.base, trusted)
    }

    pub fn quick(&self) -> Tuning {
        Tuning {
            connect: Duration::from_secs(2),
            small_total: Duration::from_millis(600),
            archive_total: Duration::from_secs(5),
            run_check: Duration::from_secs(10),
            ..Tuning::default()
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn serve(
    mut stream: TcpStream,
    root: &Path,
    behaviours: &Mutex<HashMap<String, Behaviour>>,
    requests: &Mutex<Vec<String>>,
) {
    let _ = stream.set_nonblocking(false);
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let target = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let path = target.strip_prefix("/download/").unwrap_or("").to_owned();
    requests.lock().unwrap().push(path.clone());
    let behaviour = behaviours.lock().unwrap().get(&path).cloned();
    if let Some(Behaviour::Status(code)) = behaviour {
        let _ = write!(
            stream,
            "HTTP/1.1 {code} Nope\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        );
        return;
    }
    if let Some(Behaviour::Slow(wait)) = behaviour {
        std::thread::sleep(wait);
    }
    let file = root.join(&path);
    let body = match (path.contains(".."), std::fs::read(&file)) {
        (false, Ok(body)) if file.is_file() => body,
        _ => {
            let _ = write!(
                stream,
                "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            return;
        }
    };
    match behaviour {
        Some(Behaviour::CutShort) => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&body[..body.len() / 2]);
        }
        Some(Behaviour::NoLength) => {
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n");
            let _ = stream.write_all(&body);
        }
        _ => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&body);
        }
    }
    let _ = stream.flush();
}

/// Names of everything in `dir`, sorted.
pub fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}
