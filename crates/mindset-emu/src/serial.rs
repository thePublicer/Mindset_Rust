//! Host end of the RS-232 module: a non-blocking TCP server on 127.0.0.1,
//! like the MiSTer simulator's `--rs232-tcp`. One client at a time; while
//! it is connected the Mindset sees CTS and DSR asserted.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

use mindset::rs232::Rs232;

pub struct TcpBridge {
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
            listener,
            client: None,
            eof: false,
            log,
        })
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
