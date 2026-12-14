//! Transports to `dal_obc_fsw` and the worker thread that owns them.
//!
//! * `Console`: one connection per request to the flight console socket, line
//!   `json <cmd>`, reply is one JSON object whose `payload_hex` is the TM payload.
//! * `Rs422`: binary `A5…CRC16` frames, either over the flight software's
//!   optional frame socket (`DAL_OBC_RS422_SOCKET`) or a serial device.
//!
//! The UI never touches a transport: it queues `Job`s and drains `Done`s.

use crate::json::Json;
use crate::proto::{self, Cmd, Decoder, Fed};
use std::collections::VecDeque;
#[cfg(unix)]
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::{fs::OpenOptionsExt, net::UnixStream};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DEFAULT_CONSOLE: &str = "/run/dal/dal_obc_fsw/console.sock";
#[cfg(unix)]
pub const DEFAULT_RS422: &str = "/run/dal/dal_obc_fsw/rs422.sock";

#[cfg(windows)]
pub const DEFAULT_RS422: &str = "COM1";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Sim,
    Console,
    Rs422,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Sim, Mode::Console, Mode::Rs422];
    pub fn label(self) -> &'static str {
        match self {
            Mode::Sim => "SIM",
            Mode::Console => "CONSOLE",
            Mode::Rs422 => "RS-422",
        }
    }
}

/// What a transport hands back for one command.
#[derive(Debug, Clone)]
pub struct Reply {
    pub ack: u8,
    pub code: u8,
    pub payload: Vec<u8>,
    /// Console `text` field (empty over RS-422).
    pub text: String,
    /// Console reported `ok`; over RS-422 true unless the frame is an error frame.
    pub ok: bool,
    pub tx: String,
    pub rx: String,
    pub ms: u64,
}

impl Reply {
    pub fn is_err(&self) -> bool {
        self.ack == proto::ERR_MARK
    }
}

pub trait Transport: Send {
    fn exec(&mut self, cmd: &Cmd) -> Result<Reply, String>;

}

// ── Console ───────────────────────────────────────────────────────────────────

pub struct Console {
    pub path: String,
}

impl Console {
    #[cfg(not(unix))]
    fn request(&self, _line: &str, _timeout: Duration) -> Result<String, String> {
        Err(format!(
            "Console socket {} requires Linux; use --rs422 COM3 on Windows",
            self.path
        ))
    }

    #[cfg(unix)]
    fn request(&self, line: &str, timeout: Duration) -> Result<String, String> {
        let mut s =
            UnixStream::connect(&self.path).map_err(|e| format!("connect {}: {e}", self.path))?;
        s.set_read_timeout(Some(timeout)).ok();
        s.set_write_timeout(Some(Duration::from_secs(5))).ok();
        s.write_all(format!("{line}\n").as_bytes())
            .map_err(|e| format!("write: {e}"))?;
        let mut out = Vec::new();
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 8192];
        loop {
            match s.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Err(format!("no reply within {} s", timeout.as_secs()));
                }
                Err(e) => return Err(format!("read: {e}")),
            }
            if Instant::now() > deadline {
                return Err("reply timeout".into());
            }
        }
        String::from_utf8(out).map_err(|e| format!("reply is not UTF-8: {e}"))
    }
}

impl Transport for Console {
    fn exec(&mut self, cmd: &Cmd) -> Result<Reply, String> {
        let t0 = Instant::now();
        let line = format!("json {}", cmd.text);
        let raw = self.request(&line, cmd.timeout)?;
        let j = Json::parse(raw.trim()).map_err(|e| {
            format!(
                "bad JSON ({e}): {}",
                raw.chars().take(80).collect::<String>()
            )
        })?;
        if j.get("ok").is_null() {
            return Err(j
                .get("error")
                .str()
                .unwrap_or("unexpected reply")
                .to_string());
        }
        let payload =
            proto::from_hex(j.get("payload_hex").str().unwrap_or("")).ok_or("bad payload_hex")?;
        Ok(Reply {
            ack: j.get("ack").i64().unwrap_or(0) as u8,
            code: j.get("code").i64().unwrap_or(0) as u8,
            payload,
            text: j.get("text").str().unwrap_or("").to_string(),
            ok: j.get("ok").bool().unwrap_or(false),
            tx: line,
            rx: raw.trim().chars().take(200).collect(),
            ms: t0.elapsed().as_millis() as u64,
        })
    }


}

