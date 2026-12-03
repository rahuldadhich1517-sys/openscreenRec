use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Maximum size of the active log file before rotation (2 MiB).
pub const LOG_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum number of rotated log archives retained (`openscreenrec.1.log` .. `.5.log`).
pub const LOG_MAX_ARCHIVES: usize = 5;
pub const LOG_FILE_NAME: &str = "openscreenrec.log";

static TIMER_START: OnceLock<Instant> = OnceLock::new();
static GLOBAL_LOGGER: OnceLock<Mutex<Option<FileLogger>>> = OnceLock::new();
static CONSOLE_ECHO: AtomicBool = AtomicBool::new(true);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

pub struct FileLogger {
    dir: PathBuf,
    file_name: String,
    max_bytes: u64,
    max_archives: usize,
    file: Option<File>,
    current_bytes: u64,
}

impl FileLogger {
    pub fn open_in(dir: &Path, max_bytes: u64, max_archives: usize) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let active_path = dir.join(LOG_FILE_NAME);
        let current_bytes = fs::metadata(&active_path).map(|m| m.len()).unwrap_or(0);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active_path)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            file_name: LOG_FILE_NAME.to_string(),
            max_bytes: max_bytes.max(128),
            max_archives,
            file: Some(file),
            current_bytes,
        })
    }

    pub fn active_path(&self) -> PathBuf {
        self.dir.join(&self.file_name)
    }

    pub fn archive_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("openscreenrec.{}.log", index))
    }

    pub fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let line_bytes = line.len() as u64 + 1;
        if self.current_bytes + line_bytes > self.max_bytes && self.current_bytes > 0 {
            self.rotate()?;
        }
        if let Some(ref mut f) = self.file {
            writeln!(f, "{}", line)?;
            let _ = f.flush();
            self.current_bytes += line_bytes;
        }
        Ok(())
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        // Close current file handle before renaming on Windows.
        self.file.take();

        if self.max_archives > 0 {
            let oldest = self.archive_path(self.max_archives);
            if oldest.exists() {
                let _ = fs::remove_file(&oldest);
            }
            for idx in (1..self.max_archives).rev() {
                let src = self.archive_path(idx);
                if src.exists() {
                    let dst = self.archive_path(idx + 1);
                    let _ = fs::remove_file(&dst);
                    let _ = fs::rename(&src, &dst);
                }
            }
            let active = self.active_path();
            if active.exists() {
                let first_archive = self.archive_path(1);
                let _ = fs::remove_file(&first_archive);
                fs::rename(&active, &first_archive)?;
            }
        } else {
            let active = self.active_path();
            if active.exists() {
                let _ = fs::remove_file(&active);
            }
        }

        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(self.active_path())?;
        self.file = Some(file);
        self.current_bytes = 0;
        Ok(())
    }
}

pub fn default_log_dir() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local_app_data)
            .join("OpenScreenRec")
            .join("logs")
    } else if let Ok(home) = std::env::var("USERPROFILE") {
        PathBuf::from(home).join(".openscreenrec").join("logs")
    } else {
        PathBuf::from("logs")
    }
}

pub fn init_diagnostic_timer() {
    TIMER_START.get_or_init(Instant::now);
}

pub fn elapsed_seconds() -> f64 {
    TIMER_START.get().map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0)
}

pub fn set_console_echo(enabled: bool) {
    CONSOLE_ECHO.store(enabled, Ordering::Relaxed);
}

pub fn console_echo_enabled() -> bool {
    CONSOLE_ECHO.load(Ordering::Relaxed)
}

/// Initialize persistent rotating file logging in `%LOCALAPPDATA%\OpenScreenRec\logs\`.
pub fn init_file_logging(console_echo: bool) -> Result<PathBuf, String> {
    init_diagnostic_timer();
    set_console_echo(console_echo);
    let dir = default_log_dir();
    init_file_logging_in(&dir, console_echo)
}

