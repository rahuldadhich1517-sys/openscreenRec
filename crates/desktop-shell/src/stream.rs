use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default lifetime of a read-only stream ticket (in seconds).
pub const DEFAULT_STREAM_TICKET_TTL_SECS: u64 = 120;

/// Maximum number of `GET`/`HEAD` authorizations allowed per ticket within its TTL
/// (sufficient for HTML5 `<video>` seeking while bounding total reuse).
pub const DEFAULT_MAX_TICKET_USES: u32 = 1024;

/// Maximum concurrent tickets held in memory to prevent unbounded growth.
const MAX_ACTIVE_TICKETS: usize = 64;

/// Fixed chunk size (64 KiB) used for bounded streaming from disk.
pub const STREAM_CHUNK_BYTES: usize = 64 * 1024;

const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(
        hAlgorithm: *mut core::ffi::c_void,
        pbBuffer: *mut u8,
        cbBuffer: u32,
        dwFlags: u32,
    ) -> i32;
}

pub type RandomBytesFn = fn(&mut [u8]) -> Result<(), i32>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TicketGenerationError {
    pub status: i32,
}

impl fmt::Display for TicketGenerationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CSPRNG failure (NTSTATUS 0x{:08x})", self.status as u32)
    }
}

impl std::error::Error for TicketGenerationError {}

#[derive(Clone, PartialEq, Eq)]
pub struct IssuedStreamTicket {
    pub ticket: String,
    pub expires_in_secs: u64,
}

impl fmt::Debug for IssuedStreamTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedStreamTicket")
            .field("ticket", &"<redacted>")
            .field("expires_in_secs", &self.expires_in_secs)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketRejectReason {
    MissingOrInvalid,
    Expired,
    Exhausted,
    RecordingMismatch,
}

#[derive(Debug, Clone)]
struct TicketEntry {
    recording_id: String,
    expires_at: Instant,
    issued_at: Instant,
    remaining_uses: u32,
}

/// In-memory registry of short-lived, read-only tickets bound to specific recording IDs.
pub struct StreamTicketRegistry {
    ttl: Duration,
    max_uses: u32,
    rng: RandomBytesFn,
    entries: Mutex<HashMap<String, TicketEntry>>,
}

impl Default for StreamTicketRegistry {
    fn default() -> Self {
        Self::new(Duration::from_secs(DEFAULT_STREAM_TICKET_TTL_SECS))
    }
}

impl StreamTicketRegistry {
    pub fn new(ttl: Duration) -> Self {
        Self::with_limits(ttl, DEFAULT_MAX_TICKET_USES)
    }

    pub fn with_limits(ttl: Duration, max_uses: u32) -> Self {
        Self::with_limits_and_rng(ttl, max_uses, system_csprng_bytes)
    }

    pub fn with_limits_and_rng(ttl: Duration, max_uses: u32, rng: RandomBytesFn) -> Self {
        Self {
            ttl,
            max_uses: max_uses.max(1),
            rng,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Issue a new unpredictable ticket bound exclusively to `recording_id`.
    pub fn issue(&self, recording_id: &str) -> Result<IssuedStreamTicket, TicketGenerationError> {
        self.issue_with_ttl(recording_id, self.ttl)
    }

    /// Issue a new unpredictable ticket with an explicit TTL (useful for expiry bounds/tests).
    pub fn issue_with_ttl(
        &self,
        recording_id: &str,
        ttl: Duration,
    ) -> Result<IssuedStreamTicket, TicketGenerationError> {
        let ticket = generate_unpredictable_ticket_with(self.rng)?;
        let now = Instant::now();

        let mut map = self.entries.lock().unwrap();
        // Purge expired or exhausted entries opportunistically
        map.retain(|_, v| v.expires_at > now && v.remaining_uses > 0);

        // Bound registry size by evicting the oldest ticket if full
        while map.len() >= MAX_ACTIVE_TICKETS {
            if let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, v)| v.issued_at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
            } else {
                break;
            }
        }

        map.insert(
            ticket.clone(),
            TicketEntry {
                recording_id: recording_id.to_string(),
                expires_at: now + ttl,
                issued_at: now,
                remaining_uses: self.max_uses,
            },
        );

        Ok(IssuedStreamTicket {
            ticket,
            expires_in_secs: ttl.as_secs().max(1),
        })
    }