// ── RS-422 ────────────────────────────────────────────────────────────────────

enum Port {
    #[cfg(unix)]
    Sock(UnixStream),
    #[cfg(unix)]
    Tty(File),
    #[cfg(windows)]
    Serial(Box<dyn serialport::SerialPort>),
}

impl Port {
    fn is_socket(&self) -> bool {
        #[cfg(unix)]
        {
            matches!(self, Port::Sock(_))
        }
        #[cfg(windows)]
        {
            false
        }
    }
    #[cfg(unix)]
    fn tty_ready(file: &File, events: i16, timeout: Duration) -> std::io::Result<()> {
        let mut fd = libc::pollfd { fd: file.as_raw_fd(), events, revents: 0 };
        // poll borrows a single initialized descriptor for this call.
        let n = unsafe { libc::poll(&mut fd, 1, timeout.as_millis().max(1) as i32) };
        if n < 0 { return Err(std::io::Error::last_os_error()); }
        if n == 0 { return Err(std::io::ErrorKind::TimedOut.into()); }
        if fd.revents & events == 0 { return Err(std::io::ErrorKind::BrokenPipe.into()); }
        Ok(())
    }

    fn write_all(&mut self, mut bytes: &[u8]) -> std::io::Result<()> {
        let deadline = Instant::now() + Duration::from_millis(proto::PACKAGE_TIMEOUT_MS);
        while !bytes.is_empty() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err(std::io::ErrorKind::TimedOut.into()); }
            let written = match self {
                #[cfg(unix)]
                Port::Sock(s) => {
                    s.set_write_timeout(Some(remaining))?;
                    s.write(bytes)
                }
                #[cfg(unix)]
                Port::Tty(f) => Self::tty_ready(f, libc::POLLOUT, remaining).and_then(|()| f.write(bytes)),
                #[cfg(windows)]
                Port::Serial(s) => {
                    s.set_timeout(remaining.max(Duration::from_millis(1)))?;
                    let result = s.write(bytes);
                    s.set_timeout(Duration::from_millis(200))?;
                    result
                }
            };
            match written {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if matches!(e.kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock) => continue,
                Err(e) => return Err(e),
            }
        }
        if Instant::now() >= deadline { return Err(std::io::ErrorKind::TimedOut.into()); }
        Ok(())
    }
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Port::Sock(s) => s.read(b),
            #[cfg(unix)]
            Port::Tty(f) => Self::tty_ready(f, libc::POLLIN, Duration::from_millis(200)).and_then(|()| f.read(b)),
            #[cfg(windows)]
            Port::Serial(s) => s.read(b),
        }
    }
}

pub struct Rs422 {
    pub path: String,
    pub baud: u32,
    port: Option<Port>,
    chunk_needs_sync: bool,
}

impl Rs422 {
    pub fn new(path: &str, baud: u32) -> Rs422 {
        Rs422 {
            path: path.to_string(),
            baud,
            port: None,
            chunk_needs_sync: false,
        }
    }

    #[cfg(windows)]
    fn open(&self) -> Result<Port, String> {
        let name = windows_com_name(&self.path)?;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Devices::Communication::SetupComm;

        let serial = serialport::new(&name, self.baud)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .flow_control(serialport::FlowControl::None)
            .timeout(Duration::from_millis(200))
            .open_native()
            .map_err(|e| format!("open {name}: {e}; check the adapter and close other programs using this COM port"))?;
        // Best-effort driver queue hint, large enough for a maximum-size TM frame.
        unsafe { SetupComm(serial.as_raw_handle() as isize, 65536, 4096) };
        Ok(Port::Serial(Box::new(serial)))
    }

