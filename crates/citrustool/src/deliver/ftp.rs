//! A small FTP client for the 3DS's FTP server (ftpd): passive mode, binary transfers, and the
//! handful of commands a mod mirror and a CIA upload need. Every socket has timeouts, so a
//! console that went to sleep ends in an error instead of a hanging job.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use super::mirror::{Found, ModSink, PART};
use super::record::{RECORD, RecordFile};

/// What went wrong talking to the console. Every text names the address and what to check.
#[derive(Debug, thiserror::Error)]
pub enum FtpError {
    #[error("{0}")]
    Unreachable(String),
    #[error("{0}")]
    Timeout(String),
    /// The server answered with an error code.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Io(String),
    #[error("cancelled")]
    Cancelled,
}

/// A logged-in FTP session with binary transfers.
pub struct Ftp {
    addr: String,
    peer: IpAddr,
    control: TcpStream,
    reader: BufReader<TcpStream>,
    timeout: Duration,
}

/// A server reply: its code and its text (all lines joined).
struct Reply {
    code: u16,
    text: String,
}

/// What a server answers to SIZE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSize {
    Is(u64),
    NoFile,
    /// It knows no SIZE.
    NotSaid,
}

impl Ftp {
    /// Connects to `addr` ("host:port"), logs in anonymously and switches to binary mode.
    pub fn connect(addr: &str, timeout: Duration) -> Result<Ftp, FtpError> {
        let unreachable = |detail: String| {
            FtpError::Unreachable(format!(
                "cannot reach the 3DS at {addr}: is ftpd running and the console on the same network? ({detail})"
            ))
        };
        let socket: SocketAddr = addr
            .to_socket_addrs()
            .map_err(|err| unreachable(err.to_string()))?
            .next()
            .ok_or_else(|| unreachable("no address".to_string()))?;
        let control = TcpStream::connect_timeout(&socket, timeout).map_err(|err| {
            if err.kind() == io::ErrorKind::TimedOut {
                FtpError::Timeout(format!(
                    "the 3DS at {addr} did not answer within {} s: is ftpd running and the console awake?",
                    timeout.as_secs()
                ))
            } else {
                unreachable(err.to_string())
            }
        })?;
        control
            .set_read_timeout(Some(timeout))
            .and_then(|()| control.set_write_timeout(Some(timeout)))
            .map_err(|err| FtpError::Io(err.to_string()))?;
        let reader = BufReader::new(
            control
                .try_clone()
                .map_err(|err| FtpError::Io(err.to_string()))?,
        );
        let mut ftp = Ftp {
            addr: addr.to_string(),
            peer: socket.ip(),
            control,
            reader,
            timeout,
        };
        ftp.expect(&[220])?;
        let user = ftp.command("USER anonymous")?;
        match user.code {
            230 => {}
            331 => {
                ftp.command_expect("PASS anonymous@", &[230, 202])?;
            }
            _ => return Err(ftp.refused("log in", &user)),
        }
        ftp.command_expect("TYPE I", &[200])?;
        Ok(ftp)
    }

    /// The address this session talks to.
    pub fn addr(&self) -> &str {
        &self.addr
    }

    fn io_error(&self, err: io::Error) -> FtpError {
        if matches!(
            err.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ) {
            FtpError::Timeout(format!(
                "the 3DS at {} did not answer within {} s: is ftpd running and the console awake?",
                self.addr,
                self.timeout.as_secs()
            ))
        } else {
            FtpError::Io(format!(
                "the connection to the 3DS at {} failed: {err}",
                self.addr
            ))
        }
    }

    fn refused(&self, what: &str, reply: &Reply) -> FtpError {
        FtpError::Refused(format!(
            "the 3DS at {} refused to {what}: {} {}",
            self.addr, reply.code, reply.text
        ))
    }

    fn read_reply(&mut self) -> Result<Reply, FtpError> {
        let mut line = String::new();
        let read = |reader: &mut BufReader<TcpStream>, line: &mut String| {
            line.clear();
            reader.read_line(line)
        };
        if read(&mut self.reader, &mut line).map_err(|err| self.io_error(err))? == 0 {
            return Err(FtpError::Io(format!(
                "the 3DS at {} closed the connection",
                self.addr
            )));
        }
        let code: u16 = line
            .get(..3)
            .and_then(|digits| digits.parse().ok())
            .ok_or_else(|| FtpError::Io(format!("unexpected answer from {}: {line}", self.addr)))?;
        let mut text = line.get(4..).unwrap_or("").trim_end().to_string();
        if line.as_bytes().get(3) == Some(&b'-') {
            let end = format!("{code} ");
            loop {
                if read(&mut self.reader, &mut line).map_err(|err| self.io_error(err))? == 0 {
                    break;
                }
                text.push(' ');
                text.push_str(line.trim_end());
                if line.starts_with(&end) {
                    break;
                }
            }
        }
        Ok(Reply { code, text })
    }

