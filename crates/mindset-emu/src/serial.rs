//! Host end of the RS-232 module: a non-blocking TCP server on 127.0.0.1,
//! like the MiSTer simulator's `--rs232-tcp`. One client at a time; while
//! it is connected the Mindset sees CTS and DSR asserted.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

use mindset::rs232::{Link, Rs232};

use crate::Args;

/// What `--rs232` plugs into the module, and the TCP port if it needs one.
fn link(spec: &str) -> Result<(Link, Option<u16>), String> {
    let bad = || format!("--rs232 {spec}: expected none, loopback or tcp:<port>");
    Ok(match spec {
        "none" => (Link::None, None),
        "loopback" => (Link::Loopback, None),
        t => {
            let port = t.strip_prefix("tcp:").ok_or_else(bad)?;
            let port = port.parse().ok().filter(|p| *p != 0).ok_or_else(bad)?;
            (Link::Host, Some(port))
        }
    })
}

/// The TCP port the options ask for.
pub fn port(a: &Args) -> Option<u16> {
    a.rs232.as_deref().and_then(|l| link(l).ok()?.1)
}

/// Plug the cable the options ask for into a fitted module.
pub fn plug(u: &mut Rs232, a: &Args) -> Result<(), String> {
    let Some(l) = &a.rs232 else {
        return Ok(());
    };
    u.link = link(l)?.0;
    u.set_host_baud(a.rs232_baud);
    u.host_in.clear();
    u.host_out.clear();
    // `TcpBridge::pump` connects it again if a client is there.
    u.connected = false;
    u.update_msr();
    Ok(())
}

pub struct TcpBridge {
    port: u16,
    listener: TcpListener,
    client: Option<TcpStream>,
    /// The client shut down its sending side (it may still receive).
    eof: bool,
    log: bool,
}

impl TcpBridge {
    pub fn open(port: u16, log: bool) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(TcpBridge {
            port,
            listener,
            client: None,
            eof: false,
            log,
        })
    }

    /// Open, move or close the server to suit the options. On an error (the
    /// port is taken) the old one stays.
    pub fn update(bridge: &mut Option<Self>, a: &Args) -> Result<(), String> {
        let want = port(a);
        if bridge.as_ref().map(|b| b.port) == want {
            return Ok(());
        }
        *bridge = match want {
            Some(p) => {
                let b = Self::open(p, a.rs232_log)
                    .map_err(|e| format!("RS-232: TCP port {p} can't be used: {e}"))?;
                eprintln!(
                    "RS-232: listening on 127.0.0.1:{p} ({} baud 8N1)",
                    a.rs232_baud
                );
                Some(b)
            }
            None => None,
        };
        Ok(())
    }

    /// Exchange bytes with the client; call once per frame.
    pub fn pump(&mut self, u: &mut Rs232) {
        if self.client.is_none() {
            if let Ok((s, addr)) = self.listener.accept() {
                let _ = s.set_nonblocking(true);
                let _ = s.set_nodelay(true);
                eprintln!("RS-232: client {addr} connected");
                self.client = Some(s);
                self.eof = false;
            }
        }
        let mut drop_client = false;
        if let Some(s) = &mut self.client {
            // Host -> Mindset, without letting the queue grow unbounded.
            let mut buf = [0u8; 256];
            while !self.eof && u.host_in.len() < 4096 {
                match s.read(&mut buf) {
                    Ok(0) => {
                        self.eof = true;
                        break;
                    }
                    Ok(n) => {
                        if self.log {
                            eprintln!("RS-232 <- {:02X?}", &buf[..n]);
                        }
                        u.host_in.extend(&buf[..n]);
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => {
                        drop_client = true;
                        break;
                    }
                }
            }
            if !u.host_out.is_empty() {
                if self.log {
                    eprintln!("RS-232 -> {:02X?}", u.host_out);
                }
                if s.write_all(&u.host_out).is_err() {
                    drop_client = true;
                }
            }
        }
        u.host_out.clear();
        if drop_client {
            eprintln!("RS-232: client disconnected");
            self.client = None;
        }
        let connected = self.client.is_some();
        if connected != u.connected {
            u.connected = connected;
            u.update_msr();
        }
    }
}
