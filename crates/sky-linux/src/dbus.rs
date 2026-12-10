use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

/// Maximum D-Bus message size enforced by `sky_linux` (16 MiB).
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

pub const MSG_TYPE_METHOD_CALL: u8 = 1;
pub const MSG_TYPE_METHOD_RETURN: u8 = 2;
pub const MSG_TYPE_ERROR: u8 = 3;
pub const MSG_TYPE_SIGNAL: u8 = 4;

const HDR_PATH: u8 = 1;
const HDR_INTERFACE: u8 = 2;
const HDR_MEMBER: u8 = 3;
const HDR_ERROR_NAME: u8 = 4;
const HDR_REPLY_SERIAL: u8 = 5;
const HDR_DESTINATION: u8 = 6;
const HDR_SENDER: u8 = 7;
const HDR_SIGNATURE: u8 = 8;

/// Parsed Unix domain D-Bus transport endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbusAddress {
    UnixPath(String),
    UnixAbstract(Vec<u8>),
}

/// Percent-decode a D-Bus address parameter value (`%XX` hex escapes).
pub fn percent_decode(input: &str) -> Result<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                bail!("invalid percent escape in D-Bus address: {input}");
            }
            let hi = hex_nibble(bytes[i + 1])
                .ok_or_else(|| anyhow!("invalid hex digit in D-Bus address: {input}"))?;
            let lo = hex_nibble(bytes[i + 2])
                .ok_or_else(|| anyhow!("invalid hex digit in D-Bus address: {input}"))?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parse a `;`-separated D-Bus address string into candidate Unix endpoints.
pub fn parse_dbus_addresses(addr_str: &str) -> Result<Vec<DbusAddress>> {
    let mut out = Vec::new();
    for entry in addr_str.split(';') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((transport, params)) = entry.split_once(':') else {
            continue;
        };
        if transport != "unix" {
            continue;
        }
        for pair in params.split(',') {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            match k {
                "path" => {
                    let decoded = percent_decode(v)?;
                    let path = String::from_utf8(decoded)
                        .context("non-UTF-8 unix:path in D-Bus address")?;
                    out.push(DbusAddress::UnixPath(path));
                }
                "abstract" => {
                    let decoded = percent_decode(v)?;
                    out.push(DbusAddress::UnixAbstract(decoded));
                }
                _ => {}
            }
        }
    }
    if out.is_empty() {
        bail!("no supported unix D-Bus address found in: {addr_str}");
    }
    Ok(out)
}

/// Typed D-Bus value representation for marshaling and unmarshaling.
#[derive(Debug, Clone, PartialEq)]
pub enum DbusValue {
    Byte(u8),
    Bool(bool),
    Int16(i16),
    Uint16(u16),
    Int32(i32),
    Uint32(u32),
    Int64(i64),
    Uint64(u64),
    Double(f64),
    String(String),
    ObjectPath(String),
    Signature(String),
    Variant(Box<DbusValue>),
    Array(String, Vec<DbusValue>),
    Struct(Vec<DbusValue>),
    DictEntry(Box<DbusValue>, Box<DbusValue>),
}