    fn expect(&mut self, codes: &[u16]) -> Result<Reply, FtpError> {
        let reply = self.read_reply()?;
        if codes.contains(&reply.code) {
            Ok(reply)
        } else {
            Err(self.refused("answer", &reply))
        }
    }

    fn command(&mut self, line: &str) -> Result<Reply, FtpError> {
        // a file name with a line break would end the command and start another one
        if line.contains(['\r', '\n']) {
            return Err(FtpError::Refused(format!(
                "{line:?} contains a line break and cannot be sent over FTP"
            )));
        }
        self.control
            .write_all(format!("{line}\r\n").as_bytes())
            .map_err(|err| self.io_error(err))?;
        self.read_reply()
    }

    fn command_expect(&mut self, line: &str, codes: &[u16]) -> Result<Reply, FtpError> {
        let reply = self.command(line)?;
        if codes.contains(&reply.code) {
            Ok(reply)
        } else {
            Err(self.refused(line, &reply))
        }
    }

    /// Opens a passive data connection.
    fn passive(&mut self) -> Result<TcpStream, FtpError> {
        let reply = self.command_expect("PASV", &[227])?;
        let numbers: Vec<u16> = reply
            .text
            .split(|c: char| !c.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect();
        let port = match numbers.len() {
            n if n >= 6 => numbers[n - 2] * 256 + numbers[n - 1],
            _ => {
                return Err(FtpError::Io(format!(
                    "unexpected PASV answer: {}",
                    reply.text
                )));
            }
        };
        // the control connection's address, not the one in the reply: right behind NAT too
        let data = TcpStream::connect_timeout(&SocketAddr::new(self.peer, port), self.timeout)
            .map_err(|err| self.io_error(err))?;
        data.set_read_timeout(Some(self.timeout))
            .and_then(|()| data.set_write_timeout(Some(self.timeout)))
            .map_err(|err| self.io_error(err))?;
        Ok(data)
    }

    pub fn pwd(&mut self) -> Result<String, FtpError> {
        let reply = self.command_expect("PWD", &[257])?;
        Ok(reply.text.split('"').nth(1).unwrap_or("/").to_string())
    }

    /// Creates `path` and every missing parent.
    pub fn mkdir_all(&mut self, path: &str) -> Result<(), FtpError> {
        let mut current = String::new();
        for part in path.split('/').filter(|part| !part.is_empty()) {
            current.push('/');
            current.push_str(part);
            let reply = self.command(&format!("MKD {current}"))?;
            if reply.code != 257 && !(reply.code == 550 && self.is_dir(&current)?) {
                return Err(self.refused(&format!("create {current}"), &reply));
            }
        }
        Ok(())
    }

    fn is_dir(&mut self, path: &str) -> Result<bool, FtpError> {
        Ok(self.command(&format!("CWD {path}"))?.code == 250)
    }

    /// Uploads `data` to `path`.
    pub fn put(&mut self, path: &str, data: &[u8]) -> Result<(), FtpError> {
        let mut stream = self.passive()?;
        self.command_expect(&format!("STOR {path}"), &[125, 150])?;
        stream.write_all(data).map_err(|err| self.io_error(err))?;
        stream.flush().map_err(|err| self.io_error(err))?;
        let _ = stream.shutdown(Shutdown::Write);
        drop(stream);
        self.expect(&[226, 250]).map(|_| ())
    }

    /// Uploads everything `source` yields to `path`, telling `progress` how many bytes are through.
    pub fn put_from(
        &mut self,
        path: &str,
        source: &mut dyn Read,
        progress: &super::Progress,
        cancel: &citrus_core::output::Cancel,
    ) -> Result<u64, FtpError> {
        let mut stream = self.passive()?;
        self.command_expect(&format!("STOR {path}"), &[125, 150])?;
        let mut buffer = vec![0u8; 64 * 1024];
        let mut sent = 0u64;
        loop {
            if cancel.is_cancelled() {
                // the half-sent file stays under its temporary name; the caller removes it
                return Err(FtpError::Cancelled);
            }
            let read = source.read(&mut buffer).map_err(|err| self.io_error(err))?;
            if read == 0 {
                break;
            }
            stream
                .write_all(&buffer[..read])
                .map_err(|err| self.io_error(err))?;
            sent += read as u64;
            progress.set(0, 1, sent);
        }
        stream.flush().map_err(|err| self.io_error(err))?;
        let _ = stream.shutdown(Shutdown::Write);
        drop(stream);
        self.expect(&[226, 250])?;
        progress.set(1, 1, sent);
        Ok(sent)
    }

    /// Downloads `path`; none if it does not exist.
    pub fn get(&mut self, path: &str) -> Result<Option<Vec<u8>>, FtpError> {
        let mut stream = self.passive()?;
        let reply = self.command(&format!("RETR {path}"))?;
        match reply.code {
            125 | 150 => {}
            550 => return Ok(None),
            _ => return Err(self.refused(&format!("send {path}"), &reply)),
        }
        let mut data = Vec::new();
        stream
            .read_to_end(&mut data)
            .map_err(|err| self.io_error(err))?;
        drop(stream);
        self.expect(&[226, 250])?;
        Ok(Some(data))
    }

    /// The size of the file `path`, as the server says it.
    pub fn size(&mut self, path: &str) -> Result<FileSize, FtpError> {
        let reply = self.command(&format!("SIZE {path}"))?;
        Ok(match (reply.code, reply.text.trim().parse()) {
            (213, Ok(size)) => FileSize::Is(size),
            (550, _) => FileSize::NoFile,
            _ => FileSize::NotSaid,
        })
    }

    /// Deletes the file `path`; a missing file is not an error.
    pub fn delete(&mut self, path: &str) -> Result<(), FtpError> {
        self.command_expect(&format!("DELE {path}"), &[250, 550])
            .map(|_| ())
    }

    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), FtpError> {
        self.command_expect(&format!("RNFR {from}"), &[350])?;
        self.command_expect(&format!("RNTO {to}"), &[250])
            .map(|_| ())
    }

