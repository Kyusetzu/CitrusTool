//! Stand-ins for a 3DS on the network, for tests: an FTP server that answers like ftpd and a
//! listener that behaves like FBI's network install.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

/// An FTP server on `127.0.0.1` that serves a temp folder as `/` and answers like ftpd: any
/// user is accepted, PASV only (EPSV is unknown), MDTM is not implemented, and a rename never
/// replaces an existing file.
pub struct FakeFtpd {
    /// "127.0.0.1:<port>".
    pub addr: String,
    /// The folder served as `/`, like the console's SD card.
    pub root: tempfile::TempDir,
    /// Every command the server received, in order.
    log: Arc<std::sync::Mutex<Vec<String>>>,
}

impl FakeFtpd {
    pub fn start() -> FakeFtpd {
        Self::spawn(Mode::Normal(usize::MAX))
    }

    /// A server that accepts the connection and never says anything.
    pub fn silent() -> FakeFtpd {
        Self::spawn(Mode::Silent)
    }

    /// A server that hangs up after `stores` finished uploads.
    pub fn drop_after(stores: usize) -> FakeFtpd {
        Self::spawn(Mode::Normal(stores))
    }

    /// A server that hangs up when asked to list a folder.
    pub fn drop_on_list() -> FakeFtpd {
        Self::spawn(Mode::DropOnList)
    }

    /// The commands received so far.
    pub fn commands(&self) -> Vec<String> {
        self.log.lock().map(|log| log.clone()).unwrap_or_default()
    }

    fn spawn(mode: Mode) -> FakeFtpd {
        let root = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let served = root.path().to_path_buf();
        let stores = Arc::new(AtomicUsize::new(0));
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let server_log = log.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (served, stores, log) = (served.clone(), stores.clone(), server_log.clone());
                thread::spawn(move || match mode {
                    Mode::Silent => {
                        thread::sleep(Duration::from_secs(30));
                        drop(stream);
                    }
                    Mode::Normal(limit) => {
                        let _ = session(stream, &served, &stores, limit, false, &log);
                    }
                    Mode::DropOnList => {
                        let _ = session(stream, &served, &stores, usize::MAX, true, &log);
                    }
                });
            }
        });
        FakeFtpd { addr, root, log }
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Silent,
    /// Hang up after this many uploads in total.
    Normal(usize),
    /// Hang up on a folder listing.
    DropOnList,
}

fn local(root: &Path, path: &str) -> PathBuf {
    root.join(path.trim_start_matches('/'))
}

fn session(
    stream: TcpStream,
    root: &Path,
    stores: &AtomicUsize,
    limit: usize,
    drop_on_list: bool,
    log: &std::sync::Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut passive: Option<TcpListener> = None;
    let mut rename_from: Option<PathBuf> = None;
    write!(out, "220 fake ftpd\r\n")?;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if let Ok(mut log) = log.lock() {
            log.push(line.to_string());
        }
        let (verb, arg) = line.split_once(' ').unwrap_or((line, ""));
        if drop_on_list && matches!(verb, "MLSD" | "LIST") {
            return Ok(());
        }
        let path = local(root, arg);
        match verb.to_ascii_uppercase().as_str() {
            "USER" | "PASS" => write!(out, "230 OK\r\n")?,
            "TYPE" | "OPTS" | "NOOP" => write!(out, "200 OK\r\n")?,
            "PWD" => write!(out, "257 \"/\"\r\n")?,
            "CWD" if path.is_dir() => write!(out, "250 OK\r\n")?,
            "CWD" => write!(out, "550 no such folder\r\n")?,
            "MDTM" => write!(out, "502 Command not implemented\r\n")?,
            "PASV" => {
                let listener = TcpListener::bind("127.0.0.1:0")?;
                let port = listener.local_addr()?.port();
                passive = Some(listener);
                write!(
                    out,
                    "227 Entering Passive Mode (127,0,0,1,{},{})\r\n",
                    port / 256,
                    port % 256
                )?;
            }
            "STOR" => {
                let Some(listener) = passive.take() else {
                    write!(out, "425 use PASV first\r\n")?;
                    continue;
                };
                write!(out, "150 Ready\r\n")?;
                let (mut data, _) = listener.accept()?;
                let mut bytes = Vec::new();
                data.read_to_end(&mut bytes)?;
                fs::write(&path, bytes)?;
                write!(out, "226 OK\r\n")?;
                if stores.fetch_add(1, Ordering::SeqCst) + 1 >= limit {
                    return Ok(());
                }
            }
            "RETR" => {
                let Some(listener) = passive.take() else {
                    write!(out, "425 use PASV first\r\n")?;
                    continue;
                };
                match fs::read(&path) {
                    Ok(bytes) => {
                        write!(out, "150 Ready\r\n")?;
                        let (mut data, _) = listener.accept()?;
                        data.write_all(&bytes)?;
                        drop(data);
                        write!(out, "226 OK\r\n")?;
                    }
                    Err(_) => write!(out, "550 no such file\r\n")?,
                }
            }
            "MLSD" => {
                let Some(listener) = passive.take() else {
                    write!(out, "425 use PASV first\r\n")?;
                    continue;
                };
                let Ok(entries) = fs::read_dir(&path) else {
                    write!(out, "550 no such folder\r\n")?;
                    continue;
                };
                write!(out, "150 Ready\r\n")?;
                let (mut data, _) = listener.accept()?;
                for entry in entries.flatten() {
                    let kind = if entry.path().is_dir() { "dir" } else { "file" };
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    write!(
                        data,
                        "type={kind};size={size}; {}\r\n",
                        entry.file_name().to_string_lossy()
                    )?;
                }
                drop(data);
                write!(out, "226 OK\r\n")?;
            }
            "SIZE" => match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => write!(out, "213 {}\r\n", meta.len())?,
                _ => write!(out, "550 no such file\r\n")?,
            },
            "DELE" => match fs::remove_file(&path) {
                Ok(()) => write!(out, "250 OK\r\n")?,
                Err(_) => write!(out, "550 no such file\r\n")?,
            },
            "MKD" => match fs::create_dir(&path) {
                Ok(()) => write!(out, "257 \"{arg}\" created\r\n")?,
                Err(_) => write!(out, "550 cannot create\r\n")?,
            },
            "RMD" => match fs::remove_dir(&path) {
                Ok(()) => write!(out, "250 OK\r\n")?,
                Err(_) => write!(out, "550 cannot remove\r\n")?,
            },
            "RNFR" if path.exists() => {
                rename_from = Some(path);
                write!(out, "350 OK\r\n")?;
            }
            "RNFR" => write!(out, "550 no such file\r\n")?,
            "RNTO" => match rename_from.take() {
                Some(from) if !path.exists() => match fs::rename(from, &path) {
                    Ok(()) => write!(out, "250 OK\r\n")?,
                    Err(_) => write!(out, "550 cannot rename\r\n")?,
                },
                _ => write!(out, "550 cannot rename\r\n")?,
            },
            "QUIT" => {
                write!(out, "221 Bye\r\n")?;
                return Ok(());
            }
            _ => write!(out, "502 Command not implemented\r\n")?,
        }
    }
}

