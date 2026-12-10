use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use sky_protocol::ClipboardHandle;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
    PropMode, Property, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Binary magic header for passing clipboard snapshots to `sky_linux clipboard_owner`.
pub const SKYCLIP1_MAGIC: &[u8; 8] = b"SKYCLIP1";
/// Maximum bytes per single clipboard snapshot (64 MiB).
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum distinct target formats per snapshot.
pub const MAX_FORMATS: usize = 256;
/// Maximum aggregate bytes retained across all handles in `ClipboardState` (256 MiB).
pub const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
/// Maximum simultaneous retained clipboard handles matching `sky_linux_x64`.
pub const MAX_CLIPBOARD_HANDLES: usize = 32;
/// Chunk size for X11 `INCR` selection transfers (128 KiB).
const INCR_CHUNK_SIZE: usize = 128 * 1024;

/// A single captured X11 clipboard format (`TARGETS` atom name + raw bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFormat {
    pub name: String,
    pub data: Vec<u8>,
}

/// Multi-format clipboard snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    pub formats: Vec<ClipboardFormat>,
}

impl ClipboardSnapshot {
    pub fn total_bytes(&self) -> usize {
        self.formats.iter().map(|f| f.data.len()).sum()
    }

    pub fn from_utf8_text(text: &str) -> Self {
        let bytes = text.as_bytes().to_vec();
        Self {
            formats: vec![
                ClipboardFormat {
                    name: "UTF8_STRING".to_string(),
                    data: bytes.clone(),
                },
                ClipboardFormat {
                    name: "text/plain;charset=utf-8".to_string(),
                    data: bytes.clone(),
                },
                ClipboardFormat {
                    name: "text/plain".to_string(),
                    data: bytes.clone(),
                },
                ClipboardFormat {
                    name: "STRING".to_string(),
                    data: bytes,
                },
            ],
        }
    }

    pub fn plain_text(&self) -> Option<String> {
        for preferred in [
            "UTF8_STRING",
            "text/plain;charset=utf-8",
            "text/plain",
            "STRING",
        ] {
            if let Some(fmt) = self.formats.iter().find(|f| f.name == preferred) {
                return Some(String::from_utf8_lossy(&fmt.data).into_owned());
            }
        }
        None
    }

    /// Encode snapshot in `SKYCLIP1` binary format for the `clipboard_owner` subprocess.
    pub fn encode_skyclip1(&self) -> Result<Vec<u8>> {
        if self.formats.len() > MAX_FORMATS {
            bail!(
                "clipboard snapshot exceeds max formats ({} > {MAX_FORMATS})",
                self.formats.len()
            );
        }
        let total = self.total_bytes();
        if total > MAX_SNAPSHOT_BYTES {
            bail!("clipboard snapshot exceeds 64 MiB limit ({total} bytes)");
        }

        let mut out = Vec::with_capacity(12 + total);
        out.extend_from_slice(SKYCLIP1_MAGIC);
        out.extend_from_slice(&(self.formats.len() as u32).to_le_bytes());
        for fmt in &self.formats {
            let name_bytes = fmt.name.as_bytes();
            out.extend_from_slice(&(name_bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&(fmt.data.len() as u32).to_le_bytes());
            out.extend_from_slice(&fmt.data);
        }
        Ok(out)
    }

    /// Decode snapshot from `SKYCLIP1` binary stream.
    pub fn decode_skyclip1<R: Read>(mut reader: R) -> Result<Self> {
        let mut magic = [0u8; 8];
        reader
            .read_exact(&mut magic)
            .context("failed to read SKYCLIP1 magic")?;
        if &magic != SKYCLIP1_MAGIC {
            bail!("invalid SKYCLIP1 magic header");
        }

        let mut count_buf = [0u8; 4];
        reader.read_exact(&mut count_buf)?;
        let count = u32::from_le_bytes(count_buf) as usize;
        if count > MAX_FORMATS {
            bail!("SKYCLIP1 format count exceeds limit ({count} > {MAX_FORMATS})");
        }

        let mut formats = Vec::with_capacity(count);
        let mut total_bytes = 0usize;
        for _ in 0..count {
            let mut nlen_buf = [0u8; 4];
            reader.read_exact(&mut nlen_buf)?;
            let nlen = u32::from_le_bytes(nlen_buf) as usize;
            if nlen == 0 || nlen > 4096 {
                bail!("invalid SKYCLIP1 format name length: {nlen}");
            }
            let mut name_bytes = vec![0u8; nlen];
            reader.read_exact(&mut name_bytes)?;
            let name = String::from_utf8(name_bytes).context("invalid UTF-8 format name")?;

            let mut dlen_buf = [0u8; 4];
            reader.read_exact(&mut dlen_buf)?;
            let dlen = u32::from_le_bytes(dlen_buf) as usize;
            total_bytes = total_bytes
                .checked_add(dlen)
                .ok_or_else(|| anyhow!("clipboard snapshot size overflow"))?;
            if total_bytes > MAX_SNAPSHOT_BYTES {
                bail!("SKYCLIP1 snapshot exceeds 64 MiB limit");
            }
            let mut data = vec![0u8; dlen];
            reader.read_exact(&mut data)?;

            formats.push(ClipboardFormat { name, data });
        }

        Ok(Self { formats })
    }
}

/// Server-side in-memory clipboard handle store and helper process lifecycle manager.
pub struct ClipboardState {
    snapshots: HashMap<ClipboardHandle, ClipboardSnapshot>,
    total_bytes: usize,
    seq: u64,
    owner_child: Option<Child>,
}

impl Default for ClipboardState {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardState {
    pub fn new() -> Self {
        Self {
            snapshots: HashMap::new(),
            total_bytes: 0,
            seq: 0,
            owner_child: None,
        }
    }

