use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static TIMER_START: OnceLock<Instant> = OnceLock::new();

pub fn init_diagnostic_timer() {
    TIMER_START.get_or_init(Instant::now);
}

pub fn elapsed_seconds() -> f64 {
    TIMER_START.get().map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0)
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

pub fn log_diagnostic(stage: &str, details: &str) {
    let timestamp = current_timestamp();
    let elapsed = elapsed_seconds();
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("main");
    let thread_id = format!("{:?}", thread.id());

    if details.is_empty() {
        println!(
            "[{}] [+{:.3}s] [{}:{}] {}",
            timestamp, elapsed, thread_id, thread_name, stage
        );
    } else {
        println!(
            "[{}] [+{:.3}s] [{}:{}] {} ({})",
            timestamp, elapsed, thread_id, thread_name, stage, details
        );
    }
}
