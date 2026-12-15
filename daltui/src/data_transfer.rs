//! ICD v1.2 TYPE 03. One outstanding request; files are published only after CRC32.
use crate::proto::Cmd;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Metadata {
    pub kind: u8,
    pub index: u32,
    pub chunk: u32,
    pub name: String,
    pub size: u32,
    pub crc: u32,
    pub chunks: u32,
}
fn u32_at(p: &[u8], n: usize) -> u32 {
    u32::from_le_bytes(p[n..n + 4].try_into().unwrap())
}
pub fn crc_update(mut crc: u32, data: &[u8]) -> u32 {
    for b in data {
        crc ^= *b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB88320u32 & 0u32.wrapping_sub(crc & 1));
        }
    }
    crc
}
fn command(addr: u8, text: String, payload: Vec<u8>) -> Cmd {
    Cmd {
        ty: 3,
        addr,
        text,
        payload,
        // Selection reads the entire source file on the OBC to compute its CRC32.
        timeout: Duration::from_secs(if addr == 1 { 120 } else { 30 }),
    }
}
fn select_command(kind: u8, index: u32, chunk: u32) -> Cmd {
    let mut payload = vec![kind];
    payload.extend(index.to_le_bytes());
    payload.extend((chunk as u16).to_le_bytes());
    command(1, format!("dat_sel {kind} {index} {chunk}"), payload)
}

pub struct Transfer {
    pub filter: i32,
    pub kind: usize,
    pub index: u32,
    pub chunk: i32,
    pub mark: i32,
    pub counts: Option<[u32; 3]>,
    pub listed_filter: Option<u8>,
    pub selected: Option<Metadata>,
    pub next: u32,
    pub received: u64,
    pub busy: bool,
    pub automatic: bool,
    pub status: String,
    pub path: String,
    download_path: Option<String>,
    pub verified: bool,
    crc: u32,
    output: Option<File>,
    part: PathBuf,
    final_path: PathBuf,
    broken: bool,
    reselect_chunk: Option<u32>,
}
impl Default for Transfer {
    fn default() -> Self {
        Self {
            filter: 255,
            kind: 0,
            index: 0,
            chunk: 4096,
            mark: 1,
            counts: None,
            listed_filter: None,
            selected: None,
            next: 0,
            received: 0,
            busy: false,
            automatic: false,
            status: "List files to begin".into(),
            path: String::new(),
            download_path: None,
            verified: false,
            crc: !0,
            output: None,
            part: PathBuf::new(),
            final_path: PathBuf::new(),
            broken: false,
            reselect_chunk: None,
        }
    }
}
fn timestamp_stem(stamp: &str) -> bool {
    let digits = stamp.as_bytes();
    (digits.len() == 10 || (digits.len() == 11 && digits[10].is_ascii_uppercase()))
        && digits[..10].iter().all(u8::is_ascii_digit)
}

fn self_test_run(run: &str) -> bool {
    (run.len() == 8 && run.bytes().all(|b| b.is_ascii_hexdigit()))
        || run.strip_prefix('_').is_some_and(|s| s.len() == 10 && timestamp_stem(s))
}