    #[cfg(unix)]
    fn open(&self) -> Result<Port, String> {
        if self.path.starts_with("/dev/") {
            // Raw 8N1 through stty; VMIN=0 VTIME=2 gives a 200 ms read tick.
            let st = std::process::Command::new("stty")
                .args([
                    "-F",
                    &self.path,
                    &self.baud.to_string(),
                    "raw",
                    "-echo",
                    "-crtscts",
                    "cs8",
                    "-cstopb",
                    "-parenb",
                    "min",
                    "0",
                    "time",
                    "2",
                ])
                .output()
                .map_err(|e| format!("stty: {e}"))?;
            if !st.status.success() {
                return Err(format!(
                    "stty {}: {}",
                    self.path,
                    String::from_utf8_lossy(&st.stderr).trim()
                ));
            }
            let f = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&self.path)
                .map_err(|e| format!("open {}: {e}", self.path))?;
            Ok(Port::Tty(f))
        } else {
            let s = UnixStream::connect(&self.path)
                .map_err(|e| format!("connect {}: {e}", self.path))?;
            s.set_read_timeout(Some(Duration::from_millis(200))).ok();
            s.set_write_timeout(Some(Duration::from_secs(5))).ok();
            Ok(Port::Sock(s))
        }
    }

    fn txrx(&mut self, cmd: &Cmd) -> Result<Reply, String> {
        if !cmd.native_tc_valid() { return Err("Command outside ICD v1.2 native contract".into()); }
        if self.port.is_none() {
            self.port = Some(self.open()?);
        }
        let t0 = Instant::now();
        let frame = proto::encode_tc(cmd.ty, cmd.addr, &cmd.payload);
        let port = self.port.as_mut().unwrap();
        port.write_all(&frame).map_err(|e| format!("write: {e}"))?;

        let mut dec = Decoder::new();
        let mut frame_start = t0;
        let mut rx = Vec::new();
        let deadline = t0 + cmd.timeout;
        let mut b = [0u8; 4096];
        // Once START is received in time, the package has its own 2000 ms
        // budget, even if the command's wait for a reply is about to expire.
        while dec.busy() || Instant::now() < deadline {
            let read = port.read(&mut b);
            let now = Instant::now();
            if dec.busy() && now.duration_since(frame_start) >= Duration::from_millis(proto::PACKAGE_TIMEOUT_MS) {
                let expected = rx.get(3..5).map(|n: &[u8]| (u16::from_le_bytes([n[0], n[1]]) as usize + 7).to_string())
                    .unwrap_or_else(|| "unknown".into());
                return Err(format!("package timeout on {}: {}/{} frame bytes", cmd.text, rx.len(), expected));
            }
            match read {
                Ok(0) if port.is_socket() => return Err("fsw closed the frame socket".into()),
                Ok(0) => {}
                Ok(n) => {
                    for &x in &b[..n] {
                        if !dec.busy() {
                            rx.clear();
                            if x != proto::START { continue; }
                            if now >= deadline {
                                return Err(format!("no reply within {} s", cmd.timeout.as_secs()));
                            }
                            frame_start = now;
                        }
                        rx.push(x);
                        match dec.feed(x) {
                            Fed::Frame(tm) => {
                                if !tm.is_err() && (tm.ack, tm.code) != (cmd.ty, cmd.addr) {
                                    continue;
                                }
                                if (tm.is_err() && tm.code > 3) ||
                                    (!tm.is_err() && !cmd.native_reply_valid(tm.payload.len())) {
                                    return Err(format!("Invalid ICD reply to {}", cmd.text));
                                }
                                let trace = if (cmd.ty, cmd.addr) == (3, 2) && rx.len() > 64 {
                                    format!("{}… ({} bytes)", proto::to_hex(&rx[..32]), rx.len())
                                } else {
                                    proto::to_hex(&rx)
                                };
                                return Ok(Reply {
                                    ack: tm.ack,
                                    code: tm.code,
                                    ok: !tm.is_err(),
                                    payload: tm.payload,
                                    text: String::new(),
                                    tx: proto::to_hex(&frame),
                                    rx: trace,
                                    ms: t0.elapsed().as_millis() as u64,
                                })
                            }
                            Fed::CrcError => {
                                return Err(format!("CRC error in reply ({} bytes)", rx.len()))
                            }
                            Fed::More => {}
                        }
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    // The next read checks the frame and command deadlines.
                }
                Err(e) => {
                    self.port = None;
                    return Err(format!("read: {e}"));
                }
            }

        }
        Err(format!("no reply within {} s", cmd.timeout.as_secs()))
    }
}

impl Transport for Rs422 {
    fn exec(&mut self, cmd: &Cmd) -> Result<Reply, String> {
        if (cmd.ty, cmd.addr) != (3, 2) {
            let result = self.txrx(cmd);
            if result.is_err() {
                self.port = None;
            }
            return result;
        }

        // dat_get addresses an explicit chunk, but its reply carries no index.
        // Before reissuing it, fence late data with a distinct ping response.
        for attempt in 0..3 {
            if self.chunk_needs_sync {
                let pong = self.txrx(&proto::ping()).map_err(|e| format!("{}: sync: {e}", cmd.text))?;
                if !pong.ok || pong.payload.len() != 4 {
                    return Err(format!("{}: invalid sync reply", cmd.text));
                }
                self.chunk_needs_sync = false;
            }
            match self.txrx(cmd) {
                Ok(reply) => return Ok(reply),
                Err(e) => {
                    self.chunk_needs_sync = true;
                    self.port = None;
                    if attempt == 2 {
                        return Err(format!("{} (3 attempts): {e}", cmd.text));
                    }
                }
            }
        }
        unreachable!()
    }
}

