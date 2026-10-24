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

/// The port the PC serves the CIA on, so a firewall rule can name it; any free port when it is
/// taken.
pub const SERVE_PORT: u16 = 8080;

/// `console` ("host", "host:port", an IPv6 address, or "[v6]:port") as a socket address, FBI's
/// port by default.
fn console_addr(console: &str) -> Result<SocketAddr, FbiError> {
    let console = console.trim();
    if let Ok(addr) = console.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = console.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        return Ok(SocketAddr::new(ip, FBI_PORT));
    }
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

/// The listener the CIA is served from: on `ip`, at [`SERVE_PORT`] when it is free.
fn serve_listener(ip: std::net::IpAddr) -> io::Result<TcpListener> {
    TcpListener::bind((ip, SERVE_PORT)).or_else(|_| TcpListener::bind((ip, 0)))
}

/// The address FBI downloads from: `ip:port/path`, an IPv6 address in brackets.
fn url_for(ip: std::net::IpAddr, port: u16, path: &str) -> String {
    format!("{}{path}", SocketAddr::new(ip, port))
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
    // only on the address the console uses, and only the console is answered (the CIA's ticket
    // may be personal)
    let server = serve_listener(local_ip).map_err(io_err)?;
    server.set_nonblocking(true).map_err(io_err)?;
    let port = server.local_addr().map_err(io_err)?.port();
    let path = format!("/{}", encode(&name));
    let url = format!("{}\n", url_for(local_ip, port, &path));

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
            Ok((stream, peer)) if peer.ip() == target.ip() => {
                if serve(stream, &path, cia, size, progress, timeout, cancel)? {
                    served = true;
                }
            }
            Ok(_) => {}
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

/// How long a write to the console may block before the send looks at the cancel flag again.
const WRITE_SLICE: Duration = Duration::from_millis(250);

/// Answers one HTTP request; whether it was the CIA's download. A request that is not the
/// download, or that does not arrive within `timeout`, is dropped without failing the install;
/// a download stops when the console takes nothing for `timeout`, or on `cancel`.
fn serve(
    mut stream: TcpStream,
    path: &str,
    cia: &Path,
    size: u64,
    progress: &Progress,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<bool, FbiError> {
    let io_err = |err: io::Error| FbiError::Io(err.to_string());
    let Some(head) = read_head(&mut stream, timeout, cancel) else {
        return Ok(false);
    };
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, requested) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    if method != "GET" || requested != path {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return Ok(false);
    }
    stream
        .set_write_timeout(Some(WRITE_SLICE))
        .map_err(io_err)?;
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
        write_within(&mut stream, &buffer[..read], timeout, cancel)?;
        sent += read as u64;
        progress.set(0, 1, sent);
    }
    stream.flush().map_err(io_err)?;
    progress.set(1, 1, sent);
    Ok(true)
}

/// The request head on `stream`, read within `timeout`; none for a client that sends no
/// complete head in time, closes, or fails.
fn read_head(stream: &mut TcpStream, timeout: Duration, cancel: &Cancel) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(POLL)).ok()?;
    let deadline = Instant::now() + timeout;
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        if head.len() > 16 * 1024 || Instant::now() > deadline || cancel.is_cancelled() {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => head.extend_from_slice(&chunk[..n]),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return None,
        }
    }
    Some(String::from_utf8_lossy(&head).into_owned())
}

/// Writes all of `data`, looking at `cancel` between slices; fails when the console takes
/// nothing for `timeout`.
fn write_within(
    stream: &mut TcpStream,
    mut data: &[u8],
    timeout: Duration,
    cancel: &Cancel,
) -> Result<(), FbiError> {
    let mut last = Instant::now();
    while !data.is_empty() {
        if cancel.is_cancelled() {
            return Err(FbiError::Cancelled);
        }
        match stream.write(data) {
            Ok(0) => return Err(FbiError::Io("the 3DS closed the download".to_string())),
            Ok(n) => {
                data = &data[n..];
                last = Instant::now();
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if last.elapsed() > timeout {
                    return Err(FbiError::Io(format!(
                        "the 3DS stopped downloading for {} s: is it still on the network?",
                        timeout.as_secs()
                    )));
                }
            }
            Err(err) => return Err(FbiError::Io(err.to_string())),
        }
    }
    Ok(())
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

    #[test]
    fn a_stray_connection_does_not_abort_the_install() {
        let dir = tempfile::tempdir().unwrap();
        let file = cia(dir.path(), "game.cia");
        let (fake, received) = FakeFbi::after_a_stray_connection();
        fbi_install(
            &file,
            &fake.addr,
            Duration::from_secs(5),
            &Progress::default(),
            &Cancel::default(),
        )
        .unwrap();
        let (_, bytes) = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(bytes, std::fs::read(&file).unwrap());
    }

    #[test]
    fn cancel_reaches_a_stalled_download() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.cia");
        std::fs::write(&file, vec![7u8; 64 * 1024 * 1024]).unwrap();
        let fake = FakeFbi::stalls_download();
        let cancel = Cancel::default();
        let later = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            later.cancel();
        });
        let started = Instant::now();
        let result = fbi_install(
            &file,
            &fake.addr,
            Duration::from_secs(20),
            &Progress::default(),
            &cancel,
        );
        assert!(matches!(result, Err(FbiError::Cancelled)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn the_file_server_prefers_its_fixed_port() {
        let ip: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        // whoever holds the port, the server falls back to any free one
        let holder = TcpListener::bind((ip, SERVE_PORT));
        let server = serve_listener(ip).unwrap();
        let port = server.local_addr().unwrap().port();
        if holder.is_ok() {
            assert_ne!(port, SERVE_PORT);
            drop(holder);
            drop(server);
            let again = serve_listener(ip).unwrap();
            assert_eq!(again.local_addr().unwrap().port(), SERVE_PORT);
        }
    }

    #[test]
    fn ipv6_consoles_and_urls() {
        assert_eq!(console_addr("::1").unwrap(), "[::1]:5000".parse().unwrap());
        assert_eq!(
            console_addr("[::1]:6000").unwrap(),
            "[::1]:6000".parse().unwrap()
        );
        assert_eq!(
            console_addr("127.0.0.1").unwrap(),
            "127.0.0.1:5000".parse().unwrap()
        );
        assert_eq!(
            url_for("::1".parse().unwrap(), 8080, "/a.cia"),
            "[::1]:8080/a.cia"
        );
        assert_eq!(
            url_for("10.0.0.2".parse().unwrap(), 8080, "/a.cia"),
            "10.0.0.2:8080/a.cia"
        );
    }
}