// The native dat_sel reply supplies the category and the producer's basename.
pub(crate) fn download_folder(kind: u8, name: &str) -> Option<&'static str> {
    if kind == 0 {
        let report = name.strip_prefix("ST").and_then(|n| n.strip_suffix(".csv"))
            .is_some_and(self_test_run);
        return Some(if report { "self_test" } else { "logs/hk" });
    }
    let (stem, ext) = name.rsplit_once('.')?;
    let bytes = stem.as_bytes();
    if let Some((prefix, stamp)) = stem.split_once('_') {
        if timestamp_stem(stamp) {
            match (kind, prefix, ext) {
                (1, "IR0" | "IR1", "bin") => return Some("images/exp"),
                (2, "LWL", "bin") => return Some("logs/lwl"),
                (1, _, "raw" | "png") if matches!(prefix.as_bytes(), [b'M', b'0'..=b'1', b'0'..=b'3']) =>
                    return Some("images/mipi"),
                _ => {}
            }
        }
    }
    if ext == "bin"
        && bytes.len() == 15
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
    {
        return match (kind, bytes[0]) {
            (1, b'A' | b'B') => Some("images/exp"),
            (2, b'L') => Some("logs/lwl"),
            _ => None,
        };
    }
    if kind == 1 && matches!(ext, "jpg" | "7z") {
        if let Some((run, channel)) = stem.strip_prefix("ST").and_then(|s| s.split_once('U')) {
            if self_test_run(run)
                && matches!(channel, "1" | "2" | "3" | "4") {
                return Some("self_test");
            }
        }
    }
    if kind == 1 && matches!(ext, "jpg" | "7z" | "avi") {
        let (cam, seq) = stem.strip_prefix("USB")?.split_once('_')?;
        let seq = if matches!(ext, "jpg" | "7z") { seq.strip_suffix('V').unwrap_or(seq) } else { seq };
        if matches!(cam, "0" | "1" | "2" | "3")
            && (8..=10).contains(&seq.len())
            && seq.bytes().all(|b| b.is_ascii_digit())
        {
            return Some("images/usb");
        }
    }
    if kind == 1
        && matches!(ext, "raw" | "png")
        && bytes.len() == 10
        && bytes[0] == b'M'
        && matches!(bytes[1], b'0'..=b'1')
        && matches!(bytes[2], b'0'..=b'3')
        && bytes[3] == b'_'
        && bytes[4..].iter().all(u8::is_ascii_digit)
    {
        return Some("images/mipi");
    }
    None
}