    /// Generate a unique handle in exact format `"{nanos}-{pid}-{seq}"`.
    pub fn next_handle(&mut self) -> ClipboardHandle {
        self.seq = self.seq.wrapping_add(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        format!("{nanos}-{pid}-{}", self.seq)
    }

    /// Insert a snapshot under a new handle, enforcing handle cap, per-snapshot, and aggregate limits.
    pub fn insert(&mut self, snapshot: ClipboardSnapshot) -> Result<ClipboardHandle> {
        if self.snapshots.len() >= MAX_CLIPBOARD_HANDLES {
            bail!("too many clipboard handles; release unused handles");
        }
        if snapshot.formats.len() > MAX_FORMATS {
            bail!(
                "clipboard snapshot exceeds {MAX_FORMATS} formats ({})",
                snapshot.formats.len()
            );
        }
        let snap_bytes = snapshot.total_bytes();
        if snap_bytes > MAX_SNAPSHOT_BYTES {
            bail!("clipboard snapshot exceeds 64 MiB limit ({snap_bytes} bytes)");
        }
        let next_total = self
            .total_bytes
            .checked_add(snap_bytes)
            .ok_or_else(|| anyhow!("clipboard total size overflow"))?;
        if next_total > MAX_TOTAL_BYTES {
            bail!("clipboard total memory limit (256 MiB) exceeded");
        }

        let handle = self.next_handle();
        self.snapshots.insert(handle.clone(), snapshot);
        self.total_bytes = next_total;
        Ok(handle)
    }

    pub fn get(&self, handle: &str) -> Result<&ClipboardSnapshot> {
        self.snapshots
            .get(handle)
            .ok_or_else(|| anyhow!("unknown clipboard handle: {handle}"))
    }

    pub fn release(&mut self, handle: &str) -> Result<()> {
        if let Some(removed) = self.snapshots.remove(handle) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.total_bytes());
        }
        Ok(())
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.snapshots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }

