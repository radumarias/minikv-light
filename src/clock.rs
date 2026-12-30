//! The computer's clock. The tests can set it.

/// Milliseconds since 1970, or 0 if the clock is set to a time before that.
pub fn now() -> u64 {
    #[cfg(test)]
    if let Some(now) = SET.get() {
        return now;
    }
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
thread_local!(pub static SET: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) });