impl DbusValue {
    pub fn signature(&self) -> String {
        match self {
            Self::Byte(_) => "y".to_string(),
            Self::Bool(_) => "b".to_string(),
            Self::Int16(_) => "n".to_string(),
            Self::Uint16(_) => "q".to_string(),
            Self::Int32(_) => "i".to_string(),
            Self::Uint32(_) => "u".to_string(),
            Self::Int64(_) => "x".to_string(),
            Self::Uint64(_) => "t".to_string(),
            Self::Double(_) => "d".to_string(),
            Self::String(_) => "s".to_string(),
            Self::ObjectPath(_) => "o".to_string(),
            Self::Signature(_) => "g".to_string(),
            Self::Variant(_) => "v".to_string(),
            Self::Array(elem_sig, _) => format!("a{elem_sig}"),
            Self::Struct(fields) => {
                let mut s = String::from("(");
                for f in fields {
                    s.push_str(&f.signature());
                }
                s.push(')');
                s
            }
            Self::DictEntry(k, v) => format!("{{{}{}}}", k.signature(), v.signature()),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) | Self::ObjectPath(s) | Self::Signature(s) => Some(s.as_str()),
            Self::Variant(inner) => inner.as_str(),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        match self {
            Self::Uint32(v) => Some(*v),
            Self::Int32(v) => u32::try_from(*v).ok(),
            Self::Variant(inner) => inner.as_u32(),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Int32(v) => Some(*v),
            Self::Uint32(v) => i32::try_from(*v).ok(),
            Self::Variant(inner) => inner.as_i32(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Double(v) => Some(*v),
            Self::Int32(v) => Some(f64::from(*v)),
            Self::Uint32(v) => Some(f64::from(*v)),
            Self::Variant(inner) => inner.as_f64(),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[DbusValue]> {
        match self {
            Self::Array(_, items) => Some(items.as_slice()),
            Self::Variant(inner) => inner.as_array(),
            _ => None,
        }
    }

    pub fn as_struct(&self) -> Option<&[DbusValue]> {
        match self {
            Self::Struct(fields) => Some(fields.as_slice()),
            Self::Variant(inner) => inner.as_struct(),
            _ => None,
        }
    }
}

fn pad_to(buf: &mut Vec<u8>, align: usize) {
    let rem = buf.len() % align;
    if rem != 0 {
        buf.resize(buf.len() + (align - rem), 0);
    }
}

fn sig_alignment(sig: &str) -> usize {
    match sig.as_bytes().first().copied() {
        Some(b'y' | b'g' | b'v') => 1,
        Some(b'n' | b'q') => 2,
        Some(b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h') => 4,
        Some(b'x' | b't' | b'd' | b'(' | b'{') => 8,
        _ => 1,
    }
}

/// Encode a `DbusValue` into little-endian D-Bus wire format.
pub fn marshal_value(val: &DbusValue, buf: &mut Vec<u8>) {
    match val {
        DbusValue::Byte(b) => buf.push(*b),
        DbusValue::Bool(b) => {
            pad_to(buf, 4);
            buf.extend_from_slice(&(u32::from(*b)).to_le_bytes());
        }
        DbusValue::Int16(v) => {
            pad_to(buf, 2);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        DbusValue::Uint16(v) => {
            pad_to(buf, 2);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        DbusValue::Int32(v) => {
            pad_to(buf, 4);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        DbusValue::Uint32(v) => {
            pad_to(buf, 4);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        DbusValue::Int64(v) => {
            pad_to(buf, 8);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        DbusValue::Uint64(v) => {
            pad_to(buf, 8);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        DbusValue::Double(v) => {
            pad_to(buf, 8);
            buf.extend_from_slice(&v.to_le_bytes());
        }
        DbusValue::String(s) | DbusValue::ObjectPath(s) => {
            pad_to(buf, 4);
            let bytes = s.as_bytes();
            buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            buf.extend_from_slice(bytes);
            buf.push(0);
        }
        DbusValue::Signature(s) => {
            let bytes = s.as_bytes();
            buf.push(bytes.len() as u8);
            buf.extend_from_slice(bytes);
            buf.push(0);
        }
        DbusValue::Variant(inner) => {
            let sig = inner.signature();
            marshal_value(&DbusValue::Signature(sig), buf);
            marshal_value(inner, buf);
        }
        DbusValue::Array(elem_sig, items) => {
            pad_to(buf, 4);
            let len_pos = buf.len();
            buf.extend_from_slice(&0u32.to_le_bytes());
            let elem_align = sig_alignment(elem_sig);
            pad_to(buf, elem_align);
            let start_pos = buf.len();
            for item in items {
                marshal_value(item, buf);
            }
            let byte_len = (buf.len() - start_pos) as u32;
            buf[len_pos..len_pos + 4].copy_from_slice(&byte_len.to_le_bytes());
        }
        DbusValue::Struct(fields) => {
            pad_to(buf, 8);
            for field in fields {
                marshal_value(field, buf);
            }
        }
        DbusValue::DictEntry(k, v) => {
            pad_to(buf, 8);
            marshal_value(k, buf);
            marshal_value(v, buf);
        }
    }
}

struct WireReader<'a> {
    data: &'a [u8],
    pos: usize,
    little_endian: bool,
}

impl<'a> WireReader<'a> {
    fn new(data: &'a [u8], little_endian: bool) -> Self {
        Self {
            data,
            pos: 0,
            little_endian,
        }
    }

    fn align(&mut self, align: usize) -> Result<()> {
        let rem = self.pos % align;
        if rem != 0 {
            let next = self.pos + (align - rem);
            if next > self.data.len() {
                bail!("unexpected EOF while aligning D-Bus buffer");
            }
            self.pos = next;
        }
        Ok(())
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.data.len() {
            bail!("unexpected EOF reading {n} bytes from D-Bus message");
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16> {
        self.align(2)?;
        let b: [u8; 2] = self.read_bytes(2)?.try_into().unwrap();
        Ok(if self.little_endian {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn read_i16(&mut self) -> Result<i16> {
        self.align(2)?;
        let b: [u8; 2] = self.read_bytes(2)?.try_into().unwrap();
        Ok(if self.little_endian {
            i16::from_le_bytes(b)
        } else {
            i16::from_be_bytes(b)
        })
    }

    fn read_u32(&mut self) -> Result<u32> {
        self.align(4)?;
        let b: [u8; 4] = self.read_bytes(4)?.try_into().unwrap();
        Ok(if self.little_endian {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    fn read_i32(&mut self) -> Result<i32> {
        self.align(4)?;
        let b: [u8; 4] = self.read_bytes(4)?.try_into().unwrap();
        Ok(if self.little_endian {
            i32::from_le_bytes(b)
        } else {
            i32::from_be_bytes(b)
        })
    }

    fn read_u64(&mut self) -> Result<u64> {
        self.align(8)?;
        let b: [u8; 8] = self.read_bytes(8)?.try_into().unwrap();
        Ok(if self.little_endian {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        })
    }

    fn read_i64(&mut self) -> Result<i64> {
        self.align(8)?;
        let b: [u8; 8] = self.read_bytes(8)?.try_into().unwrap();
        Ok(if self.little_endian {
            i64::from_le_bytes(b)
        } else {
            i64::from_be_bytes(b)
        })
    }

    fn read_f64(&mut self) -> Result<f64> {
        self.align(8)?;
        let b: [u8; 8] = self.read_bytes(8)?.try_into().unwrap();
        Ok(if self.little_endian {
            f64::from_le_bytes(b)
        } else {
            f64::from_be_bytes(b)
        })
    }

    fn read_string(&mut self) -> Result<String> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_bytes(len)?;
        let nul = self.read_u8()?;
        if nul != 0 {
            bail!("missing NUL terminator in D-Bus string");
        }
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_signature(&mut self) -> Result<String> {
        let len = self.read_u8()? as usize;
        let bytes = self.read_bytes(len)?;
        let nul = self.read_u8()?;
        if nul != 0 {
            bail!("missing NUL terminator in D-Bus signature");
        }
        Ok(String::from_utf8(bytes.to_vec()).context("invalid UTF-8 D-Bus signature")?)
    }

    fn read_value(&mut self, sig: &str) -> Result<(DbusValue, usize)> {
        let b = sig
            .as_bytes()
            .first()
            .copied()
            .ok_or_else(|| anyhow!("empty D-Bus type signature"))?;
        match b {
            b'y' => Ok((DbusValue::Byte(self.read_u8()?), 1)),
            b'b' => Ok((DbusValue::Bool(self.read_u32()? != 0), 1)),
            b'n' => Ok((DbusValue::Int16(self.read_i16()?), 1)),
            b'q' => Ok((DbusValue::Uint16(self.read_u16()?), 1)),
            b'i' => Ok((DbusValue::Int32(self.read_i32()?), 1)),
            b'u' | b'h' => Ok((DbusValue::Uint32(self.read_u32()?), 1)),
            b'x' => Ok((DbusValue::Int64(self.read_i64()?), 1)),
            b't' => Ok((DbusValue::Uint64(self.read_u64()?), 1)),
            b'd' => Ok((DbusValue::Double(self.read_f64()?), 1)),
            b's' => Ok((DbusValue::String(self.read_string()?), 1)),
            b'o' => Ok((DbusValue::ObjectPath(self.read_string()?), 1)),
            b'g' => Ok((DbusValue::Signature(self.read_signature()?), 1)),
            b'v' => {
                let inner_sig = self.read_signature()?;
                let (val, _) = self.read_value(&inner_sig)?;
                Ok((DbusValue::Variant(Box::new(val)), 1))
            }
            b'a' => {
                let elem_len = complete_type_len(&sig[1..])?;
                let elem_sig = &sig[1..1 + elem_len];
                let byte_len = self.read_u32()? as usize;
                self.align(sig_alignment(elem_sig))?;
                let end = self.pos + byte_len;
                if end > self.data.len() {
                    bail!("D-Bus array exceeds message boundary");
                }
                let mut items = Vec::new();
                while self.pos < end {
                    let (v, _) = self.read_value(elem_sig)?;
                    items.push(v);
                }
                if self.pos != end {
                    bail!("D-Bus array alignment mismatch");
                }
                Ok((DbusValue::Array(elem_sig.to_string(), items), 1 + elem_len))
            }
            b'(' => {
                let total = complete_type_len(sig)?;
                let inner = &sig[1..total - 1];
                self.align(8)?;
                let mut fields = Vec::new();
                let mut offset = 0;
                while offset < inner.len() {
                    let (v, consumed) = self.read_value(&inner[offset..])?;
                    fields.push(v);
                    offset += consumed;
                }
                Ok((DbusValue::Struct(fields), total))
            }
            b'{' => {
                let total = complete_type_len(sig)?;
                let inner = &sig[1..total - 1];
                self.align(8)?;
                let (k, k_len) = self.read_value(inner)?;
                let (v, _) = self.read_value(&inner[k_len..])?;
                Ok((DbusValue::DictEntry(Box::new(k), Box::new(v)), total))
            }
            other => bail!("unsupported D-Bus signature byte: {}", other as char),
        }
    }
}

fn complete_type_len(sig: &str) -> Result<usize> {
    let bytes = sig.as_bytes();
    let first = bytes
        .first()
        .copied()
        .ok_or_else(|| anyhow!("truncated D-Bus signature"))?;
    match first {
        b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g'
        | b'v' | b'h' => Ok(1),
        b'a' => Ok(1 + complete_type_len(&sig[1..])?),
        b'(' => {
            let mut i = 1;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            if depth != 0 {
                bail!("unterminated struct in D-Bus signature: {sig}");
            }
            Ok(i)
        }
        b'{' => {
            let mut i = 1;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            if depth != 0 {
                bail!("unterminated dict entry in D-Bus signature: {sig}");
            }
            Ok(i)
        }
        other => bail!("unknown D-Bus signature char: {}", other as char),
    }
}

/// Decoded D-Bus message.
#[derive(Debug, Clone)]
pub struct DbusMessage {
    pub msg_type: u8,
    pub serial: u32,
    pub reply_serial: Option<u32>,
    pub error_name: Option<String>,
    pub sender: Option<String>,
    pub signature: String,
    pub body: Vec<DbusValue>,
}

/// Build a little-endian D-Bus method call wire message.
pub fn encode_method_call(
    serial: u32,
    destination: Option<&str>,
    path: &str,
    interface: Option<&str>,
    member: &str,
    args: &[DbusValue],
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut sig = String::new();
    for arg in args {
        sig.push_str(&arg.signature());
        marshal_value(arg, &mut body);
    }

    let mut fields = Vec::new();
    fields.push(DbusValue::Struct(vec![
        DbusValue::Byte(HDR_PATH),
        DbusValue::Variant(Box::new(DbusValue::ObjectPath(path.to_string()))),
    ]));
    if let Some(iface) = interface {
        fields.push(DbusValue::Struct(vec![
            DbusValue::Byte(HDR_INTERFACE),
            DbusValue::Variant(Box::new(DbusValue::String(iface.to_string()))),
        ]));
    }
    fields.push(DbusValue::Struct(vec![
        DbusValue::Byte(HDR_MEMBER),
        DbusValue::Variant(Box::new(DbusValue::String(member.to_string()))),
    ]));
    if let Some(dest) = destination {
        fields.push(DbusValue::Struct(vec![
            DbusValue::Byte(HDR_DESTINATION),
            DbusValue::Variant(Box::new(DbusValue::String(dest.to_string()))),
        ]));
    }
    if !sig.is_empty() {
        fields.push(DbusValue::Struct(vec![
            DbusValue::Byte(HDR_SIGNATURE),
            DbusValue::Variant(Box::new(DbusValue::Signature(sig))),
        ]));
    }

    let mut msg = Vec::with_capacity(64 + body.len());
    msg.push(b'l'); // little-endian
    msg.push(MSG_TYPE_METHOD_CALL);
    msg.push(0); // flags
    msg.push(1); // protocol version
    msg.extend_from_slice(&(body.len() as u32).to_le_bytes());
    msg.extend_from_slice(&serial.to_le_bytes());

    let fields_array = DbusValue::Array("(yv)".to_string(), fields);
    marshal_value(&fields_array, &mut msg);
    pad_to(&mut msg, 8);
    msg.extend_from_slice(&body);

    if msg.len() > MAX_MESSAGE_BYTES {
        bail!("D-Bus message exceeds 16 MiB limit ({} bytes)", msg.len());
    }
    Ok(msg)
}

/// Decode a complete D-Bus message from raw bytes.
pub fn decode_message(bytes: &[u8]) -> Result<DbusMessage> {
    if bytes.len() < 16 {
        bail!("D-Bus message too short ({} bytes)", bytes.len());
    }
    if bytes.len() > MAX_MESSAGE_BYTES {
        bail!("D-Bus message exceeds 16 MiB limit ({} bytes)", bytes.len());
    }
    let little_endian = match bytes[0] {
        b'l' => true,
        b'B' => false,
        other => bail!("invalid D-Bus endianness marker: {other}"),
    };
    let msg_type = bytes[1];
    let mut reader = WireReader::new(bytes, little_endian);
    reader.pos = 4;
    let body_len = reader.read_u32()? as usize;
    let serial = reader.read_u32()?;
    let (hdr_val, _) = reader.read_value("a(yv)")?;
    reader.align(8)?;
    let body_start = reader.pos;
    if body_start + body_len > bytes.len() {
        bail!("D-Bus body length exceeds packet size");
    }

    let mut reply_serial = None;
    let mut error_name = None;
    let mut sender = None;
    let mut signature = String::new();

    if let Some(items) = hdr_val.as_array() {
        for item in items {
            if let Some(fields) = item.as_struct()
                && fields.len() == 2
                && let DbusValue::Byte(code) = fields[0]
            {
                match code {
                    HDR_REPLY_SERIAL => reply_serial = fields[1].as_u32(),
                    HDR_ERROR_NAME => error_name = fields[1].as_str().map(str::to_string),
                    HDR_SENDER => sender = fields[1].as_str().map(str::to_string),
                    HDR_SIGNATURE => {
                        if let Some(s) = fields[1].as_str() {
                            signature = s.to_string();
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let mut body_reader = WireReader::new(&bytes[body_start..body_start + body_len], little_endian);
    let mut body = Vec::new();
    let mut sig_offset = 0;
    while sig_offset < signature.len() {
        let (val, consumed) = body_reader.read_value(&signature[sig_offset..])?;
        body.push(val);
        sig_offset += consumed;
    }

    Ok(DbusMessage {
        msg_type,
        serial,
        reply_serial,
        error_name,
        sender,
        signature,
        body,
    })
}

/// Pure-Rust synchronous D-Bus client over Unix path and Linux abstract sockets.
pub struct DbusConnection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_serial: u32,
    unique_name: String,
    timeout: Duration,
}

impl DbusConnection {
    /// Connect to a D-Bus address string (supports `unix:path=...` and `unix:abstract=...`).
    pub fn connect(addr_str: &str, timeout: Duration) -> Result<Self> {
        let candidates = parse_dbus_addresses(addr_str)?;
        let mut last_err = None;
        for addr in candidates {
            match connect_unix_address(&addr) {
                Ok(stream) => {
                    return Self::from_stream(stream, timeout);
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("failed to connect to D-Bus: {addr_str}")))
    }

    /// Connect to the session bus via `DBUS_SESSION_BUS_ADDRESS` or `$XDG_RUNTIME_DIR/bus`.
    pub fn connect_session(timeout: Duration) -> Result<Self> {
        if let Ok(addr) = env::var("DBUS_SESSION_BUS_ADDRESS")
            && !addr.is_empty()
        {
            return Self::connect(&addr, timeout);
        }
        if let Ok(runtime_dir) = env::var("XDG_RUNTIME_DIR")
            && !runtime_dir.is_empty()
        {
            let addr = format!("unix:path={runtime_dir}/bus");
            return Self::connect(&addr, timeout);
        }
        bail!("neither DBUS_SESSION_BUS_ADDRESS nor XDG_RUNTIME_DIR is set")
    }

    /// Connect to the AT-SPI2 accessibility bus via `AT_SPI_BUS` or `org.a11y.Bus.GetAddress()`.
    pub fn connect_at_spi(timeout: Duration) -> Result<Self> {
        if let Ok(addr) = env::var("AT_SPI_BUS")
            && !addr.is_empty()
        {
            return Self::connect(&addr, timeout);
        }
        let mut session = Self::connect_session(timeout)
            .context("failed to connect to session D-Bus for AT-SPI2 discovery")?;
        let reply = session
            .call_method(
                "org.a11y.Bus",
                "/org/a11y/bus",
                "org.a11y.Bus",
                "GetAddress",
                &[],
            )
            .context("org.a11y.Bus.GetAddress failed")?;
        let addr = reply
            .first()
            .and_then(DbusValue::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("org.a11y.Bus.GetAddress returned empty address"))?;
        Self::connect(addr, timeout)
    }

    fn from_stream(stream: UnixStream, timeout: Duration) -> Result<Self> {
        stream.set_read_timeout(Some(timeout)).ok();
        stream.set_write_timeout(Some(timeout)).ok();
        let writer = stream
            .try_clone()
            .context("failed to clone D-Bus UnixStream")?;
        let mut reader = BufReader::new(stream);
        let mut writer = writer;

        perform_sasl_external(&mut reader, &mut writer)?;

        let mut conn = Self {
            reader,
            writer,
            next_serial: 1,
            unique_name: String::new(),
            timeout,
        };

        let hello_reply = conn
            .call_method(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "Hello",
                &[],
            )
            .context("D-Bus Hello() failed")?;
        conn.unique_name = hello_reply
            .first()
            .and_then(DbusValue::as_str)
            .unwrap_or_default()
            .to_string();

        Ok(conn)
    }

    pub fn unique_name(&self) -> &str {
        &self.unique_name
    }

    /// Invoke a D-Bus method and wait for the matching reply serial.
    pub fn call_method(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        args: &[DbusValue],
    ) -> Result<Vec<DbusValue>> {
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);

        let wire = encode_method_call(
            serial,
            Some(destination),
            path,
            Some(interface),
            member,
            args,
        )?;
        self.writer
            .write_all(&wire)
            .context("failed to write D-Bus method call")?;
        self.writer.flush().context("failed to flush D-Bus socket")?;

        let deadline = Instant::now() + self.timeout;
        loop {
            if Instant::now() > deadline {
                bail!("D-Bus call {interface}.{member} timed out");
            }
            let msg = self.read_message()?;
            if msg.reply_serial == Some(serial) {
                match msg.msg_type {
                    MSG_TYPE_METHOD_RETURN => return Ok(msg.body),
                    MSG_TYPE_ERROR => {
                        let name = msg.error_name.unwrap_or_else(|| "DBus.Error".to_string());
                        let detail = msg
                            .body
                            .first()
                            .and_then(DbusValue::as_str)
                            .unwrap_or("");
                        if detail.is_empty() {
                            bail!("D-Bus error {name} calling {interface}.{member}");
                        } else {
                            bail!("D-Bus error {name} calling {interface}.{member}: {detail}");
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Helper for `org.freedesktop.DBus.Properties.Get`.
    pub fn get_property(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        property: &str,
    ) -> Result<DbusValue> {
        let reply = self.call_method(
            destination,
            path,
            "org.freedesktop.DBus.Properties",
            "Get",
            &[
                DbusValue::String(interface.to_string()),
                DbusValue::String(property.to_string()),
            ],
        )?;
        reply
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("empty reply for property {interface}.{property}"))
    }

    fn read_message(&mut self) -> Result<DbusMessage> {
        let mut fixed = [0u8; 16];
        self.reader
            .read_exact(&mut fixed)
            .context("failed to read D-Bus message header")?;

        let little_endian = match fixed[0] {
            b'l' => true,
            b'B' => false,
            other => bail!("invalid D-Bus endian byte: {other}"),
        };
        let body_len = if little_endian {
            u32::from_le_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]) as usize
        } else {
            u32::from_be_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]) as usize
        };
        let fields_len = if little_endian {
            u32::from_le_bytes([fixed[12], fixed[13], fixed[14], fixed[15]]) as usize
        } else {
            u32::from_be_bytes([fixed[12], fixed[13], fixed[14], fixed[15]]) as usize
        };

        let header_unpadded = 16usize
            .checked_add(fields_len)
            .ok_or_else(|| anyhow!("D-Bus header size overflow"))?;
        let header_padded = (header_unpadded + 7) & !7;
        let total_len = header_padded
            .checked_add(body_len)
            .ok_or_else(|| anyhow!("D-Bus total message size overflow"))?;

        if total_len > MAX_MESSAGE_BYTES {
            bail!("D-Bus message exceeds 16 MiB limit ({total_len} bytes)");
        }

        let mut raw = vec![0u8; total_len];
        raw[..16].copy_from_slice(&fixed);
        self.reader
            .read_exact(&mut raw[16..])
            .context("failed to read D-Bus message body")?;

        decode_message(&raw)
    }
}

fn connect_unix_address(addr: &DbusAddress) -> Result<UnixStream> {
    match addr {
        DbusAddress::UnixPath(path) => {
            UnixStream::connect(path).with_context(|| format!("failed to connect unix:path={path}"))
        }
        DbusAddress::UnixAbstract(name) => {
            let sock_addr = SocketAddr::from_abstract_name(name)
                .context("failed to construct Linux abstract socket address")?;
            UnixStream::connect_addr(&sock_addr)
                .context("failed to connect to Linux abstract D-Bus socket")
        }
    }
}

fn current_uid() -> u32 {
    std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(1000)
}

fn hex_encode_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn perform_sasl_external(
    reader: &mut BufReader<UnixStream>,
    writer: &mut UnixStream,
) -> Result<()> {
    let uid_str = current_uid().to_string();
    let uid_hex = hex_encode_ascii(&uid_str);
    let auth_cmd = format!("\0AUTH EXTERNAL {uid_hex}\r\n");
    writer
        .write_all(auth_cmd.as_bytes())
        .context("failed to send SASL EXTERNAL auth")?;
    writer.flush()?;

    let mut line = String::new();
    reader
        .read_line(&mut line)
        .context("failed to read SASL auth reply")?;
    if !line.starts_with("OK ") {
        // Fallback: some D-Bus daemons accept empty EXTERNAL challenge
        writer.write_all(b"AUTH EXTERNAL\r\n")?;
        writer.flush()?;
        line.clear();
        reader.read_line(&mut line)?;
        if !line.starts_with("OK ") {
            bail!("D-Bus SASL EXTERNAL authentication failed: {}", line.trim());
        }
    }

    writer
        .write_all(b"BEGIN\r\n")
        .context("failed to send SASL BEGIN")?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_dbus_addresses_handles_path_abstract_and_percent_encoding() {
        let addrs = parse_dbus_addresses(
            "unix:path=/run/user/1000/bus;unix:abstract=/tmp/dbus-abc%20123,guid=deadbeef",
        )
        .unwrap();
        assert_eq!(
            addrs,
            vec![
                DbusAddress::UnixPath("/run/user/1000/bus".to_string()),
                DbusAddress::UnixAbstract(b"/tmp/dbus-abc 123".to_vec()),
            ]
        );
    }

    #[test]
    fn encode_and_decode_method_call_roundtrip() {
        let args = vec![
            DbusValue::String("hello".to_string()),
            DbusValue::Uint32(42),
            DbusValue::Array(
                "u".to_string(),
                vec![DbusValue::Uint32(1), DbusValue::Uint32(2)],
            ),
            DbusValue::Struct(vec![
                DbusValue::String(":1.42".to_string()),
                DbusValue::ObjectPath("/org/a11y/atspi/accessible/root".to_string()),
            ]),
        ];
        let wire = encode_method_call(
            7,
            Some("org.a11y.atspi.Registry"),
            "/org/a11y/atspi/accessible/root",
            Some("org.a11y.atspi.Accessible"),
            "GetChildren",
            &args,
        )
        .unwrap();

        let decoded = decode_message(&wire).unwrap();
        assert_eq!(decoded.msg_type, MSG_TYPE_METHOD_CALL);
        assert_eq!(decoded.serial, 7);
        assert_eq!(decoded.signature, "suau(so)");
        assert_eq!(decoded.body, args);
    }

    #[test]
    fn hex_encode_uid_matches_dbus_sasl_spec() {
        assert_eq!(hex_encode_ascii("1000"), "31303030");
        assert_eq!(hex_encode_ascii("0"), "30");
    }

    #[test]
    fn decode_rejects_oversized_messages() {
        // Construct fake header claiming huge body
        let mut raw = vec![0u8; 16];
        raw[0] = b'l';
        raw[1] = MSG_TYPE_METHOD_RETURN;
        raw[3] = 1;
        raw[4..8].copy_from_slice(&(u32::MAX).to_le_bytes());
        assert!(decode_message(&raw).is_err());
    }
}