// ── Worker ────────────────────────────────────────────────────────────────────

/// Why a command was sent; decides how the UI treats the result.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// Periodic telemetry refresh.
    Poll,
    /// Operator action, labelled with the control id.
    Action(String),
    /// Follow-up of an action (status re-read).
    Refresh,
}

pub enum Job {
    Cmd {
        cmd: Cmd,
        why: Why,
    },


    Quit,
}

pub struct Done {
    /// A slow background read was postponed locally; no wire request or error.
    pub deferred: bool,
    pub cmd: Option<Cmd>,
    pub why: Why,
    pub result: Result<Reply, String>,
    /// For `Job::State`.
    pub state: Option<Result<Json, String>>,
}

/// These reads use OBC state/cache and avoid direct EXP/PDU transactions.
pub fn mipi_safe_poll(cmd: &Cmd) -> bool {
    matches!((cmd.ty, cmd.addr), (0, 0) | (1, 0 | 1) | (4, 0 | 2))
        || (cmd.ty == 2 && cmd.addr == 0x0f && matches!(cmd.payload.as_slice(), [2] | [3]))
}

fn next_job(queued: &VecDeque<Job>) -> usize {
    queued
        .iter()
        .enumerate()
        .min_by_key(|(index, job)| {
            let priority = match job {
                Job::Quit => 0,
                Job::Cmd {
                    why: Why::Action(id), ..
                } if id == "obc.mipi_result" => 2,
                Job::Cmd {
                    why: Why::Action(_),
                    ..
                } => 1,
                Job::Cmd {
                    why: Why::Refresh, ..
                } => 3,
                _ => 4,
            };
            (priority, *index)
        })
        .map_or(0, |(index, _)| index)
}

pub struct Link {
    tx: Sender<Job>,
    rx: Receiver<Done>,
    handle: Option<JoinHandle<()>>,
    mipi_active: Arc<AtomicBool>,
}

impl Link {
    pub fn start(mode: Mode, target: &str, baud: u32) -> Link {
        let transport: Box<dyn Transport> = match mode {
            Mode::Rs422 => Box::new(Rs422::new(target, baud)),
            _ => Box::new(Console {
                path: target.to_string(),
            }),
        };
        Self::with_transport(transport)
    }