    /// Validate a ticket for read-only streaming of `recording_id` and decrement its bounded
    /// reuse budget (HTML5 `<video>` performs multiple Range requests across playback/seeking).
    pub fn authorize(&self, ticket: &str, recording_id: &str) -> Result<(), TicketRejectReason> {
        if ticket.len() != 64 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(TicketRejectReason::MissingOrInvalid);
        }

        let now = Instant::now();
        let mut map = self.entries.lock().unwrap();

        // Find matching entry using constant-time byte equality across candidate keys
        let mut matched_key: Option<String> = None;
        for key in map.keys() {
            if constant_time_eq(key.as_bytes(), ticket.as_bytes()) {
                matched_key = Some(key.clone());
            }
        }

        let Some(key) = matched_key else {
            return Err(TicketRejectReason::MissingOrInvalid);
        };

        let is_expired = map
            .get(&key)
            .map(|e| e.expires_at <= now)
            .unwrap_or(true);
        if is_expired {
            map.remove(&key);
            return Err(TicketRejectReason::Expired);
        }

        let bound_match = map
            .get(&key)
            .map(|e| e.recording_id == recording_id)
            .unwrap_or(false);
        if !bound_match {
            return Err(TicketRejectReason::RecordingMismatch);
        }

        let Some(entry) = map.get_mut(&key) else {
            return Err(TicketRejectReason::MissingOrInvalid);
        };
        if entry.remaining_uses == 0 {
            map.remove(&key);
            return Err(TicketRejectReason::Exhausted);
        }
        entry.remaining_uses -= 1;

        Ok(())
    }

    /// Revoke all active tickets bound to a specific recording (e.g., on rename or delete).
    pub fn invalidate_for_recording(&self, recording_id: &str) {
        let mut map = self.entries.lock().unwrap();
        map.retain(|_, v| v.recording_id != recording_id);
    }

    /// Revoke all active tickets (e.g., when closing the UI window).
    pub fn clear_all(&self) {
        let mut map = self.entries.lock().unwrap();
        map.clear();
    }

    pub fn active_count(&self) -> usize {
        let now = Instant::now();
        let mut map = self.entries.lock().unwrap();
        map.retain(|_, v| v.expires_at > now && v.remaining_uses > 0);
        map.len()
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn system_csprng_bytes(buf: &mut [u8]) -> Result<(), i32> {
    let len = u32::try_from(buf.len()).map_err(|_| -1)?;
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(status)
    }
}

fn generate_unpredictable_ticket_with(rng: RandomBytesFn) -> Result<String, TicketGenerationError> {
    let mut random_bytes = [0u8; 32];
    rng(&mut random_bytes).map_err(|status| TicketGenerationError { status })?;

    let mut out = String::with_capacity(64);
    for b in random_bytes {
        out.push_str(&format!("{:02x}", b));
    }
    Ok(out)
}

