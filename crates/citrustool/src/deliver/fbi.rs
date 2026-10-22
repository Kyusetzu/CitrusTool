//! Installing a CIA with FBI's "Remote Install → Receive URLs over the network": CitrusTool sends
//! FBI the CIA's address, serves the file over HTTP until FBI has fetched it, and waits for FBI's
//! one-byte answer that the install is done.

use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::time::{Duration, Instant};

use citrus_core::output::Cancel;

use super::Progress;

/// The port FBI's network install listens on.
pub const FBI_PORT: u16 = 5000;

/// How often a wait looks at the cancel flag.
const POLL: Duration = Duration::from_millis(50);

#[derive(Debug, thiserror::Error)]
pub enum FbiError {
    #[error("{0}")]
    Unreachable(String),
    #[error("{0}")]
    NoDownload(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Io(String),
    #[error("FBI's network install takes files up to 4 GiB; this CIA is larger")]
    TooLarge,
}

/// `name` with everything but unreserved URL characters percent-encoded.
fn encode(name: &str) -> String {
    name.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// `console` ("host" or "host:port") as a socket address, FBI's port by default.
fn console_addr(console: &str) -> Result<SocketAddr, FbiError> {
    let with_port = if console.contains(':') {
        console.to_string()
    } else {
        format!("{console}:{FBI_PORT}")
    };
    with_port
        .to_socket_addrs()
        .ok()
        .and_then(|mut addrs| addrs.next())
        .ok_or_else(|| FbiError::Unreachable(format!("cannot resolve the 3DS address {console}")))
}

/// Sends `cia` to FBI on `console` and waits until FBI reports the install finished. `timeout`
/// bounds connecting and the wait for FBI to start downloading; the install itself may take as
/// long as it needs (the user confirms it on the console).
pub fn fbi_install(
    cia: &Path,
    console: &str,
    timeout: Duration,
    progress: &Progress,
    cancel: &Cancel,
) -> Result<(), FbiError> {
    let io_err = |err: io::Error| FbiError::Io(err.to_string());
    let size = std::fs::metadata(cia).map_err(io_err)?.len();
    if size > u64::from(u32::MAX) {
        return Err(FbiError::TooLarge);
    }
    let name = cia
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "title.cia".to_string());
    let target = console_addr(console)?;

    // the address the console can reach this PC at: the one used to talk to it
    let local_ip = UdpSocket::bind(("0.0.0.0", 0))
        .and_then(|socket| socket.connect(target).map(|()| socket))
        .and_then(|socket| socket.local_addr())
        .map_err(io_err)?
        .ip();
    let server = TcpListener::bind(("0.0.0.0", 0)).map_err(io_err)?;
    server.set_nonblocking(true).map_err(io_err)?;
    let port = server.local_addr().map_err(io_err)?.port();
    let path = format!("/{}", encode(&name));
    let url = format!("{local_ip}:{port}{path}\n");

    let mut control = TcpStream::connect_timeout(&target, timeout).map_err(|err| {
        FbiError::Unreachable(format!(
            "cannot reach FBI on the 3DS at {target}: is FBI open in Remote Install > Receive URLs over the network? ({err})"
        ))
    })?;
    control.set_write_timeout(Some(timeout)).map_err(io_err)?;
    let mut message = (url.len() as u32).to_be_bytes().to_vec();
    message.extend_from_slice(url.as_bytes());
    control.write_all(&message).map_err(io_err)?;
    control.set_read_timeout(Some(POLL)).map_err(io_err)?;

    let started = Instant::now();
    let mut served = false;
    loop {
        if cancel.is_cancelled() {
            return Err(FbiError::Cancelled);
        }
        match server.accept() {
            Ok((stream, _)) => {
                if serve(stream, &path, cia, size, progress)? {
                    served = true;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
            Err(err) => return Err(io_err(err)),
        }
        let mut ack = [0u8; 1];
        match control.read(&mut ack) {
            // the answer byte, or FBI closing the connection: either way it is done
            Ok(_) if served => return Ok(()),
            Ok(_) => {
                return Err(FbiError::Io(
                    "FBI closed the connection before downloading the CIA".to_string(),
                ));
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(err) => return Err(io_err(err)),
        }
        if !served && started.elapsed() > timeout {
            return Err(FbiError::NoDownload(format!(
                "the 3DS did not download the CIA within {} s: is a firewall blocking port {port} on this PC?",
                timeout.as_secs()
            )));
        }
    }
}

/// Answers one HTTP request; whether it was the CIA's download.
fn serve(
    mut stream: TcpStream,
    path: &str,
    cia: &Path,
    size: u64,
    progress: &Progress,
) -> Result<bool, FbiError> {
    let io_err = |err: io::Error| FbiError::Io(err.to_string());
    stream.set_nonblocking(false).map_err(io_err)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(io_err)?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 16 * 1024 {
        if stream.read(&mut byte).map_err(io_err)? == 0 {
            break;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, requested) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    if method != "GET" || requested != path {
        stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .map_err(io_err)?;
        return Ok(false);
    }
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
    )
    .map_err(io_err)?;
    let mut file = File::open(cia).map_err(io_err)?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut sent = 0u64;
    loop {
        let read = file.read(&mut buffer).map_err(io_err)?;
        if read == 0 {
            break;
        }
        stream.write_all(&buffer[..read]).map_err(io_err)?;
        sent += read as u64;
        progress.set(0, 1, sent);
    }
    stream.flush().map_err(io_err)?;
    progress.set(1, 1, sent);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deliver::testing::FakeFbi;
    use std::path::PathBuf;
    use std::time::Instant;

    fn cia(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, (0..3072u32).map(|i| i as u8).collect::<Vec<u8>>()).unwrap();
        path
    }

    #[test]
    fn fbi_receives_the_cia() {
        let dir = tempfile::tempdir().unwrap();
        let file = cia(dir.path(), "game.cia");
        let (fake, received) = FakeFbi::start();
        fbi_install(
            &file,
            &fake.addr,
            Duration::from_secs(5),
            &Progress::default(),
            &Cancel::default(),
        )
        .unwrap();
        let (url, bytes) = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(url.ends_with("/game.cia"), "{url}");
        assert_eq!(bytes, std::fs::read(&file).unwrap());
    }

    #[test]
    fn names_with_spaces_are_encoded() {
        let dir = tempfile::tempdir().unwrap();
        let file = cia(dir.path(), "my game.cia");
        let (fake, received) = FakeFbi::start();
        fbi_install(
            &file,
            &fake.addr,
            Duration::from_secs(5),
            &Progress::default(),
            &Cancel::default(),
        )
        .unwrap();
        let (url, bytes) = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(url.contains("my%20game.cia"), "{url}");
        assert_eq!(bytes.len(), 3072);
    }

    #[test]
    fn fbi_not_listening() {
        let dir = tempfile::tempdir().unwrap();
        let file = cia(dir.path(), "game.cia");
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let err = fbi_install(
            &file,
            &format!("127.0.0.1:{port}"),
            Duration::from_secs(2),
            &Progress::default(),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(matches!(err, FbiError::Unreachable(_)), "{err}");
        assert!(err.to_string().contains("Remote Install"), "{err}");
    }

    #[test]
    fn no_download_names_the_firewall() {
        let dir = tempfile::tempdir().unwrap();
        let file = cia(dir.path(), "game.cia");
        let fake = FakeFbi::never_downloads();
        let err = fbi_install(
            &file,
            &fake.addr,
            Duration::from_secs(1),
            &Progress::default(),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(matches!(err, FbiError::NoDownload(_)), "{err}");
        assert!(err.to_string().contains("firewall"), "{err}");
    }

    #[test]
    fn cancel_stops_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let file = cia(dir.path(), "game.cia");
        let fake = FakeFbi::never_downloads();
        let cancel = Cancel::default();
        let later = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            later.cancel();
        });
        let started = Instant::now();
        let err = fbi_install(
            &file,
            &fake.addr,
            Duration::from_secs(30),
            &Progress::default(),
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(err, FbiError::Cancelled), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