pub fn init_file_logging_in(dir: &Path, console_echo: bool) -> Result<PathBuf, String> {
    init_diagnostic_timer();
    set_console_echo(console_echo);
    let logger = FileLogger::open_in(dir, LOG_MAX_FILE_BYTES, LOG_MAX_ARCHIVES)
        .map_err(|e| format!("Failed to initialize log directory {:?}: {}", dir, e))?;
    let active_path = logger.active_path();
    let slot = GLOBAL_LOGGER.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(logger);
    }
    Ok(active_path)
}

fn current_timestamp() -> String {
    let now = SystemTime::now();
    let dur = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let secs_in_day = total_secs % 86400;
    let hours = secs_in_day / 3600;
    let minutes = (secs_in_day % 3600) / 60;
    let seconds = secs_in_day % 60;
    format!("{:02}:{:02}:{:02}.{:03}", hours, minutes, seconds, millis)
}

/// Redact sensitive tokens, stream tickets, passwords, and authorization headers before logging.
pub fn redact_sensitive(input: &str) -> String {
    let mut out = input.to_string();

    // 1. Query/key-value secrets: ticket=, token=, auth_token=, password=, secret=
    for key in ["ticket=", "token=", "auth_token=", "password=", "secret="] {
        out = redact_after_prefix(&out, key, |c| {
            c == '&' || c.is_whitespace() || c == '"' || c == '\'' || c == ')'
        });
    }

    // 2. HTTP header values: X-OpenScreenRec-Token:, Authorization: Bearer
    for hdr in ["X-OpenScreenRec-Token:", "Authorization:"] {
        out = redact_after_prefix(&out, hdr, |c| c == '\r' || c == '\n' || c == ',');
    }

    // 3. JSON string values: "authToken": "...", "ticket": "...", "token": "...", "password": "...", "secret": "..."
    for json_key in [
        "\"authToken\"",
        "\"auth_token\"",
        "\"ticket\"",
        "\"token\"",
        "\"password\"",
        "\"secret\"",
    ] {
        out = redact_json_field(&out, json_key);
    }

    out
}

fn redact_after_prefix<F>(input: &str, prefix: &str, is_delim: F) -> String
where
    F: Fn(char) -> bool,
{
    let lower_in = input.to_ascii_lowercase();
    let lower_prefix = prefix.to_ascii_lowercase();
    let mut result = String::with_capacity(input.len());
    let mut idx = 0;

    while let Some(rel) = lower_in[idx..].find(&lower_prefix) {
        let start = idx + rel;
        let val_start = start + prefix.len();
        result.push_str(&input[idx..val_start]);

        // Preserve leading spaces after ':' headers (e.g. "Authorization: ")
        let mut cursor = val_start;
        if prefix.ends_with(':') {
            while cursor < input.len() && input.as_bytes()[cursor] == b' ' {
                result.push(' ');
                cursor += 1;
            }
        }

        let mut end = cursor;
        for (off, ch) in input[cursor..].char_indices() {
            if is_delim(ch) {
                end = cursor + off;
                break;
            }
            end = cursor + off + ch.len_utf8();
        }
        result.push_str("[REDACTED]");
        idx = end;
    }
    result.push_str(&input[idx..]);
    result
}

fn redact_json_field(input: &str, key: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut idx = 0;
    while let Some(rel) = input[idx..].find(key) {
        let key_start = idx + rel;
        let after_key = key_start + key.len();
        result.push_str(&input[idx..after_key]);

        let rest = &input[after_key..];
        let trimmed = rest.trim_start();
        let ws_len = rest.len() - trimmed.len();
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let val_trimmed = after_colon.trim_start();
            let colon_ws_len = after_colon.len() - val_trimmed.len();
            if val_trimmed.starts_with('"') {
                result.push_str(&rest[..ws_len + 1 + colon_ws_len + 1]);
                let content_start = after_key + ws_len + 1 + colon_ws_len + 1;
                if let Some(close_rel) = input[content_start..].find('"') {
                    result.push_str("[REDACTED]\"");
                    idx = content_start + close_rel + 1;
                    continue;
                }
            }
        }
        idx = after_key;
    }
    result.push_str(&input[idx..]);
    result
}