    pub fn rmdir(&mut self, path: &str) -> Result<(), FtpError> {
        self.command_expect(&format!("RMD {path}"), &[250])
            .map(|_| ())
    }

    /// The entries of the folder `path` as (name, is a folder), sorted; none if it does not exist.
    pub fn list(&mut self, path: &str) -> Result<Vec<(String, bool)>, FtpError> {
        let mut stream = self.passive()?;
        let reply = self.command(&format!("MLSD {path}"))?;
        let mlsd = match reply.code {
            125 | 150 => true,
            550 => return Ok(Vec::new()),
            _ => {
                drop(stream);
                stream = self.passive()?;
                let reply = self.command(&format!("LIST {path}"))?;
                match reply.code {
                    125 | 150 => false,
                    550 => return Ok(Vec::new()),
                    _ => return Err(self.refused(&format!("list {path}"), &reply)),
                }
            }
        };
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|err| self.io_error(err))?;
        drop(stream);
        self.expect(&[226, 250])?;
        let text = String::from_utf8_lossy(&raw);
        let mut out: Vec<(String, bool)> = text
            .lines()
            .filter_map(|line| {
                if mlsd {
                    parse_mlsd(line)
                } else {
                    parse_list(line)
                }
            })
            .filter(|(name, _)| name != "." && name != "..")
            .collect();
        out.sort();
        Ok(out)
    }

    pub fn quit(mut self) -> Result<(), FtpError> {
        self.command("QUIT").map(|_| ())
    }
}

/// `type=dir;size=0; name` → (name, true).
fn parse_mlsd(line: &str) -> Option<(String, bool)> {
    let (facts, name) = line.split_once(' ')?;
    let kind = facts
        .split(';')
        .find_map(|fact| fact.strip_prefix("type="))
        .unwrap_or("file")
        .to_ascii_lowercase();
    if kind == "cdir" || kind == "pdir" {
        return None;
    }
    Some((name.to_string(), kind == "dir"))
}

/// A Unix-style `LIST` line: the name follows the eighth field.
fn parse_list(line: &str) -> Option<(String, bool)> {
    let mut rest = line.trim_end();
    for _ in 0..8 {
        rest = rest.trim_start();
        rest = &rest[rest.find(' ')?..];
    }
    Some((rest.trim_start().to_string(), line.starts_with('d')))
}

