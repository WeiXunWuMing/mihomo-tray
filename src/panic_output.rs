//! Keep unexpected panics from putting request data or credentials in logs.
//!
//! Install this once at each binary entry point, before any worker or discovery
//! thread can observe configuration. The hook deliberately prints only a fixed,
//! payload-free message. Callers may add context with ordinary error handling.

use std::io::Write;

/// Install a payload-free panic hook before configuration or worker threads exist.
///
/// This is intentionally process-global: scoped hook replacement races with the
/// other probe threads, and reinstalling it from the polling worker would be too
/// late for a panic on that worker's first request. Binaries that need their own
/// hook can compose it after calling this function.
pub fn install() {
    std::panic::set_hook(Box::new(|_| {
        let _ = write_panic_notice(&mut std::io::stderr().lock());
    }));
}

fn write_panic_notice(writer: &mut impl Write) -> std::io::Result<()> {
    writeln!(writer, "Mihomo Dock 遇到意外异常；详情未记录")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_notice_is_fixed_and_payload_free() {
        let mut output = Vec::new();
        write_panic_notice(&mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "Mihomo Dock 遇到意外异常；详情未记录\n"
        );
    }
}
