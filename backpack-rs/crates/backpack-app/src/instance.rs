//! Import by dropping files on the app's icon.
//!
//! Windows starts a program with the dropped paths as arguments when files
//! are dropped on its executable, a shortcut or a pinned taskbar button
//! (where the Windows version supports it). If the app is already running,
//! that second process hands the paths to the running window over a
//! loopback socket and exits, so they land in the open app's Importer
//! instead of a second window. The running app only *offers* the files —
//! nothing is copied until Import is pressed.
//!
//! Moseng's Hassan uses the same door to say a cache finished (`{"notice":
//! "…"}`): the app shows the line and reads the open project again; and that
//! it saw a new release (`{"updates": …}`): the Updates dialog opens. So a
//! local client can't do more than fill the Importer, show a notice or open
//! that dialog.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// Loopback port of the running app (next to the Houdini bridge's 29700).
pub const PORT: u16 = 29711;
const BANNER: &[u8] = b"MOSENG-BACKPACK 1\n";
const ACK: &[u8] = b"OK\n";
/// Largest hand-off accepted (a few thousand paths).
const MAX_BYTES: u64 = 4 << 20;
/// Longest notice shown.
const MAX_NOTICE: usize = 200;

/// What arrived from another process.
#[derive(Debug, PartialEq)]
pub enum Message {
    /// Files dropped on the app's icon.
    Paths(Vec<PathBuf>),
    /// Something finished elsewhere (a Houdini cook).
    Notice(String),
    /// Moseng's Hassan saw a new release: show the Updates dialog.
    Updates,
}

fn addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// Hand `paths` to a running instance; `true` once it confirmed them.
/// Anything else on the port (no banner) is left alone.
pub fn forward(port: u16, paths: &[PathBuf]) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&addr(port), Duration::from_millis(400)) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut banner = vec![0u8; BANNER.len()];
    if stream.read_exact(&mut banner).is_err() || banner != BANNER {
        return false;
    }
    // The running window may come to the front (the user just dropped files).
    crate::platform::allow_foreground();
    let list: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let Ok(json) = serde_json::to_vec(&list) else { return false };
    if stream.write_all(&json).is_err() || stream.shutdown(Shutdown::Write).is_err() {
        return false;
    }
    let mut ack = vec![0u8; ACK.len()];
    stream.read_exact(&mut ack).is_ok() && ack == ACK
}

/// Accept hand-offs on `port`; `None` if another instance (or program)
/// already listens there.
pub fn listen(port: u16, ctx: egui::Context) -> Option<Receiver<Message>> {
    let listener = TcpListener::bind(addr(port)).ok()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            // One thread per client, so a stuck one can't block the next.
            std::thread::spawn(move || {
                if let Some(message) = serve(stream)
                    && tx.send(message).is_ok()
                {
                    ctx.request_repaint();
                }
            });
        }
    });
    Some(rx)
}

fn serve(mut stream: TcpStream) -> Option<Message> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    stream.write_all(BANNER).ok()?;
    let mut buf = Vec::new();
    (&mut stream).take(MAX_BYTES).read_to_end(&mut buf).ok()?;
    let message = match serde_json::from_slice(&buf).ok()? {
        serde_json::Value::Object(o) if o.get("updates").is_some() => Message::Updates,
        serde_json::Value::Object(o) => {
            let text = o.get("notice")?.as_str()?.trim();
            if text.is_empty() {
                return None;
            }
            Message::Notice(text.chars().take(MAX_NOTICE).collect())
        }
        list => {
            let list: Vec<String> = serde_json::from_value(list).ok()?;
            Message::Paths(list.into_iter().map(PathBuf::from).collect())
        }
    };
    stream.write_all(ACK).ok()?;
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn free_port() -> u16 {
        TcpListener::bind(addr(0)).unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn a_second_launch_hands_its_paths_to_the_running_app() {
        let port = free_port();
        let rx = listen(port, egui::Context::default()).expect("port is free");
        assert!(listen(port, egui::Context::default()).is_none(), "only one instance listens");
        let paths = vec![PathBuf::from(r"C:\drops\rock_albedo.png"), PathBuf::from(r"D:\한글 폴더\노말.exr")];
        assert!(forward(port, &paths));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Message::Paths(paths));
    }

    /// What Moseng's Hassan does (`hassan_hou/backpack.py`).
    fn send_notice(port: u16, body: &[u8]) -> bool {
        let mut stream = TcpStream::connect(addr(port)).unwrap();
        let mut banner = vec![0u8; BANNER.len()];
        stream.read_exact(&mut banner).unwrap();
        stream.write_all(body).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut ack = Vec::new();
        let _ = stream.read_to_end(&mut ack);
        ack == ACK
    }

    #[test]
    fn houdini_can_leave_a_notice() {
        let port = free_port();
        let rx = listen(port, egui::Context::default()).expect("port is free");
        assert!(send_notice(port, br#"{"notice": "  Hassan Cache (TOPs): simc v3: cooked "}"#));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Message::Notice("Hassan Cache (TOPs): simc v3: cooked".into())
        );
        let long = format!(r#"{{"notice": "{}"}}"#, "x".repeat(1000));
        assert!(send_notice(port, long.as_bytes()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Message::Notice("x".repeat(MAX_NOTICE)));
        // Hassan saw a release: the Updates dialog opens (nothing installs by itself).
        assert!(send_notice(port, br#"{"updates": "hassan"}"#));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Message::Updates);
        // Anything else is refused.
        assert!(!send_notice(port, br#"{"open": "C:/evil.exe"}"#));
        assert!(!send_notice(port, b"42"));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn nothing_listening_or_a_stranger_means_no_hand_off() {
        let port = free_port();
        assert!(!forward(port, &[PathBuf::from("a.png")]));
        // Some other program on the port: no banner, so nothing is sent.
        let stranger = TcpListener::bind(addr(port)).unwrap();
        let t = std::thread::spawn(move || {
            let (mut s, _) = stranger.accept().unwrap();
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
        });
        assert!(!forward(port, &[PathBuf::from("a.png")]));
        t.join().unwrap();
    }
}