/// Connects, logs in and disconnects again, for Setup's "Test connection".
pub fn test_connection(addr: &str, timeout: Duration) -> Result<String, FtpError> {
    let mut ftp = Ftp::connect(addr, timeout)?;
    let dir = ftp.pwd()?;
    let _ = ftp.quit();
    Ok(format!("connected to {addr} (folder {dir})"))
}

/// A title folder on the console's SD card, reached over FTP.
pub struct FtpSink {
    ftp: Ftp,
    root: String,
    name: String,
    existing: Option<String>,
}

impl FtpSink {
    /// The title folder `<root>/<ID>` (16 uppercase hex), or an existing one whose name matches in
    /// any case.
    pub fn new(mut ftp: Ftp, root: &str, title_id: u64) -> Result<FtpSink, FtpError> {
        let name = format!("{title_id:016X}");
        let root = root.trim_end_matches('/').to_string();
        // a listing that fails must not look like an empty folder: the control channel may be
        // out of step after it
        let folders: Vec<String> = ftp
            .list(&root)?
            .into_iter()
            .filter(|(_, dir)| *dir)
            .map(|(entry, _)| entry)
            .collect();
        let existing = folders
            .iter()
            .find(|entry| **entry == name)
            .or_else(|| {
                folders
                    .iter()
                    .find(|entry| entry.eq_ignore_ascii_case(&name))
            })
            .cloned();
        Ok(FtpSink {
            ftp,
            root,
            name,
            existing,
        })
    }

    fn dir(&self) -> String {
        format!(
            "{}/{}",
            self.root,
            self.existing.as_ref().unwrap_or(&self.name)
        )
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.dir())
    }

    /// Every file below `dir` as paths relative to it, and every folder (deepest first).
    fn walk(
        &mut self,
        dir: &str,
        prefix: &str,
        files: &mut Vec<String>,
        dirs: &mut Vec<String>,
    ) -> Result<(), FtpError> {
        for (name, is_dir) in self.ftp.list(dir)? {
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_dir {
                self.walk(&format!("{dir}/{name}"), &rel, files, dirs)?;
                dirs.push(rel);
            } else {
                files.push(rel);
            }
        }
        Ok(())
    }
}

fn to_io(err: FtpError) -> io::Error {
    io::Error::other(err.to_string())
}

impl ModSink for FtpSink {
    fn read(&mut self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        let path = self.path(rel);
        self.ftp.get(&path).map_err(to_io)
    }

    fn entries(&mut self) -> io::Result<usize> {
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        let dir = self.dir();
        self.walk(&dir, "", &mut files, &mut dirs).map_err(to_io)?;
        Ok(files.iter().filter(|rel| *rel != RECORD).count())
    }

    fn put(&mut self, rel: &str, data: &[u8]) -> io::Result<()> {
        let target = self.path(rel);
        if let Some((parent, _)) = target.rsplit_once('/') {
            self.ftp.mkdir_all(parent).map_err(to_io)?;
        }
        let part = format!("{target}{PART}");
        self.ftp.put(&part, data).map_err(to_io)?;
        // a new file is renamed into place; ftpd's rename does not replace an existing one, so
        // only then the old file goes first (a short window without it)
        match self.ftp.rename(&part, &target) {
            Ok(()) => Ok(()),
            Err(FtpError::Refused(_)) => {
                self.ftp.delete(&target).map_err(to_io)?;
                self.ftp.rename(&part, &target).map_err(to_io)
            }
            Err(err) => Err(to_io(err)),
        }
    }

    fn delete(&mut self, rel: &str) -> io::Result<()> {
        let path = self.path(rel);
        self.ftp.delete(&path).map_err(to_io)
    }

    /// By the size alone: reading every file back over the network takes as long as sending it.
    fn found(&mut self, written: &[&RecordFile]) -> io::Result<Found> {
        let Some(path) = written.first().map(|file| self.path(&file.path)) else {
            return Ok(Found::Nothing);
        };
        Ok(match self.ftp.size(&path).map_err(to_io)? {
            FileSize::Is(size) => Found::by_size(size, written),
            FileSize::NoFile => Found::Nothing,
            FileSize::NotSaid => Found::Ours,
        })
    }