impl Transfer {
    pub fn fail(&mut self, e: &str) {
        self.busy = false;
        self.automatic = false;
        self.broken = true;
        self.selected = None;
        self.reselect_chunk = None;
        self.download_path = None;
        self.counts = None;
        self.output = None;
        self.status = format!("Error: {e}; select file again");
    }
    pub fn transport_error(&mut self, cmd: &Cmd, error: &str, rs422: bool) -> Option<Cmd> {
        if let Some(m) = &self.selected {
            if cmd.addr == 2 && self.output.is_some() {
                if rs422 && self.automatic && m.chunk > 512 {
                    let chunk = (m.chunk / 2).max(512);
                    self.reselect_chunk = Some(chunk);
                    self.status = format!("Retrying at byte {} with {chunk}-byte chunks", self.received);
                    return Some(select_command(m.kind, m.index, chunk));
                }
            }
        }
        if self.output.is_some() && (cmd.addr == 2 || (cmd.addr == 1 && self.reselect_chunk.is_some())) {
            self.busy = false;
            self.automatic = false;
            self.status = format!("Paused at byte {}: {error}. Press Download file to resume.", self.received);
        } else {
            self.fail(error);
        }
        None
    }
    fn reset_download(&mut self) {
        self.reselect_chunk = None;
        self.output = None;
        self.next = 0;
        self.received = 0;
        self.crc = !0;
        self.verified = false;
        self.broken = false;
        self.path.clear();
        self.download_path = None;
        self.automatic = false;
    }
    pub fn plan(&mut self, id: &str, baud: Option<u32>) -> Result<Vec<Cmd>, String> {
        if id == "obc.dat_cancel" {
            self.automatic = false;
            self.status = "Paused; pending chunk may finish".into();
            return Ok(vec![]);
        }
        if self.busy {
            return Err("Wait for the pending data-transfer reply".into());
        }
        if self.automatic {
            return Err("Pause download first".into());
        }
        let cmd = match id {
            "obc.dat_list" => command(
                0,
                format!("dat_lst {}", self.filter),
                vec![self.filter as u8],
            ),
            "obc.dat_select" => {
                let counts = self.counts.ok_or("List files first")?;
                if self.index >= counts[self.kind] {
                    return Err("File index is outside the current list".into());
                }
                self.reselect_chunk = None;
                // 8N1 uses ten wire bits per byte. Budget at most one second
                // for a frame, leaving the other second for transport delays.
                let limit = baud.map_or(32768, |b| (b / 10).saturating_sub(7).clamp(1, 32768));
                select_command(self.kind as u8, self.index, (self.chunk as u32).min(limit))
            }
            "obc.dat_read" | "obc.dat_download" => {
                let m = self.selected.as_ref().ok_or("Select a file first")?;
                if self.broken {
                    return Err("Select file again after a transfer error".into());
                }
                if self.verified {
                    return Err(
                        "File already verified; select again to download another copy".into(),
                    );
                }
                let chunks = m.chunks;
                if self.output.is_none() {
                    self.open_output().map_err(|e| {
                        self.fail(&e);
                        e
                    })?;
                }
                if chunks == 0 {
                    self.finish().map_err(|e| {
                        self.fail(&e);
                        e
                    })?;
                    return Ok(vec![]);
                }
                self.automatic = id == "obc.dat_download";
                if let Some(chunk) = self.reselect_chunk {
                    let m = self.selected.as_ref().unwrap();
                    select_command(m.kind, m.index, chunk)
                } else {
                    self.get_command()
                }
            }
            "obc.dat_mrk" => {
                self.selected.as_ref().ok_or("Select a file first")?;
                command(5, format!("dat_mrk {}", self.mark), vec![self.mark as u8])
            }
            "obc.dat_deselect" => command(3, "dat_des".into(), vec![]),
            "obc.dat_delete" => {
                let m = self
                    .selected
                    .as_ref()
                    .ok_or("Select and check the file before deleting")?;
                let mut p = vec![m.kind];
                p.extend(m.index.to_le_bytes());
                command(4, format!("dat_del {} {}", m.kind, m.index), p)
            }
            _ => return Err("Unknown data-transfer action".into()),
        };
        self.busy = true;
        self.status = format!("Waiting: {}", cmd.text);
        Ok(vec![cmd])
    }
    fn get_command(&self) -> Cmd {
        command(
            2,
            format!("dat_get {}", self.next),
            self.next.to_le_bytes().to_vec(),
        )
    }
    fn open_output(&mut self) -> Result<(), String> {
        let root = std::env::var_os("DAL_TUI_DOWNLOAD_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("data"));
        self.open_output_in(&root)
    }
    fn open_output_in(&mut self, root: &Path) -> Result<(), String> {
        let name = &self.selected.as_ref().ok_or("No selection")?.name;
        let mut components = Path::new(name).components();
        if name.is_empty()
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
            || !matches!(components.next(), Some(Component::Normal(_)))
            || components.next().is_some()
        {
            return Err("Invalid source file name".into());
        }
        let relative = self
            .download_path
            .as_deref()
            .ok_or("Download path unavailable; select the file again")?;
        let (folder, basename) = relative.rsplit_once('/').ok_or("Invalid download path")?;
        let kind = self.selected.as_ref().ok_or("No selection")?.kind;
        if basename != name
            || !matches!(
                (kind, folder),
                (0, "logs/hk" | "self_test")
                    | (1, "images/exp" | "images/usb" | "images/mipi" | "self_test" | "sci1")
                    | (2, "logs/lwl" | "sci2")
            )
        {
            return Err("Download path does not match selected file/category".into());
        }
        fs::create_dir_all(root.join(folder)).map_err(|e| e.to_string())?;
        self.final_path = root.join(relative);
        match fs::symlink_metadata(&self.final_path) {
            Ok(_) => {
                return Err(format!(
                    "Destination already exists: {}",
                    self.final_path.display()
                ))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        self.part = self.final_path.with_extension(format!(
            "{}part",
            self.final_path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| format!("{s}."))
                .unwrap_or_default()
        ));
        let base = self.part.clone();
        for suffix in 0u32.. {
            if suffix > 0 {
                self.part = base.with_extension(format!("{suffix}.part"));
            }
            match OpenOptions::new().write(true).create_new(true).open(&self.part) {
                Ok(file) => {
                    self.output = Some(file);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        self.path = self.part.display().to_string();
        Ok(())
    }
    fn finish(&mut self) -> Result<(), String> {
        let m = self.selected.as_ref().ok_or("No selection")?;
        if self.received != m.size as u64 || !self.crc != m.crc {
            return Err("File size/CRC32 mismatch; .part retained".into());
        }
        let f = self.output.take().ok_or("No output file")?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        // Atomic publication without replacing an existing destination.
        fs::hard_link(&self.part, &self.final_path).map_err(|e| e.to_string())?;
        fs::remove_file(&self.part).map_err(|e| e.to_string())?;
        self.path = self.final_path.display().to_string();
        self.verified = true;
        self.automatic = false;
        self.status = "DONE: saved, CRC32 verified".into();
        Ok(())
    }
    pub fn reply(&mut self, cmd: &Cmd, p: &[u8]) -> Result<Option<Cmd>, String> {
        self.busy = false;
        match cmd.addr {
            0 | 4 => {
                if p.len() != 12 {
                    return Err("Invalid count payload (expected 12 bytes)".into());
                }
                self.counts = Some([u32_at(p, 0), u32_at(p, 4), u32_at(p, 8)]);
                if cmd.addr == 0 {
                    self.listed_filter = cmd.payload.first().copied();
                }
                self.selected = None;
                self.reset_download();
                self.status = "OK: counts updated; select file by index".into();
            }
            1 => {
                if p.len() != 41 || cmd.payload.len() != 7 {
                    return Err("Invalid selection metadata".into());
                }
                let field = &p[9..29];
                let end = field
                    .iter()
                    .position(|b| *b == 0)
                    .unwrap_or(field.len());
                let name = std::str::from_utf8(&field[..end]).map_err(|_| "Invalid file name")?;
                let device = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
                let windows_device = matches!(device.as_str(), "CON" | "NUL" | "AUX" | "PRN") ||
                    ["COM", "LPT"].iter().any(|prefix| device.strip_prefix(prefix)
                        .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")));
                if windows_device || name.ends_with(['.', ' ']) || name.contains([':', '*', '?', '"', '<', '>', '|']) ||
                    name.is_empty()
                    || name == "."
                    || name == ".."
                    || name.contains(['/', '\\'])
                    || name.chars().any(char::is_control)
                    || field[end..].iter().any(|&b| b != 0)
                {
                    return Err("Invalid dat_sel file name".into());
                }
                let m = Metadata {
                    kind: p[0],
                    index: u32_at(p, 1),
                    chunk: u32_at(p, 5),
                    name: name.into(),
                    size: u32_at(p, 29),
                    crc: u32_at(p, 33),
                    chunks: u32_at(p, 37),
                };
                if m.kind != cmd.payload[0]
                    || m.index != u32_at(&cmd.payload, 1)
                    || !(1..=32768).contains(&m.chunk)
                    || m.chunk != u16::from_le_bytes(cmd.payload[5..7].try_into().unwrap()) as u32
                    || m.chunks != m.size / m.chunk + u32::from(m.size % m.chunk != 0)
                {
                    return Err("Selection metadata does not match request/size".into());
                }
                if let Some(chunk) = self.reselect_chunk {
                    let old = self.selected.as_ref().ok_or("Missing original selection")?;
                    if m.chunk != chunk || m.kind != old.kind || m.index != old.index ||
                        m.name != old.name || m.size != old.size || m.crc != old.crc {
                        return Err("OBC file changed during recovery; partial file retained".into());
                    }
                    self.next = (self.received / u64::from(chunk)) as u32;
                    self.selected = Some(m);
                    self.reselect_chunk = None;
                    self.status = format!("Reselected at byte {} with {chunk}-byte chunks", self.received);
                    if self.automatic {
                        self.busy = true;
                        return Ok(Some(self.get_command()));
                    }
                    return Ok(None);
                }
                self.reset_download();
                let folder = download_folder(m.kind, &m.name).unwrap_or(match m.kind {
                    0 => "logs/hk", 1 => "sci1", 2 => "sci2", _ => return Err("Unknown file category".into()),
                });
                self.download_path = Some(format!("{folder}/{}", m.name));
                self.selected = Some(m);
                self.status = "OK: selected; ready to download".into();
            }
            2 => {
                let m = self.selected.as_ref().ok_or("No selected file")?;
                if self.broken
                    || cmd.payload.len() != 4
                    || u32_at(&cmd.payload, 0) != self.next
                    || self.next >= m.chunks
                {
                    return Err("Unexpected chunk index".into());
                }
                let offset = u64::from(self.next) * u64::from(m.chunk);
                let expected = (u64::from(m.size) - offset).min(u64::from(m.chunk)) as usize;
                if p.len() != expected {
                    return Err("Invalid chunk length".into());
                }
                // A smaller chunk may start within the last confirmed chunk.
                let skip = self.received.checked_sub(offset).ok_or("Gap in download")?;
                if skip >= expected as u64 { return Err("Overlapping chunk outside resume position".into()); }
                let p = &p[skip as usize..];
                self.output
                    .as_mut()
                    .ok_or("No output file")?
                    .write_all(p)
                    .map_err(|e| e.to_string())?;
                self.crc = crc_update(self.crc, p);
                self.received += p.len() as u64;
                self.next += 1;
                if self.next == m.chunks {
                    self.finish()?;
                } else if self.automatic {
                    self.busy = true;
                    self.status = "Downloading".into();
                    return Ok(Some(self.get_command()));
                } else {
                    self.status = "OK: chunk saved; ready for next chunk".into();
                }
            }
            3 | 5 => {
                if p.len() != 4 {
                    return Err("Invalid ACK (expected uptime U32)".into());
                }
                if cmd.addr == 3 {
                    self.selected = None;
                    self.output = None;
                    self.automatic = false;
                    self.status = "OK: deselected".into();
                } else {
                    self.status = format!("OK: mark {} applied", cmd.payload[0]);
                }
            }
            _ => return Err("Unexpected data-transfer address".into()),
        }
        Ok(None)
    }
    pub fn lines(&self) -> Vec<String> {
        let mut v = vec![
            format!("State: {}", self.status),
            format!(
                "List filter: {}",
                self.listed_filter
                    .map(|x| x.to_string())
                    .unwrap_or_else(|| "not listed".into())
            ),
        ];
        if let Some(c) = self.counts {
            v.push(format!("HK: {}   SCI1: {}   SCI2: {}", c[0], c[1], c[2]));
        }
        if let Some(m) = &self.selected {
            v.extend([
                format!("Selected: type {} / index {}", m.kind, m.index),
                format!("File: {}", m.name),
                format!("Size: {} bytes", m.size),
                format!("Chunk: {} bytes / {} chunks", m.chunk, m.chunks),
                format!("Expected CRC32: {:08X}", m.crc),
            ]);
        }
        if let Some(path) = &self.download_path {
            v.push(format!("Local relative path: {path}"));
        }
        v.extend([
            format!("Received: {} bytes / {} chunks", self.received, self.next),
            format!(
                "Local CRC32: {:08X} ({})",
                !self.crc,
                if self.verified {
                    "verified"
                } else {
                    "not verified"
                }
            ),
            format!(
                "Local file: {}",
                if self.path.is_empty() {
                    "not started"
                } else {
                    &self.path
                }
            ),
            "OBC data folder (default): /home/bee/data".into(),
            "Files are saved on the machine running DALTUI.".into(),
            "Use one file-transfer client at a time.".into(),
        ]);
        v
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crc_iso_hdlc() {
        assert_eq!(!crc_update(!0, b"123456789"), 0xcbf43926);
        assert_eq!(!crc_update(!0, b""), 0);
    }
    #[test]
    fn selection_uses_u32_index_and_seven_bytes() {
        let mut t = Transfer::default();
        t.counts = Some([u32::MAX, 0, 0]);
        t.index = 65536;
        let c = t.plan("obc.dat_select", None).unwrap().remove(0);
        assert_eq!(c.payload, [0, 0, 0, 1, 0, 0, 16]);
        assert!(t.plan("obc.dat_list", None).is_err());
    }
    #[test]
    fn serial_selection_leaves_time_for_driver_delays() {
        let mut t = Transfer::default();
        t.counts = Some([1, 0, 0]);
        let c = t.plan("obc.dat_select", Some(9600)).unwrap().remove(0);
        assert_eq!(u16::from_le_bytes(c.payload[5..7].try_into().unwrap()), 953);
    }

    #[test]
    fn strict_metadata_and_counts() {
        let mut t = Transfer::default();
        let c = t.plan("obc.dat_list", None).unwrap().remove(0);
        assert!(t.reply(&c, &[0; 11]).is_err());
        assert!(t.reply(&c, &[0; 12]).is_ok());
        let c = command(1, "".into(), vec![0, 0, 0, 0, 0, 64, 0]);
        let mut p = vec![0; 41];
        p[5] = 64;
        p[37] = 1;
        assert!(t.reply(&c, &p).is_err());
        p[37] = 0;
        p[9] = b'H';
        assert!(t.reply(&c, &p).is_ok());
    }

    #[test]
    fn padded_hk_name_needs_only_native_select() {
        let mut transfer = Transfer::default();
        let cmd = command(1, String::new(), vec![0, 0, 0, 0, 0, 64, 0]);
        let mut tm = [0; 41];
        tm[5] = 64;
        tm[9..16].copy_from_slice(b"HK0.csv");
        assert!(transfer.reply(&cmd, &tm).unwrap().is_none());
        assert_eq!(transfer.download_path.as_deref(), Some("logs/hk/HK0.csv"));
        assert!(!transfer.busy);
    }

    #[test]
    fn twenty_byte_filename_uses_all_of_str20() {
        let mut t = Transfer::default();
        let mut tm = [0; 41];
        tm[5] = 64;
        tm[0] = 1;
        tm[9..29].copy_from_slice(b"USB0_12345678901.jpg");
        let c = command(1, String::new(), vec![1, 0, 0, 0, 0, 64, 0]);
        t.reply(&c, &tm).unwrap();
        assert_eq!(t.selected.unwrap().name, "USB0_12345678901.jpg");
    }
}

#[cfg(test)]
mod download_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    fn transfer(data: &[u8], chunk: u32) -> (Transfer, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "daltui-transfer-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let mut t = Transfer::default();
        t.selected = Some(Metadata {
            kind: 0,
            index: 0,
            chunk,
            name: "test.bin".into(),
            size: data.len() as u32,
            crc: !crc_update(!0, data),
            chunks: (data.len() as u32).div_ceil(chunk),
        });
        t.part = root.join("test.bin.part");
        t.final_path = root.join("test.bin");
        t.path = t.part.display().to_string();
        t.output = Some(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&t.part)
                .unwrap(),
        );
        (t, root)
    }
    #[test]
    fn automatic_download_verifies_and_publishes() {
        let (mut t, root) = transfer(b"123456789", 4);
        let c = t.plan("obc.dat_download", None).unwrap().remove(0);
        let next = t.reply(&c, b"1234").unwrap().unwrap();
        assert_eq!(next.payload, 1u32.to_le_bytes());
        let next = t.reply(&next, b"5678").unwrap().unwrap();
        assert!(t.reply(&next, b"9").unwrap().is_none());
        assert!(t.verified);
        assert_eq!(fs::read(&t.final_path).unwrap(), b"123456789");
        assert!(!t.part.exists());
        assert!(t.plan("obc.dat_download", None).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn transport_error_keeps_only_confirmed_chunks_for_resume() {
        let (mut t, root) = transfer(b"123456789", 4);
        let first = t.plan("obc.dat_download", None).unwrap().remove(0);
        let pending = t.reply(&first, b"1234").unwrap().unwrap();
        assert!(t.transport_error(&pending, "package timeout", true).is_none());
        assert!(!t.busy && !t.automatic);
        assert_eq!(t.received, 4);
        let retry = t.plan("obc.dat_download", None).unwrap().remove(0);
        assert_eq!(retry.payload, pending.payload);
        let last = t.reply(&retry, b"5678").unwrap().unwrap();
        t.reply(&last, b"9").unwrap();
        assert!(t.verified);
        assert_eq!(fs::read(&t.final_path).unwrap(), b"123456789");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn smaller_chunks_resume_at_unaligned_byte_and_verify_source() {
        let source: Vec<_> = (0..3305).map(|n| (n % 253) as u8).collect();
        let (mut t, root) = transfer(&source, 1101);
        let first = t.plan("obc.dat_download", None).unwrap().remove(0);
        let get = t.reply(&first, &source[..1101]).unwrap().unwrap();
        let select = t.transport_error(&get, "package timeout", true).unwrap();
        assert_eq!(select.payload[5..], 550u16.to_le_bytes());
        let mut meta = [0; 41];
        meta[5..9].copy_from_slice(&550u32.to_le_bytes());
        meta[9..17].copy_from_slice(b"test.bin");
        meta[29..33].copy_from_slice(&(source.len() as u32).to_le_bytes());
        meta[37..41].copy_from_slice(&7u32.to_le_bytes());
        assert!(t.reply(&select, &meta).is_err()); // wrong source CRC
        meta[33..37].copy_from_slice(&t.selected.as_ref().unwrap().crc.to_le_bytes());
        let mut next = t.reply(&select, &meta).unwrap();
        assert_eq!(t.next, 2);
        assert_eq!(t.received, 1101);
        while let Some(cmd) = next {
            let offset = u32_at(&cmd.payload, 0) as usize * 550;
            next = t.reply(&cmd, &source[offset..(offset + 550).min(source.len())]).unwrap();
        }
        assert!(t.verified);
        assert_eq!(fs::read(&t.final_path).unwrap(), source);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn completed_download_keeps_exact_source_basename() {
        let (mut t, root) = transfer(b"abc", 3);
        t.output = None;
        fs::remove_file(&t.part).unwrap();
        let name = "EXP_C1_B00000078_O00000028_E2.bin";
        t.selected.as_mut().unwrap().name = name.into();
        t.download_path = Some(format!("logs/hk/{name}"));
        t.open_output_in(&root).unwrap();
        let c = t.plan("obc.dat_download", None).unwrap().remove(0);
        t.reply(&c, b"abc").unwrap();
        assert_eq!(t.final_path, root.join("logs/hk").join(name));
        assert_eq!(fs::read(root.join("logs/hk").join(name)).unwrap(), b"abc");
        assert_eq!(fs::read_dir(root.join("logs/hk")).unwrap().count(), 1);
        assert!(t
            .open_output_in(&root)
            .unwrap_err()
            .contains("already exists"));
        assert_eq!(fs::read(root.join("logs/hk").join(name)).unwrap(), b"abc");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn source_names_are_preserved_or_rejected_never_rewritten() {
        let (mut t, root) = transfer(b"abc", 3);
        t.output = None;
        fs::remove_file(&t.part).unwrap();
        for name in [
            "",
            ".",
            "..",
            "../escape.bin",
            "a/b.bin",
            "a\\b.bin",
            "bad\n.bin",
        ] {
            t.selected.as_mut().unwrap().name = name.into();
            assert!(t.open_output_in(&root).is_err(), "{name:?}");
        }
        t.selected.as_mut().unwrap().name = "image sample-01.bin".into();
        t.download_path = Some("logs/hk/image sample-01.bin".into());
        t.open_output_in(&root).unwrap();
        let c = t.plan("obc.dat_download", None).unwrap().remove(0);
        t.reply(&c, b"abc").unwrap();
        assert!(root.join("logs/hk/image sample-01.bin").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn downloads_mirror_each_obc_source_directory() {
        for (kind, folder, name) in [
            (0, "logs/hk", "HK0_20250101.csv"),
            (0, "self_test", "ST000001AF.csv"),
            (1, "self_test", "ST000001AFU4.jpg"),
            (0, "self_test", "ST_1203143522.csv"),
            (1, "self_test", "ST_1203143522U4.jpg"),
            (1, "images/exp", "IR1_1203143522A.bin"),
            (1, "images/exp", "IR0_1203143522.bin"),
            (1, "images/mipi", "M12_1203143522.png"),
            (1, "images/mipi", "M12_1203143522A.raw"),
            (2, "logs/lwl", "LWL_1203143522.bin"),
            (1, "images/exp", "B0000040000007M.bin"),
            (1, "images/usb", "USB0_4294967295.jpg"),
            (1, "images/usb", "USB0_0109173319.7z"),
            (1, "self_test", "ST_0109173319U1.7z"),
            (1, "images/usb", "USB1_1211163030.avi"),
            (1, "images/usb", "USB1_1211163030V.7z"),
            (1, "images/usb", "USB1_1211163030V.jpg"),
            (1, "images/mipi", "M12_000003.png"),
            (2, "logs/lwl", "L0000040000007K.bin"),
        ] {
            let (mut t, root) = transfer(b"abc", 3);
            t.output = None;
            fs::remove_file(&t.part).unwrap();
            let relative = format!("{folder}/{name}");
            let cmd = command(1, String::new(), vec![kind, 0, 0, 0, 0, 3, 0]);
            let mut tm = [0; 41];
            tm[0] = kind;
            tm[5] = 3;
            tm[9..9 + name.len()].copy_from_slice(name.as_bytes());
            tm[29] = 3;
            tm[33..37].copy_from_slice(&(!crc_update(!0, b"abc")).to_le_bytes());
            tm[37] = 1;
            assert!(t.reply(&cmd, &tm).unwrap().is_none());
            t.open_output_in(&root).unwrap();
            let c = t.plan("obc.dat_download", None).unwrap().remove(0);
            t.reply(&c, b"abc").unwrap();
            assert_eq!(t.final_path, root.join(relative));
            assert_eq!(fs::read(&t.final_path).unwrap(), b"abc");
            fs::remove_dir_all(root).unwrap();
        }
    }
    #[test]
    fn download_requires_verified_download_path() {
        let (mut t, root) = transfer(b"abc", 3);
        t.output = None;
        fs::remove_file(&t.part).unwrap();
        assert!(t
            .open_output_in(&root)
            .unwrap_err()
            .contains("Download path unavailable"));
        let cmd = command(1, String::new(), vec![1, 0, 0, 0, 0, 3, 0]);
        for invalid in [
            "../test.bin",
            "logs/hk/other.bin",
            "bad:name.jpg",
            "nul.jpg",
        ] {
            let mut payload = [0u8; 41];
            payload[0] = 1;
            payload[5] = 3;
            payload[9..9 + invalid.len()].copy_from_slice(invalid.as_bytes());
            assert!(t.reply(&cmd, &payload).is_err());
        }
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn pause_waits_for_inflight_chunk_then_manual_resume() {
        let (mut t, root) = transfer(b"abcdef", 3);
        let c = t.plan("obc.dat_download", None).unwrap().remove(0);
        assert!(t.plan("obc.dat_delete", None).is_err());
        assert!(t.plan("obc.dat_cancel", None).unwrap().is_empty());
        assert!(t.reply(&c, b"abc").unwrap().is_none());
        assert!(!t.verified);
        let c = t.plan("obc.dat_read", None).unwrap().remove(0);
        assert!(t.reply(&c, b"def").unwrap().is_none());
        assert!(t.verified);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn crc_mismatch_retains_partial_and_never_publishes() {
        let (mut t, root) = transfer(b"abc", 3);
        let c = t.plan("obc.dat_download", None).unwrap().remove(0);
        let error = t.reply(&c, b"xyz").unwrap_err();
        t.fail(&error);
        assert!(!t.verified);
        assert!(t.part.exists());
        assert!(!t.final_path.exists());
        assert!(t.plan("obc.dat_delete", None).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn empty_file_needs_no_get_and_existing_destination_is_safe() {
        let (mut t, root) = transfer(b"", 64);
        assert!(t.plan("obc.dat_download", None).unwrap().is_empty());
        assert!(t.verified);
        fs::remove_dir_all(root).unwrap();
        let (mut t, root) = transfer(b"a", 64);
        fs::write(&t.final_path, b"existing").unwrap();
        let c = t.plan("obc.dat_download", None).unwrap().remove(0);
        assert!(t.reply(&c, b"a").is_err());
        assert_eq!(fs::read(&t.final_path).unwrap(), b"existing");
        assert!(t.part.exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn wrong_chunk_length_does_not_advance_progress() {
        let (mut t, root) = transfer(b"abc", 3);
        let c = t.plan("obc.dat_read", None).unwrap().remove(0);
        assert!(t.reply(&c, b"ab").is_err());
        assert_eq!(t.received, 0);
        assert_eq!(t.next, 0);
        drop(t);
        fs::remove_dir_all(root).unwrap();
    }
}