    /// Spawn the hidden `sky_linux clipboard_owner` subprocess to persistently own X11 `CLIPBOARD`,
    /// waiting for its stdout `"ready"` handshake before returning.
    pub fn spawn_owner(&mut self, snapshot: &ClipboardSnapshot) -> Result<()> {
        self.stop_owner();
        let encoded = snapshot.encode_skyclip1()?;
        let exe = std::env::current_exe().context("failed to locate current sky_linux binary")?;
        let mut child = Command::new(exe)
            .arg("clipboard_owner")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to spawn clipboard_owner helper")?;

        if let Some(mut stdin) = child.stdin.take() {
            if let Err(err) = stdin.write_all(&encoded).and_then(|()| stdin.flush()) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err).context("failed to write SKYCLIP1 payload to clipboard_owner");
            }
        }

        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            bail!("restored clipboard owner did not become ready");
        };
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let read_res = reader.read_line(&mut line);
        if read_res.is_err() || line.trim() != "ready" {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(detail) = line.trim().strip_prefix("error ") {
                bail!("restored clipboard owner did not become ready: {detail}");
            }
            bail!("restored clipboard owner did not become ready");
        }

        self.owner_child = Some(child);
        Ok(())
    }

    pub fn stop_owner(&mut self) {
        if let Some(mut child) = self.owner_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ClipboardState {
    fn drop(&mut self) {
        self.stop_owner();
    }
}

/// Guard holding the X11 `SKY_CLIPBOARD_LOCK` selection to serialize clipboard mutations.
pub struct X11ClipboardLock<'a> {
    conn: &'a RustConnection,
    window: u32,
}

impl<'a> X11ClipboardLock<'a> {
    pub fn acquire(conn: &'a RustConnection, screen_num: usize, timeout: Duration) -> Result<Self> {
        let win = acquire_clipboard_lock_window(conn, screen_num, timeout)?;
        Ok(Self { conn, window: win })
    }
}

/// Acquire `SKY_CLIPBOARD_LOCK` and return the owning X11 window ID (release with `release_clipboard_lock_window`).
pub fn acquire_clipboard_lock_window(
    conn: &RustConnection,
    screen_num: usize,
    timeout: Duration,
) -> Result<u32> {
    let root = conn.setup().roots[screen_num].root;
    let lock_atom = intern_atom(conn, "SKY_CLIPBOARD_LOCK")?;
    let win = conn.generate_id()?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        win,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )?;
    conn.flush()?;

    let deadline = Instant::now() + timeout;
    loop {
        let owner = conn.get_selection_owner(lock_atom)?.reply()?.owner;
        if owner == x11rb::NONE {
            conn.set_selection_owner(win, lock_atom, x11rb::CURRENT_TIME)?;
            conn.flush()?;
            let new_owner = conn.get_selection_owner(lock_atom)?.reply()?.owner;
            if new_owner == win {
                return Ok(win);
            }
        }
        if Instant::now() >= deadline {
            let _ = conn.destroy_window(win);
            let _ = conn.flush();
            bail!("timed out acquiring SKY_CLIPBOARD_LOCK");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Release a previously acquired `SKY_CLIPBOARD_LOCK` window.
pub fn release_clipboard_lock_window(conn: &RustConnection, window: u32) {
    let _ = conn.destroy_window(window);
    let _ = conn.flush();
}

impl Drop for X11ClipboardLock<'_> {
    fn drop(&mut self) {
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
    }
}

/// Multi-format X11 `CLIPBOARD` reader supporting `TARGETS` and `INCR` chunked transfers.
pub struct SelectionReader<'a> {
    conn: &'a RustConnection,
    root: u32,
    window: u32,
    atom_clipboard: Atom,
    atom_targets: Atom,
    atom_incr: Atom,
    atom_prop: Atom,
}

impl<'a> SelectionReader<'a> {
    pub fn new(conn: &'a RustConnection, screen_num: usize) -> Result<Self> {
        let root = conn.setup().roots[screen_num].root;
        let window = conn.generate_id()?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        conn.flush()?;

        Ok(Self {
            conn,
            root,
            window,
            atom_clipboard: intern_atom(conn, "CLIPBOARD")?,
            atom_targets: intern_atom(conn, "TARGETS")?,
            atom_incr: intern_atom(conn, "INCR")?,
            atom_prop: intern_atom(conn, "SKY_CLIPBOARD_DATA")?,
        })
    }