    fn remove_empty_dirs(&mut self) -> io::Result<()> {
        let dir = self.dir();
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        self.walk(&dir, "", &mut files, &mut dirs).map_err(to_io)?;
        for sub in dirs {
            let prefix = format!("{sub}/");
            if !files.iter().any(|file| file.starts_with(&prefix)) {
                let path = format!("{dir}/{sub}");
                self.ftp.rmdir(&path).map_err(to_io)?;
            }
        }
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        let dir = self.dir();
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        self.walk(&dir, "", &mut files, &mut dirs).map_err(to_io)?;
        for file in files {
            self.ftp.delete(&format!("{dir}/{file}")).map_err(to_io)?;
        }
        for sub in dirs {
            self.ftp.rmdir(&format!("{dir}/{sub}")).map_err(to_io)?;
        }
        // the folder itself may not exist yet; nothing to remove then
        let _ = self.ftp.rmdir(&dir);
        self.existing = None;
        Ok(())
    }

    fn describe(&self) -> String {
        format!("{} on the 3DS at {}", self.root, self.ftp.addr())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliver::Progress;
    use crate::deliver::mirror::{MirrorError, mirror};
    use crate::deliver::record::{ModRecord, RECORD, RecordState};
    use crate::deliver::testing::FakeFtpd;
    use citrus_core::output::Cancel;
    use std::fs;
    use std::time::Instant;

    const ID: u64 = 0x0004_0000_00AB_C000;
    const T: Duration = Duration::from_secs(5);

    fn who() -> ModRecord {
        ModRecord {
            version: 1,
            project: "/p".into(),
            title: "Game v1.0.0".into(),
            title_id: "0004000000ABC000".into(),
            state: RecordState::Complete,
            files: Vec::new(),
        }
    }

    fn stage(dir: &std::path::Path, rel: &str, data: &[u8]) {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn run(
        server: &FakeFtpd,
        staged: &std::path::Path,
    ) -> Result<crate::deliver::mirror::MirrorSummary, MirrorError> {
        let ftp = Ftp::connect(&server.addr, T).unwrap();
        let mut sink = FtpSink::new(ftp, "/luma/titles", ID).unwrap();
        mirror(
            staged,
            &mut sink,
            &who(),
            false,
            &Progress::default(),
            &Cancel::default(),
        )
    }

    #[test]
    fn ftp_put_get_rename_delete() {
        let server = FakeFtpd::start();
        let mut ftp = Ftp::connect(&server.addr, T).unwrap();
        ftp.mkdir_all("/luma/titles/X/romfs").unwrap();
        ftp.put("/luma/titles/X/romfs/a.txt", b"hello").unwrap();
        assert_eq!(
            ftp.get("/luma/titles/X/romfs/a.txt").unwrap().as_deref(),
            Some(&b"hello"[..])
        );
        ftp.rename("/luma/titles/X/romfs/a.txt", "/luma/titles/X/romfs/b.txt")
            .unwrap();
        assert!(
            server
                .root
                .path()
                .join("luma/titles/X/romfs/b.txt")
                .is_file()
        );
        ftp.delete("/luma/titles/X/romfs/b.txt").unwrap();
        assert_eq!(ftp.get("/luma/titles/X/romfs/b.txt").unwrap(), None);
        assert_eq!(
            ftp.list("/luma/titles/X").unwrap(),
            vec![("romfs".to_string(), true)]
        );
        ftp.quit().unwrap();
    }

    #[test]
    fn mirror_over_ftp_then_again() {
        let server = FakeFtpd::start();
        let staged = tempfile::tempdir().unwrap();
        stage(staged.path(), "romfs/a.txt", b"abc");
        stage(staged.path(), "code.bin", b"code");
        let first = run(&server, staged.path()).unwrap();
        assert_eq!(first.uploaded, 2);
        let title = server.root.path().join("luma/titles/0004000000ABC000");
        assert_eq!(fs::read(title.join("romfs/a.txt")).unwrap(), b"abc");
        stage(staged.path(), "romfs/a.txt", b"xyz");
        let second = run(&server, staged.path()).unwrap();
        assert_eq!((second.uploaded, second.kept), (1, 1));
        assert_eq!(fs::read(title.join("romfs/a.txt")).unwrap(), b"xyz");
    }

    #[test]
    fn unicode_and_spaces_survive() {
        let server = FakeFtpd::start();
        let staged = tempfile::tempdir().unwrap();
        stage(staged.path(), "romfs/Dir/ä b.txt", b"umlaut");
        run(&server, staged.path()).unwrap();
        let file = server
            .root
            .path()
            .join("luma/titles/0004000000ABC000/romfs/Dir/ä b.txt");
        assert_eq!(fs::read(file).unwrap(), b"umlaut");
    }

    #[test]
    fn unreachable_console_fails_fast() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let err = Ftp::connect(&format!("127.0.0.1:{port}"), Duration::from_secs(2))
            .err()
            .unwrap();
        // Windows retries a refused connect until the timeout, so it ends as a timeout there
        assert!(
            matches!(err, FtpError::Unreachable(_) | FtpError::Timeout(_)),
            "{err}"
        );
        assert!(err.to_string().contains("is ftpd running"), "{err}");
    }

    #[test]
    fn silent_server_times_out() {
        let server = FakeFtpd::silent();
        let started = Instant::now();
        let err = Ftp::connect(&server.addr, Duration::from_secs(1))
            .err()
            .unwrap();
        assert!(matches!(err, FtpError::Timeout(_)), "{err}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn dropped_connection_leaves_incomplete_record() {
        let server = FakeFtpd::drop_after(2);
        let staged = tempfile::tempdir().unwrap();
        stage(staged.path(), "romfs/a.txt", b"abc");
        stage(staged.path(), "romfs/b.txt", b"bbb");
        let err = run(&server, staged.path()).unwrap_err();
        assert!(matches!(err, MirrorError::Io(_)), "{err}");
        let title = server.root.path().join("luma/titles/0004000000ABC000");
        let record = ModRecord::parse(&fs::read_to_string(title.join(RECORD)).unwrap()).unwrap();
        assert_eq!(record.state, RecordState::Incomplete);
        for rel in ["romfs/a.txt", "romfs/b.txt"] {
            let path = title.join(rel);
            assert!(
                !path.exists()
                    || fs::read(&path).unwrap() == fs::read(staged.path().join(rel)).unwrap()
            );
        }
    }

    #[test]
    fn test_connection_reports_success() {
        let server = FakeFtpd::start();
        let text = test_connection(&server.addr, T).unwrap();
        assert!(text.starts_with("connected to 127.0.0.1:"), "{text}");
    }

    #[test]
    fn cancel_stops_a_large_upload() {
        let server = FakeFtpd::start();
        let mut ftp = Ftp::connect(&server.addr, T).unwrap();
        let cancel = Cancel::default();
        cancel.cancel();
        let mut data = std::io::Cursor::new(vec![1u8; 8 * 1024 * 1024]);
        let result = ftp.put_from("/big.cia", &mut data, &Progress::default(), &cancel);
        assert!(matches!(result, Err(FtpError::Cancelled)), "{result:?}");
        assert!(data.position() < 8 * 1024 * 1024);
    }

    #[test]
    fn a_new_file_is_renamed_into_place_without_a_delete() {
        let server = FakeFtpd::start();
        let ftp = Ftp::connect(&server.addr, T).unwrap();
        let mut sink = FtpSink::new(ftp, "/luma/titles", 0x0004000000ABC000).unwrap();
        sink.put("romfs/a.txt", b"new").unwrap();
        let commands = server.commands();
        assert!(
            !commands.iter().any(|c| c.starts_with("DELE")),
            "{commands:?}"
        );
        // an existing file is still replaced (ftpd's rename does not overwrite)
        sink.put("romfs/a.txt", b"newer").unwrap();
        let file = server
            .root
            .path()
            .join("luma/titles/0004000000ABC000/romfs/a.txt");
        assert_eq!(fs::read(file).unwrap(), b"newer");
    }

    #[test]
    fn a_broken_listing_is_an_error_not_an_empty_folder() {
        let server = FakeFtpd::drop_on_list();
        let ftp = Ftp::connect(&server.addr, T).unwrap();
        assert!(FtpSink::new(ftp, "/luma/titles", 0x0004000000ABC000).is_err());
    }

    #[test]
    fn line_breaks_never_reach_the_server() {
        let server = FakeFtpd::start();
        fs::write(server.root.path().join("keep.txt"), b"keep").unwrap();
        let mut ftp = Ftp::connect(&server.addr, T).unwrap();
        assert!(ftp.put("/a\r\nDELE /keep.txt", b"x").is_err());
        assert!(server.root.path().join("keep.txt").exists());
        assert!(!server.commands().iter().any(|c| c.starts_with("DELE")));
    }
}