    pub(crate) fn with_transport(mut transport: Box<dyn Transport>) -> Link {
        let (jtx, jrx) = channel::<Job>();
        let (dtx, drx) = channel::<Done>();
        let mipi_active = Arc::new(AtomicBool::new(false));
        let worker_mipi_active = Arc::clone(&mipi_active);
        let handle = thread::spawn(move || {
            let mut queued = VecDeque::new();
            loop {
                if queued.is_empty() {
                    let Ok(job) = jrx.recv() else { break };
                    queued.push_back(job);
                }
                queued.extend(jrx.try_iter());
                // Finish the current exchange, then prioritize explicit controls,
                // MIPI results and action follow-ups over background telemetry.
                let next = next_job(&queued);
                let job = queued.remove(next).expect("queued job");
                let postpone = worker_mipi_active.load(Ordering::Acquire)
                    && matches!(&job, Job::Cmd { cmd, why: Why::Poll } if !mipi_safe_poll(cmd));
                if postpone {
                    if let Job::Cmd { cmd, why } = job {
                        if dtx
                            .send(Done {
                                deferred: true,
                                cmd: Some(cmd),
                                why,
                                result: Err(String::new()),
                                state: None,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    continue;
                }
                let done = match job {
                    Job::Quit => break,
                    Job::Cmd { cmd, why } => {
                        let result = if cmd.implemented_in_v12() { transport.exec(&cmd) } else { Err("Unavailable in ICD v1.2".into()) };
                        Done {
                            deferred: false,
                            cmd: Some(cmd),
                            why,
                            result,
                            state: None,
                        }
                    }
                };
                if dtx.send(done).is_err() {
                    break;
                }
            }
        });
        Link {
            tx: jtx,
            rx: drx,
            handle: Some(handle),
            mipi_active,
        }
    }

    pub fn set_mipi_active(&self, active: bool) {
        self.mipi_active.store(active, Ordering::Release);
    }

    pub fn send(&self, cmd: Cmd, why: Why) {
        let _ = self.tx.send(Job::Cmd { cmd, why });
    }

    pub fn drain(&self) -> Vec<Done> {
        let mut v = Vec::new();
        while let Ok(d) = self.rx.try_recv() {
            v.push(d);
        }
        v
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.tx.send(Job::Quit);
        if let Some(h) = self.handle.take() {
            // The worker may be inside a long command; do not hang the UI on exit.
            let t0 = Instant::now();
            while !h.is_finished() && t0.elapsed() < Duration::from_millis(300) {
                thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

/// Accept COM1..COM65535 and the Windows device namespace, including COM10+.
#[cfg(any(windows, test))]
fn windows_com_name(path: &str) -> Result<String, String> {
    let name = path.trim().to_ascii_uppercase();
    let name = name.strip_prefix(r"\\.\").unwrap_or(&name);
    let number = name
        .strip_prefix("COM")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<u16>().ok())
        .filter(|n| *n != 0);
    number.map(|n| format!("COM{n}")).ok_or_else(|| {
        "Windows RS-422 requires a COM port, e.g. COM3 (not a Linux /dev path or socket)".into()
    })
}

#[cfg(test)]
mod platform_tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn rs422_slow_and_truncated_chunks_recover_before_next_index() {
        use std::os::unix::net::UnixListener;

        let path = std::env::temp_dir().join(format!("dal-chunk-test-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let data = vec![0xa5; 4096];
        let frame = proto::encode_tc(3, 2, &data);
        let server = thread::spawn(move || {
            let (mut wire, _) = listener.accept().unwrap();
            let mut request = [0; 11];
            wire.read_exact(&mut request).unwrap();
            wire.write_all(&frame[..4096]).unwrap();
            thread::sleep(Duration::from_millis(850));
            wire.write_all(&frame[4096..]).unwrap();

            wire.read_exact(&mut request).unwrap();
            assert_eq!(request[5], 1);
            wire.write_all(&frame[..4096]).unwrap();
            let (mut wire, _) = listener.accept().unwrap();
            let mut ping = [0; 7];
            wire.read_exact(&mut ping).unwrap();
            assert_eq!(ping, proto::encode_tc(0, 0, &[]).as_slice());
            wire.write_all(&proto::encode_tc(3, 2, &[42; 4096])).unwrap();
            wire.write_all(&proto::encode_tc(0, 0, &[0; 4])).unwrap();
            wire.read_exact(&mut request).unwrap();
            assert_eq!(request[5], 1);
            wire.write_all(&frame).unwrap();
        });
        let mut link = Rs422::new(path.to_str().unwrap(), 921600);
        for index in 0..2u32 {
            let cmd = Cmd { ty: 3, addr: 2, payload: index.to_le_bytes().to_vec(),
                text: format!("dat_get {index}"), timeout: Duration::from_secs(5) };
            assert_eq!(link.exec(&cmd).unwrap().payload, data);
        }
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn timely_start_can_finish_after_command_wait() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let server = thread::spawn(move || {
            let mut request = [0; 7];
            peer.read_exact(&mut request).unwrap();
            let reply = proto::encode_tc(0, 0, &42u32.to_le_bytes());
            peer.write_all(&reply[..1]).unwrap();
            thread::sleep(Duration::from_millis(650));
            peer.write_all(&reply[1..]).unwrap();
        });
        let mut link = Rs422::new("", 921600);
        link.port = Some(Port::Sock(client));
        let mut cmd = proto::ping();
        cmd.timeout = Duration::from_millis(350);
        assert_eq!(link.exec(&cmd).unwrap().payload, 42u32.to_le_bytes());
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn complete_frame_deadline_includes_all_short_gaps() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let server = thread::spawn(move || {
            let mut ping = [0; 7];
            peer.read_exact(&mut ping).unwrap();
            let reply = proto::encode_tc(0, 0, &[1, 2, 3, 4]);
            peer.write_all(&reply[..3]).unwrap();
            thread::sleep(Duration::from_millis(1150));
            peer.write_all(&reply[3..7]).unwrap();
            thread::sleep(Duration::from_millis(1150));
            let _ = peer.write_all(&reply[7..]);
        });
        let mut link = Rs422::new("", 921600);
        link.port = Some(Port::Sock(client));
        assert!(link.exec(&proto::ping()).unwrap_err().contains("package timeout"));
        server.join().unwrap();
    }

    #[test]
    fn com_names_and_namespace_are_normalized() {
        for (input, expected) in [
            ("COM1", "COM1"),
            ("com3", "COM3"),
            (r"\\.\COM12", "COM12"),
            (" COM003 ", "COM3"),
        ] {
            assert_eq!(windows_com_name(input).unwrap(), expected);
        }
        for input in [
            "",
            "COM",
            "COM0",
            "COM-1",
            "COM+1",
            "COM65536",
            "COM3x",
            "/dev/ttyUSB0",
            "/run/dal/rs422.sock",
        ] {
            assert!(windows_com_name(input).is_err(), "{input}");
        }
    }
    #[cfg(windows)]
    #[test]
    fn console_socket_has_a_clear_unsupported_error() {
        let c = Console {
            path: DEFAULT_CONSOLE.into(),
        };
        assert!(c
            .request("ping", Duration::from_secs(1))
            .unwrap_err()
            .contains("requires Linux"));
    }
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    struct Gated {
        seen: Sender<String>,
        release: Receiver<()>,
    }
    impl Transport for Gated {
        fn exec(&mut self, cmd: &Cmd) -> Result<Reply, String> {
            self.seen.send(cmd.text.clone()).unwrap();
            self.release
                .recv()
                .map_err(|_| "test gate closed".to_string())?;
            Ok(Reply {
                ack: cmd.ty,
                code: cmd.addr,
                ok: true,
                payload: vec![],
                text: String::new(),
                tx: String::new(),
                rx: String::new(),
                ms: 0,
            })
        }
    }
    #[test]
    fn serial_worker_prioritizes_controls_then_mipi_and_resumes_slow_polls() {
        let (seen, events) = channel();
        let (release, gate) = channel();
        let link = Link::with_transport(Box::new(Gated {
            seen,
            release: gate,
        }));
        link.send(proto::exp_stat(), Why::Poll);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            "exp_stat"
        );
        link.send(proto::rba_stat(), Why::Poll);
        link.send(proto::ping(), Why::Poll);
        link.set_mipi_active(true);
        link.send(
            proto::uvc_stat(),
            Why::Action("obc.mipi_result".into()),
        );
        link.send(proto::sys_rtc_get(), Why::Action("read clock".into()));
        // An exchange already in flight must finish before any new frame starts.
        assert!(events.recv_timeout(Duration::from_millis(20)).is_err());
        release.send(()).unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            "sys_rtc_cfg rtc get"
        );
        release.send(()).unwrap();
        assert_eq!(events.recv_timeout(Duration::from_secs(2)).unwrap(), "uvc_stat");
        release.send(()).unwrap();
        assert_eq!(events.recv_timeout(Duration::from_secs(2)).unwrap(), "ping");
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut done = vec![];
        while done.len() < 5 && Instant::now() < deadline {
            done.extend(link.drain());
            thread::yield_now();
        }
        assert_eq!(done.len(), 5);
        let deferred: Vec<_> = done.iter().filter(|d| d.deferred).collect();
        assert_eq!(deferred.len(), 1);
        assert_eq!(deferred[0].cmd.as_ref().unwrap().text, "rba_stat");
        link.set_mipi_active(false);
        link.send(proto::rba_stat(), Why::Poll);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            "rba_stat"
        );
        release.send(()).unwrap();
    }
    #[test]
    fn fast_reads_are_kept_and_explicit_slow_reads_are_not_postponed() {
        assert!(mipi_safe_poll(&proto::tm_obc_get()));
        assert!(mipi_safe_poll(&proto::exp_csp_snapshot(2)));
        assert!(!mipi_safe_poll(&proto::exp_run("camera_status 0")));
        let mut queue = VecDeque::new();
        queue.push_back(Job::Cmd {
            cmd: proto::ping(),
            why: Why::Poll,
        });
        queue.push_back(Job::Cmd {
            cmd: proto::uvc_stat(),
            why: Why::Action("obc.mipi_result".into()),
        });
        queue.push_back(Job::Cmd {
            cmd: proto::exp_stat(),
            why: Why::Action("read status".into()),
        });
        assert_eq!(next_job(&queue), 2);
        queue.push_back(Job::Quit);
        assert_eq!(next_job(&queue), 3);
    }
}