    pub fn read_all(&self, timeout: Duration) -> Result<ClipboardSnapshot> {
        let owner = self
            .conn
            .get_selection_owner(self.atom_clipboard)?
            .reply()?
            .owner;
        if owner == x11rb::NONE {
            return Ok(ClipboardSnapshot::default());
        }

        let target_atoms = match self.request_target(self.atom_targets, timeout) {
            Ok(Some(raw)) if raw.len() % 4 == 0 => raw
                .chunks_exact(4)
                .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                .collect::<Vec<Atom>>(),
            _ => {
                // Fallback to UTF8_STRING / STRING if TARGETS failed
                vec![intern_atom(self.conn, "UTF8_STRING")?, AtomEnum::STRING.into()]
            }
        };

        let mut formats = Vec::new();
        let mut total_bytes = 0usize;
        let deadline = Instant::now() + timeout;

        for atom in target_atoms {
            if formats.len() >= MAX_FORMATS || Instant::now() >= deadline {
                break;
            }
            let Ok(name) = get_atom_name(self.conn, atom) else {
                continue;
            };
            if is_meta_target(&name) {
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            if let Ok(Some(data)) = self.request_target(atom, remaining.min(Duration::from_secs(2)))
            {
                if total_bytes.saturating_add(data.len()) > MAX_SNAPSHOT_BYTES {
                    break;
                }
                total_bytes += data.len();
                formats.push(ClipboardFormat { name, data });
            }
        }

        let _ = self.root;
        Ok(ClipboardSnapshot { formats })
    }

    fn request_target(&self, target: Atom, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let _ = self.conn.delete_property(self.window, self.atom_prop);
        self.conn.convert_selection(
            self.window,
            self.atom_clipboard,
            target,
            self.atom_prop,
            x11rb::CURRENT_TIME,
        )?;
        self.conn.flush()?;

        let deadline = Instant::now() + timeout;
        loop {
            if Instant::now() >= deadline {
                return Ok(None);
            }
            if let Some(ev) = self.conn.poll_for_event()? {
                if let Event::SelectionNotify(notify) = ev
                    && notify.requestor == self.window
                    && notify.selection == self.atom_clipboard
                    && notify.target == target
                {
                    if notify.property == x11rb::NONE {
                        return Ok(None);
                    }
                    let prop = self
                        .conn
                        .get_property(
                            true,
                            self.window,
                            notify.property,
                            AtomEnum::ANY,
                            0,
                            (MAX_SNAPSHOT_BYTES / 4) as u32,
                        )?
                        .reply()?;
                    if prop.type_ == self.atom_incr {
                        return self.read_incr(notify.property, deadline);
                    }
                    return Ok(Some(prop.value));
                }
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    fn read_incr(&self, property: Atom, deadline: Instant) -> Result<Option<Vec<u8>>> {
        let mut buf = Vec::new();
        loop {
            if Instant::now() >= deadline {
                bail!("timed out during X11 INCR clipboard transfer");
            }
            if let Some(ev) = self.conn.poll_for_event()? {
                if let Event::PropertyNotify(pn) = ev
                    && pn.window == self.window
                    && pn.atom == property
                    && pn.state == Property::NEW_VALUE
                {
                    let chunk = self
                        .conn
                        .get_property(
                            true,
                            self.window,
                            property,
                            AtomEnum::ANY,
                            0,
                            (MAX_SNAPSHOT_BYTES / 4) as u32,
                        )?
                        .reply()?;
                    if chunk.value.is_empty() {
                        return Ok(Some(buf));
                    }
                    if buf.len().saturating_add(chunk.value.len()) > MAX_SNAPSHOT_BYTES {
                        bail!("X11 INCR clipboard payload exceeds 64 MiB limit");
                    }
                    buf.extend_from_slice(&chunk.value);
                }
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

impl Drop for SelectionReader<'_> {
    fn drop(&mut self) {
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
    }
}

fn is_meta_target(name: &str) -> bool {
    matches!(
        name,
        "TARGETS" | "MULTIPLE" | "TIMESTAMP" | "SAVE_TARGETS" | "DELETE" | "INSERT_SELECTION"
    )
}

/// Clear X11 `CLIPBOARD` selection ownership.
pub fn clear_x11_clipboard_owner(conn: &RustConnection) -> Result<()> {
    let atom_clipboard = intern_atom(conn, "CLIPBOARD")?;
    conn.set_selection_owner(x11rb::NONE, atom_clipboard, x11rb::CURRENT_TIME)?;
    conn.flush()?;
    Ok(())
}

/// Persistent X11 `CLIPBOARD` selection owner run by the hidden `sky_linux clipboard_owner` command.
pub struct SelectionOwner {
    conn: RustConnection,
    window: u32,
    atom_clipboard: Atom,
    atom_targets: Atom,
    atom_timestamp: Atom,
    atom_multiple: Atom,
    atom_incr: Atom,
    atom_atom: Atom,
    formats: HashMap<Atom, Vec<u8>>,
    target_atoms: Vec<Atom>,
    incr_transfers: HashMap<(u32, Atom), IncrOutgoing>,
    read_observed: Option<Arc<AtomicBool>>,
}

struct IncrOutgoing {
    data: Vec<u8>,
    offset: usize,
    target_type: Atom,
}

impl SelectionOwner {
    pub fn new(snapshot: ClipboardSnapshot) -> Result<Self> {
        Self::new_with_observer(snapshot, None)
    }

    pub fn new_with_observer(
        snapshot: ClipboardSnapshot,
        read_observed: Option<Arc<AtomicBool>>,
    ) -> Result<Self> {
        let (conn, screen_num) = RustConnection::connect(None)
            .context("clipboard_owner failed to connect to X11 display")?;
        let root = conn.setup().roots[screen_num].root;
        let window = conn.generate_id()?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;

        let atom_clipboard = intern_atom(&conn, "CLIPBOARD")?;
        let atom_targets = intern_atom(&conn, "TARGETS")?;
        let atom_timestamp = intern_atom(&conn, "TIMESTAMP")?;
        let atom_multiple = intern_atom(&conn, "MULTIPLE")?;
        let atom_incr = intern_atom(&conn, "INCR")?;
        let atom_atom: Atom = AtomEnum::ATOM.into();

        let mut formats = HashMap::new();
        let mut target_atoms = vec![atom_targets, atom_timestamp, atom_multiple];
        for fmt in snapshot.formats {
            let atom = intern_atom(&conn, &fmt.name)?;
            if !target_atoms.contains(&atom) {
                target_atoms.push(atom);
            }
            formats.insert(atom, fmt.data);
        }

        conn.set_selection_owner(window, atom_clipboard, x11rb::CURRENT_TIME)?;
        conn.flush()?;
        let current_owner = conn.get_selection_owner(atom_clipboard)?.reply()?.owner;
        if current_owner != window {
            let _ = conn.destroy_window(window);
            let _ = conn.flush();
            bail!("failed to acquire X11 CLIPBOARD selection ownership");
        }

        Ok(Self {
            conn,
            window,
            atom_clipboard,
            atom_targets,
            atom_timestamp,
            atom_multiple,
            atom_incr,
            atom_atom,
            formats,
            target_atoms,
            incr_transfers: HashMap::new(),
            read_observed,
        })
    }

    pub fn serve_until_stopped(&mut self, stop: &AtomicBool) -> Result<()> {
        while !stop.load(Ordering::Acquire) {
            if let Some(ev) = self.conn.poll_for_event()? {
                match ev {
                    Event::SelectionClear(sc) if sc.selection == self.atom_clipboard => {
                        return Ok(());
                    }
                    Event::SelectionRequest(req) => {
                        self.handle_selection_request(req)?;
                    }
                    Event::PropertyNotify(pn) if pn.state == Property::DELETE => {
                        self.advance_incr(pn.window, pn.atom)?;
                    }
                    _ => {}
                }
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Ok(())
    }

    pub fn serve_until_lost(&mut self) -> Result<()> {
        loop {
            let ev = self.conn.wait_for_event()?;
            match ev {
                Event::SelectionClear(sc) if sc.selection == self.atom_clipboard => {
                    return Ok(());
                }
                Event::SelectionRequest(req) => {
                    self.handle_selection_request(req)?;
                }
                Event::PropertyNotify(pn) if pn.state == Property::DELETE => {
                    self.advance_incr(pn.window, pn.atom)?;
                }
                _ => {}
            }
        }
    }

    fn handle_selection_request(&mut self, req: SelectionRequestEvent) -> Result<()> {
        let prop = if req.property == x11rb::NONE {
            req.target
        } else {
            req.property
        };

        let mut notify_prop = prop;

        if req.target == self.atom_targets {
            self.conn.change_property32(
                PropMode::REPLACE,
                req.requestor,
                prop,
                self.atom_atom,
                &self.target_atoms,
            )?;
        } else if req.target == self.atom_timestamp {
            self.conn.change_property32(
                PropMode::REPLACE,
                req.requestor,
                prop,
                AtomEnum::INTEGER,
                &[req.time],
            )?;
        } else if req.target == self.atom_multiple {
            // ICCCM MULTIPLE: property contains pairs of (target_atom, property_atom)
            let pair_prop = self
                .conn
                .get_property(false, req.requestor, prop, AtomEnum::ANY, 0, 512)?
                .reply()?;
            if pair_prop.format == 32 && pair_prop.value.len() % 8 == 0 {
                let mut pairs: Vec<u32> = pair_prop
                    .value
                    .chunks_exact(4)
                    .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                for pair in pairs.chunks_exact_mut(2) {
                    let sub_target = pair[0];
                    let sub_prop = pair[1];
                    if sub_prop == x11rb::NONE {
                        continue;
                    }
                    if let Some(data) = self.formats.get(&sub_target) {
                        if let Some(ref obs) = self.read_observed {
                            obs.store(true, Ordering::Release);
                        }
                        let _ = self.conn.change_property8(
                            PropMode::REPLACE,
                            req.requestor,
                            sub_prop,
                            sub_target,
                            data,
                        );
                    } else {
                        pair[1] = x11rb::NONE;
                    }
                }
                self.conn.change_property32(
                    PropMode::REPLACE,
                    req.requestor,
                    prop,
                    self.atom_atom,
                    &pairs,
                )?;
            } else {
                notify_prop = x11rb::NONE;
            }
        } else if let Some(data) = self.formats.get(&req.target).cloned() {
            if let Some(ref obs) = self.read_observed {
                obs.store(true, Ordering::Release);
            }
            if data.len() > INCR_CHUNK_SIZE {
                // Watch PropertyDelete on requestor window and initiate INCR
                let _ = self.conn.change_window_attributes(
                    req.requestor,
                    &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
                );
                let total_len = data.len() as u32;
                self.conn.change_property32(
                    PropMode::REPLACE,
                    req.requestor,
                    prop,
                    self.atom_incr,
                    &[total_len],
                )?;
                self.incr_transfers.insert(
                    (req.requestor, prop),
                    IncrOutgoing {
                        data,
                        offset: 0,
                        target_type: req.target,
                    },
                );
            } else {
                self.conn.change_property8(
                    PropMode::REPLACE,
                    req.requestor,
                    prop,
                    req.target,
                    &data,
                )?;
            }
        } else {
            notify_prop = x11rb::NONE;
        }

        let notify = SelectionNotifyEvent {
            response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: req.time,
            requestor: req.requestor,
            selection: req.selection,
            target: req.target,
            property: notify_prop,
        };
        self.conn
            .send_event(false, req.requestor, EventMask::NO_EVENT, notify)?;
        self.conn.flush()?;
        Ok(())
    }

    fn advance_incr(&mut self, requestor: u32, prop: Atom) -> Result<()> {
        let Some(transfer) = self.incr_transfers.get_mut(&(requestor, prop)) else {
            return Ok(());
        };
        if transfer.offset >= transfer.data.len() {
            // Send 0-length terminator
            self.conn.change_property8(
                PropMode::REPLACE,
                requestor,
                prop,
                transfer.target_type,
                &[],
            )?;
            self.conn.flush()?;
            self.incr_transfers.remove(&(requestor, prop));
            return Ok(());
        }

        let end = (transfer.offset + INCR_CHUNK_SIZE).min(transfer.data.len());
        let chunk = &transfer.data[transfer.offset..end];
        self.conn.change_property8(
            PropMode::REPLACE,
            requestor,
            prop,
            transfer.target_type,
            chunk,
        )?;
        self.conn.flush()?;
        transfer.offset = end;
        Ok(())
    }
}

impl Drop for SelectionOwner {
    fn drop(&mut self) {
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
    }
}

/// Temporary in-process X11 `CLIPBOARD` owner that tracks whether any client read data formats.
pub struct ObservedClipboardOwner {
    read_observed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl ObservedClipboardOwner {
    pub fn spawn(snapshot: ClipboardSnapshot) -> Result<Self> {
        let read_observed = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let mut owner = SelectionOwner::new_with_observer(snapshot, Some(read_observed.clone()))?;
        let stop_thread = stop.clone();
        let join = thread::Builder::new()
            .name("sky-clipboard-paste".to_string())
            .spawn(move || {
                let _ = owner.serve_until_stopped(&stop_thread);
            })
            .context("failed to spawn observed clipboard owner thread")?;
        Ok(Self {
            read_observed,
            stop,
            join: Some(join),
        })
    }

    pub fn was_read(&self) -> bool {
        self.read_observed.load(Ordering::Acquire)
    }

    pub fn wait_for_read(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.was_read() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.was_read()
    }
}

impl Drop for ObservedClipboardOwner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

/// Entrypoint for hidden `sky_linux clipboard_owner` command.
///
/// Prints `"ready\n"` and flushes stdout once X11 `CLIPBOARD` ownership is acquired,
/// or `"error <msg>\n"` on failure.
pub fn run_clipboard_owner() -> Result<()> {
    let init = (|| -> Result<SelectionOwner> {
        let stdin = std::io::stdin();
        let snapshot = ClipboardSnapshot::decode_skyclip1(stdin.lock())?;
        SelectionOwner::new(snapshot)
    })();

    let mut stdout = std::io::stdout();
    match init {
        Ok(mut owner) => {
            let _ = writeln!(stdout, "ready");
            let _ = stdout.flush();
            owner.serve_until_lost()
        }
        Err(err) => {
            let _ = writeln!(stdout, "error {err:#}");
            let _ = stdout.flush();
            Err(err)
        }
    }
}

pub fn intern_atom<C: Connection>(conn: &C, name: &str) -> Result<Atom> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

fn get_atom_name<C: Connection>(conn: &C, atom: Atom) -> Result<String> {
    let reply = conn.get_atom_name(atom)?.reply()?;
    Ok(String::from_utf8_lossy(&reply.name).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skyclip1_encode_decode_roundtrip() {
        let snap = ClipboardSnapshot {
            formats: vec![
                ClipboardFormat {
                    name: "UTF8_STRING".into(),
                    data: b"hello world".to_vec(),
                },
                ClipboardFormat {
                    name: "image/png".into(),
                    data: vec![0x89, 0x50, 0x4e, 0x47],
                },
            ],
        };
        let bytes = snap.encode_skyclip1().unwrap();
        assert!(bytes.starts_with(SKYCLIP1_MAGIC));
        let decoded = ClipboardSnapshot::decode_skyclip1(bytes.as_slice()).unwrap();
        assert_eq!(decoded, snap);
    }

    #[test]
    fn clipboard_state_enforces_limits_and_handle_format() {
        let mut state = ClipboardState::new();
        let h1 = state
            .insert(ClipboardSnapshot::from_utf8_text("abc"))
            .unwrap();
        let parts: Vec<&str> = h1.split('-').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1], std::process::id().to_string());
        assert_eq!(parts[2], "1");

        assert_eq!(state.get(&h1).unwrap().plain_text().as_deref(), Some("abc"));
        state.release(&h1).unwrap();
        assert!(state.get(&h1).is_err());
        assert_eq!(state.total_bytes(), 0);
    }

    #[test]
    fn clipboard_state_rejects_too_many_formats() {
        let mut state = ClipboardState::new();
        let formats = (0..=MAX_FORMATS)
            .map(|i| ClipboardFormat {
                name: format!("fmt/{i}"),
                data: vec![1],
            })
            .collect();
        assert!(state.insert(ClipboardSnapshot { formats }).is_err());
    }

    #[test]
    fn clipboard_state_enforces_32_handle_cap() {
        let mut state = ClipboardState::new();
        let mut handles = Vec::new();
        for i in 0..MAX_CLIPBOARD_HANDLES {
            let h = state
                .insert(ClipboardSnapshot::from_utf8_text(&format!("item-{i}")))
                .unwrap();
            handles.push(h);
        }
        assert_eq!(state.len(), 32);

        let err = state
            .insert(ClipboardSnapshot::from_utf8_text("overflow"))
            .unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "too many clipboard handles; release unused handles"
        );

        state.release(&handles[0]).unwrap();
        assert_eq!(state.len(), 31);
        assert!(
            state
                .insert(ClipboardSnapshot::from_utf8_text("ok-again"))
                .is_ok()
        );
    }
}