/// A stand-in for FBI's network install on `127.0.0.1`: it takes one URL list, downloads the
/// first URL over HTTP, reports what it got and answers with the 0x00 byte.
pub struct FakeFbi {
    /// "127.0.0.1:<port>".
    pub addr: String,
}

impl FakeFbi {
    /// The fake and a channel that yields (URL, downloaded bytes).
    pub fn start() -> (FakeFbi, std::sync::mpsc::Receiver<(String, Vec<u8>)>) {
        let (send, receive) = std::sync::mpsc::channel();
        let addr = Self::spawn(move |mut control, urls| {
            let url = urls.lines().next().unwrap_or("").to_string();
            let target = url.trim_start_matches("http://");
            let (host, path) = target.split_once('/').unwrap_or((target, ""));
            let mut http = TcpStream::connect(host).unwrap();
            write!(http, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            let mut response = Vec::new();
            http.read_to_end(&mut response).unwrap();
            let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let body = response[split + 4..].to_vec();
            send.send((url, body)).unwrap();
            control.write_all(&[0]).unwrap();
        });
        (FakeFbi { addr }, receive)
    }

    /// A fake whose network first opens a connection to the PC's server and drops it unanswered,
    /// as a stray client would, and then downloads as [`FakeFbi::start`] does.
    pub fn after_a_stray_connection() -> (FakeFbi, std::sync::mpsc::Receiver<(String, Vec<u8>)>) {
        let (send, receive) = std::sync::mpsc::channel();
        let addr = Self::spawn(move |mut control, urls| {
            let url = urls.lines().next().unwrap_or("").to_string();
            let target = url.trim_start_matches("http://");
            let (host, path) = target.split_once('/').unwrap_or((target, ""));
            drop(TcpStream::connect(host).unwrap());
            thread::sleep(Duration::from_millis(200));
            let mut http = TcpStream::connect(host).unwrap();
            write!(http, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            let mut response = Vec::new();
            http.read_to_end(&mut response).unwrap();
            let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            send.send((url, response[split + 4..].to_vec())).unwrap();
            control.write_all(&[0]).unwrap();
        });
        (FakeFbi { addr }, receive)
    }

    /// A fake that starts the download and then stops reading, as a console whose Wi-Fi sleeps.
    pub fn stalls_download() -> FakeFbi {
        let addr = Self::spawn(|control, urls| {
            let url = urls.lines().next().unwrap_or("").to_string();
            let target = url.trim_start_matches("http://").to_string();
            let (host, path) = target.split_once('/').unwrap_or((&target, ""));
            let mut http = TcpStream::connect(host).unwrap();
            write!(http, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            thread::sleep(Duration::from_secs(30));
            drop((http, control));
        });
        FakeFbi { addr }
    }

    /// A fake that takes the URL list and never downloads anything.
    pub fn never_downloads() -> FakeFbi {
        let addr = Self::spawn(|control, _| {
            thread::sleep(Duration::from_secs(30));
            drop(control);
        });
        FakeFbi { addr }
    }

    fn spawn(handle: impl FnOnce(TcpStream, String) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let (mut control, _) = listener.accept().unwrap();
            let mut len = [0u8; 4];
            control.read_exact(&mut len).unwrap();
            let mut urls = vec![0u8; u32::from_be_bytes(len) as usize];
            control.read_exact(&mut urls).unwrap();
            handle(control, String::from_utf8(urls).unwrap());
        });
        addr
    }
}