pub fn format_log_line(level: LogLevel, stage: &str, details: &str) -> String {
    let timestamp = current_timestamp();
    let elapsed = elapsed_seconds();
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("main");
    let thread_id = format!("{:?}", thread.id());

    let safe_stage = redact_sensitive(stage);
    let safe_details = redact_sensitive(details);

    if safe_details.is_empty() {
        format!(
            "[{}] [+{:.3}s] [{}] [{}:{}] {}",
            timestamp,
            elapsed,
            level.as_str(),
            thread_id,
            thread_name,
            safe_stage
        )
    } else {
        format!(
            "[{}] [+{:.3}s] [{}] [{}:{}] {} ({})",
            timestamp,
            elapsed,
            level.as_str(),
            thread_id,
            thread_name,
            safe_stage,
            safe_details
        )
    }
}

pub fn log_event(level: LogLevel, stage: &str, details: &str) {
    let line = format_log_line(level, stage, details);

    if let Some(slot) = GLOBAL_LOGGER.get() {
        if let Ok(mut guard) = slot.lock() {
            if let Some(ref mut logger) = *guard {
                let _ = logger.write_line(&line);
            }
        }
    }

    if console_echo_enabled() {
        match level {
            LogLevel::Error => eprintln!("{}", line),
            LogLevel::Info | LogLevel::Warn => println!("{}", line),
        }
    }
}

pub fn log_info(stage: &str, details: &str) {
    log_event(LogLevel::Info, stage, details);
}

pub fn log_warn(stage: &str, details: &str) {
    log_event(LogLevel::Warn, stage, details);
}

pub fn log_error(stage: &str, details: &str) {
    log_event(LogLevel::Error, stage, details);
}

pub fn log_diagnostic(stage: &str, details: &str) {
    log_event(LogLevel::Info, stage, details);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_log_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "osr_log_test_{}_{}_{}",
            tag,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn test_log_directory_and_file_creation() {
        let dir = temp_log_dir("create");
        let nested = dir.join("nested").join("logs");
        let mut logger = FileLogger::open_in(&nested, 4096, 3).unwrap();
        logger.write_line("startup ok").unwrap();

        let active = logger.active_path();
        assert!(nested.is_dir());
        assert!(active.is_file());
        let content = fs::read_to_string(&active).unwrap();
        assert!(content.contains("startup ok"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_log_rotation_and_retention_limit() {
        let dir = temp_log_dir("rotate");
        let mut logger = FileLogger::open_in(&dir, 140, 3).unwrap();
        for i in 0..20 {
            logger
                .write_line(&format!("entry-{:02}-0123456789abcdefghijklmnopqrstuvwxyz", i))
                .unwrap();
        }

        assert!(logger.active_path().is_file());
        assert!(logger.archive_path(1).is_file());
        assert!(logger.archive_path(2).is_file());
        assert!(logger.archive_path(3).is_file());
        assert!(!logger.archive_path(4).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_sensitive_token_and_ticket_redaction() {
        let raw = "GET /api/stream?ticket=abc123secret&token=tok999 HTTP/1.1 | X-OpenScreenRec-Token: deadbeef | Authorization: Bearer myjwt | {\"authToken\":\"xyz789\",\"password\":\"pw\"}";
        let redacted = redact_sensitive(raw);
        assert!(!redacted.contains("abc123secret"));
        assert!(!redacted.contains("tok999"));
        assert!(!redacted.contains("deadbeef"));
        assert!(!redacted.contains("myjwt"));
        assert!(!redacted.contains("xyz789"));
        assert!(!redacted.contains("\"pw\""));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[test]
    fn test_console_echo_toggle_for_gui_vs_cli() {
        let prev = console_echo_enabled();
        set_console_echo(false);
        assert!(!console_echo_enabled());
        set_console_echo(true);
        assert!(console_echo_enabled());
        set_console_echo(prev);
    }
}