pub fn generate_unpredictable_ticket() -> Result<String, TicketGenerationError> {
    generate_unpredictable_ticket_with(system_csprng_bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRangeOutcome {
    /// Serve complete file (HTTP 200 OK). Also used as deterministic RFC 9110 fallback
    /// for syntactically valid multi-range requests (`Range: bytes=a-b, c-d`).
    Full,
    /// Serve single contiguous inclusive byte range `[start, end]` (HTTP 206 Partial Content).
    Single { start: u64, end: u64 },
    /// Range header is malformed, overflows, starts past EOF, or targets an empty file (HTTP 416).
    Unsatisfiable,
}

/// Parse an HTTP `Range` header against `file_len`.
///
/// Multi-range policy: if a client sends syntactically valid comma-separated ranges
/// (`bytes=0-10, 20-30`) against a non-empty file, this server deterministically
/// ignores the multi-range header and returns `ByteRangeOutcome::Full` (`200 OK`,
/// per RFC 9110 section 14.2) rather than emitting `multipart/byteranges`. Malformed
/// syntax, `u64` integer overflow, negative/empty specs, empty files, or out-of-bounds
/// offsets always return `ByteRangeOutcome::Unsatisfiable` (`416 Range Not Satisfiable`).
pub fn parse_range_header(range_header: Option<&str>, file_len: u64) -> ByteRangeOutcome {
    let Some(raw) = range_header else {
        return ByteRangeOutcome::Full;
    };

    let trimmed = raw.trim();
    if !trimmed.is_ascii() || trimmed.len() < 6 || !trimmed[..6].eq_ignore_ascii_case("bytes=") {
        return ByteRangeOutcome::Unsatisfiable;
    }

    let spec = trimmed[6..].trim();
    if spec.is_empty() {
        return ByteRangeOutcome::Unsatisfiable;
    }

    if file_len == 0 {
        return ByteRangeOutcome::Unsatisfiable;
    }

    if spec.contains(',') {
        let mut all_valid = true;
        let mut part_count = 0usize;
        for part in spec.split(',') {
            part_count += 1;
            if !is_syntactically_valid_range_part(part.trim()) {
                all_valid = false;
                break;
            }
        }
        return if all_valid && part_count > 1 {
            ByteRangeOutcome::Full
        } else {
            ByteRangeOutcome::Unsatisfiable
        };
    }

    parse_single_range_part(spec, file_len)
}

fn is_valid_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_syntactically_valid_range_part(part: &str) -> bool {
    let Some((start_s, end_s)) = part.split_once('-') else {
        return false;
    };
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() && end_s.is_empty() {
        return false;
    }
    if start_s.is_empty() {
        return end_s.parse::<u64>().map(|v| v > 0).unwrap_or(false) && is_valid_digits(end_s);
    }
    if end_s.is_empty() {
        return is_valid_digits(start_s) && start_s.parse::<u64>().is_ok();
    }
    if !is_valid_digits(start_s) || !is_valid_digits(end_s) {
        return false;
    }
    match (start_s.parse::<u64>(), end_s.parse::<u64>()) {
        (Ok(s), Ok(e)) => s <= e,
        _ => false,
    }
}

fn parse_single_range_part(part: &str, file_len: u64) -> ByteRangeOutcome {
    let Some((start_s, end_s)) = part.split_once('-') else {
        return ByteRangeOutcome::Unsatisfiable;
    };
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() && end_s.is_empty() {
        return ByteRangeOutcome::Unsatisfiable;
    }

    // Suffix range: bytes=-<suffix_len>
    if start_s.is_empty() {
        if !is_valid_digits(end_s) {
            return ByteRangeOutcome::Unsatisfiable;
        }
        let Ok(suffix_len) = end_s.parse::<u64>() else {
            return ByteRangeOutcome::Unsatisfiable;
        };
        if suffix_len == 0 {
            return ByteRangeOutcome::Unsatisfiable;
        }
        let start = file_len.saturating_sub(suffix_len);
        return ByteRangeOutcome::Single {
            start,
            end: file_len - 1,
        };
    }

    // Open-ended range: bytes=<start>-
    if end_s.is_empty() {
        if !is_valid_digits(start_s) {
            return ByteRangeOutcome::Unsatisfiable;
        }
        let Ok(start) = start_s.parse::<u64>() else {
            return ByteRangeOutcome::Unsatisfiable;
        };
        if start >= file_len {
            return ByteRangeOutcome::Unsatisfiable;
        }
        return ByteRangeOutcome::Single {
            start,
            end: file_len - 1,
        };
    }

    // Closed range: bytes=<start>-<end>
    if !is_valid_digits(start_s) || !is_valid_digits(end_s) {
        return ByteRangeOutcome::Unsatisfiable;
    }
    let (Ok(start), Ok(raw_end)) = (start_s.parse::<u64>(), end_s.parse::<u64>()) else {
        return ByteRangeOutcome::Unsatisfiable;
    };
    if start > raw_end || start >= file_len {
        return ByteRangeOutcome::Unsatisfiable;
    }

    ByteRangeOutcome::Single {
        start,
        end: raw_end.min(file_len - 1),
    }
}

/// Write a `GET` or `HEAD` video stream response using bounded `STREAM_CHUNK_BYTES` file reads.
pub fn write_mp4_stream_response(
    stream: &mut TcpStream,
    file: &mut File,
    file_len: u64,
    range_header: Option<&str>,
    is_head: bool,
) -> std::io::Result<()> {
    let outcome = parse_range_header(range_header, file_len);
    let base_security_headers = concat!(
        "Accept-Ranges: bytes\r\n",
        "Cache-Control: no-store\r\n",
        "Referrer-Policy: no-referrer\r\n",
        "X-Content-Type-Options: nosniff\r\n",
        "Connection: close\r\n",
    );

    match outcome {
        ByteRangeOutcome::Unsatisfiable => {
            let hdr = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\n{}\r\n",
                file_len, base_security_headers
            );
            stream.write_all(hdr.as_bytes())
        }
        ByteRangeOutcome::Full => {
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\n{}\r\n",
                file_len, base_security_headers
            );
            stream.write_all(hdr.as_bytes())?;
            if is_head || file_len == 0 {
                return Ok(());
            }
            stream_file_slice(stream, file, 0, file_len)
        }
        ByteRangeOutcome::Single { start, end } => {
            let content_len = (end - start) + 1;
            let hdr = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\n{}\r\n",
                content_len, start, end, file_len, base_security_headers
            );
            stream.write_all(hdr.as_bytes())?;
            if is_head {
                return Ok(());
            }
            stream_file_slice(stream, file, start, content_len)
        }
    }
}

fn stream_file_slice(
    stream: &mut TcpStream,
    file: &mut File,
    start: u64,
    mut remaining: u64,
) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = file.read(&mut buf[..to_read])?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ticket_issuance_binding_reuse_and_revocation() {
        let reg = StreamTicketRegistry::new(Duration::from_secs(60));
        let t1 = reg.issue("rec_a.mp4").unwrap();
        let t2 = reg.issue("rec_b.mp4").unwrap();

        assert_eq!(t1.ticket.len(), 64);
        assert!(t1.ticket.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_ne!(t1.ticket, t2.ticket);

        // Reusable across repeated Range requests for bound recording ID
        assert_eq!(reg.authorize(&t1.ticket, "rec_a.mp4"), Ok(()));
        assert_eq!(reg.authorize(&t1.ticket, "rec_a.mp4"), Ok(()));

        // Bound to single recording ID only
        assert_eq!(
            reg.authorize(&t1.ticket, "rec_b.mp4"),
            Err(TicketRejectReason::RecordingMismatch)
        );
        assert_eq!(
            reg.authorize(&t2.ticket, "rec_a.mp4"),
            Err(TicketRejectReason::RecordingMismatch)
        );

        // Invalid formats or unknown ticket fail closed
        assert_eq!(
            reg.authorize("short", "rec_a.mp4"),
            Err(TicketRejectReason::MissingOrInvalid)
        );
        assert_eq!(
            reg.authorize(&"0".repeat(64), "rec_a.mp4"),
            Err(TicketRejectReason::MissingOrInvalid)
        );

        // Revocation for deleted/renamed recording removes only matching tickets
        reg.invalidate_for_recording("rec_a.mp4");
        assert_eq!(
            reg.authorize(&t1.ticket, "rec_a.mp4"),
            Err(TicketRejectReason::MissingOrInvalid)
        );
        assert_eq!(reg.authorize(&t2.ticket, "rec_b.mp4"), Ok(()));

        reg.clear_all();
        assert_eq!(
            reg.authorize(&t2.ticket, "rec_b.mp4"),
            Err(TicketRejectReason::MissingOrInvalid)
        );
    }

    #[test]
    fn test_ticket_expiry_and_bounded_capacity() {
        let reg = StreamTicketRegistry::new(Duration::from_millis(40));
        let t = reg.issue("clip.mp4").unwrap();
        assert_eq!(reg.authorize(&t.ticket, "clip.mp4"), Ok(()));
        std::thread::sleep(Duration::from_millis(65));
        assert_eq!(
            reg.authorize(&t.ticket, "clip.mp4"),
            Err(TicketRejectReason::Expired)
        );
        // Subsequent check finds it evicted
        assert_eq!(
            reg.authorize(&t.ticket, "clip.mp4"),
            Err(TicketRejectReason::MissingOrInvalid)
        );

        let bounded = StreamTicketRegistry::new(Duration::from_secs(60));
        let mut issued = Vec::new();
        for i in 0..80 {
            issued.push(bounded.issue(&format!("r_{}.mp4", i)).unwrap());
        }
        assert_eq!(bounded.active_count(), MAX_ACTIVE_TICKETS);
        // Earliest tickets should have been evicted while latest remain valid
        assert_eq!(
            bounded.authorize(&issued[0].ticket, "r_0.mp4"),
            Err(TicketRejectReason::MissingOrInvalid)
        );
        assert_eq!(
            bounded.authorize(&issued[79].ticket, "r_79.mp4"),
            Ok(())
        );
    }

    #[test]
    fn test_parse_range_header_cases() {
        // Full response when no Range header
        assert_eq!(parse_range_header(None, 1000), ByteRangeOutcome::Full);
        assert_eq!(parse_range_header(None, 0), ByteRangeOutcome::Full);

        // Single closed ranges
        assert_eq!(
            parse_range_header(Some("bytes=0-0"), 1000),
            ByteRangeOutcome::Single { start: 0, end: 0 }
        );
        assert_eq!(
            parse_range_header(Some("bytes=100-499"), 1000),
            ByteRangeOutcome::Single {
                start: 100,
                end: 499
            }
        );
        // End clamped to EOF
        assert_eq!(
            parse_range_header(Some("bytes=900-5000"), 1000),
            ByteRangeOutcome::Single {
                start: 900,
                end: 999
            }
        );

        // Open-ended range
        assert_eq!(
            parse_range_header(Some("bytes=950-"), 1000),
            ByteRangeOutcome::Single {
                start: 950,
                end: 999
            }
        );

        // Suffix range (e.g., reading EOF moov atom)
        assert_eq!(
            parse_range_header(Some("bytes=-256"), 1000),
            ByteRangeOutcome::Single {
                start: 744,
                end: 999
            }
        );
        assert_eq!(
            parse_range_header(Some("bytes=-5000"), 1000),
            ByteRangeOutcome::Single { start: 0, end: 999 }
        );

        // Multi-range deterministic fallback to Full (200 OK)
        assert_eq!(
            parse_range_header(Some("bytes=0-99, 200-299"), 1000),
            ByteRangeOutcome::Full
        );

        // Unsatisfiable: zero-length file, out of bounds, inverted, overflow, malformed
        assert_eq!(
            parse_range_header(Some("bytes=0-0"), 0),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=1000-"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=500-400"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=-0"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=-"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=999999999999999999999999-"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-999999999999999999999999"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("items=0-10"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=abc-def"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-10, bad"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-10,"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-10, 20-10"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        // Non-ASCII UTF-8 Range headers must fail cleanly without panicking
        assert_eq!(
            parse_range_header(Some("ééabc=0-10"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-é"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        // u64::MAX boundary & overflow cases
        assert_eq!(
            parse_range_header(Some("bytes=18446744073709551615-"), 1000),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-18446744073709551615"), 1000),
            ByteRangeOutcome::Single { start: 0, end: 999 }
        );
        assert_eq!(
            parse_range_header(Some("bytes=-18446744073709551615"), 1000),
            ByteRangeOutcome::Single { start: 0, end: 999 }
        );
        // Single-byte file boundary
        assert_eq!(
            parse_range_header(Some("bytes=0-0"), 1),
            ByteRangeOutcome::Single { start: 0, end: 0 }
        );
        assert_eq!(
            parse_range_header(Some("bytes=1-"), 1),
            ByteRangeOutcome::Unsatisfiable
        );
    }

    #[test]
    fn test_ticket_bounded_reuse_and_redacted_debug() {
        let reg = StreamTicketRegistry::with_limits(Duration::from_secs(60), 3);
        let issued = reg.issue("clip.mp4").unwrap();
        let dbg = format!("{:?}", issued);
        assert!(!dbg.contains(&issued.ticket));
        assert!(dbg.contains("<redacted>"));

        assert_eq!(reg.authorize(&issued.ticket, "clip.mp4"), Ok(()));
        assert_eq!(reg.authorize(&issued.ticket, "clip.mp4"), Ok(()));
        assert_eq!(reg.authorize(&issued.ticket, "clip.mp4"), Ok(()));
        assert_eq!(
            reg.authorize(&issued.ticket, "clip.mp4"),
            Err(TicketRejectReason::Exhausted)
        );
        assert_eq!(
            reg.authorize(&issued.ticket, "clip.mp4"),
            Err(TicketRejectReason::MissingOrInvalid)
        );
        assert_eq!(reg.active_count(), 0);
    }

    #[test]
    fn test_csprng_success_produces_64_hex_ticket() {
        let ticket = generate_unpredictable_ticket().expect("OS CSPRNG should succeed");
        assert_eq!(ticket.len(), 64);
        assert!(ticket
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    }

    #[test]
    fn test_csprng_failure_prevents_issuance_and_preserves_active_count() {
        fn failing_rng(_buf: &mut [u8]) -> Result<(), i32> {
            Err(-1073741823) // STATUS_UNSUCCESSFUL (0xC0000001)
        }

        let reg = StreamTicketRegistry::with_limits_and_rng(
            Duration::from_secs(60),
            DEFAULT_MAX_TICKET_USES,
            failing_rng,
        );
        assert_eq!(reg.active_count(), 0);

        let err = reg
            .issue("clip_a.mp4")
            .expect_err("CSPRNG failure must refuse to issue a ticket");
        assert_eq!(err, TicketGenerationError { status: -1073741823 });
        assert_eq!(err.to_string(), "CSPRNG failure (NTSTATUS 0xc0000001)");
        assert_eq!(reg.active_count(), 0);

        // Even with an existing valid ticket in the registry, subsequent CSPRNG failure
        // must neither register a new ticket nor evict/alter the active count.
        fn succeeding_then_failing_rng(buf: &mut [u8]) -> Result<(), i32> {
            static CALLS: std::sync::atomic::AtomicUsize =
                std::sync::atomic::AtomicUsize::new(0);
            if CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                system_csprng_bytes(buf)
            } else {
                Err(-1073741823)
            }
        }

        let reg2 = StreamTicketRegistry::with_limits_and_rng(
            Duration::from_secs(60),
            DEFAULT_MAX_TICKET_USES,
            succeeding_then_failing_rng,
        );
        let ok_ticket = reg2.issue("clip_a.mp4").unwrap();
        assert_eq!(reg2.active_count(), 1);
        assert!(reg2.issue("clip_b.mp4").is_err());
        assert_eq!(reg2.active_count(), 1);
        assert_eq!(reg2.authorize(&ok_ticket.ticket, "clip_a.mp4"), Ok(()));
    }
}
