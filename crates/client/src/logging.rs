use chrono::Utc;
use std::fmt::Write as _;
pub enum Level {
    Inf,
    Wrn,
    Err,
}
impl Level {
    fn as_str(&self) -> &'static str {
        match self {
            Level::Inf => "INF",
            Level::Wrn => "WRN",
            Level::Err => "ERR",
        }
    }
}
pub fn format_line(
    timestamp: &str,
    level: Level,
    message: &str,
    fields: &[(&str, &str)],
) -> String {
    let mut line = format!("{timestamp} {} {message}", level.as_str());
    if !fields.is_empty() {
        write!(line, " ").unwrap();
        let fields_str = fields
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ");
        line.push_str(&fields_str);
    }
    line
}
fn current_timestamp() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}
pub fn log(level: Level, message: &str, fields: &[(&str, &str)]) {
    println!(
        "{}",
        format_line(&current_timestamp(), level, message, fields)
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_a_line_with_no_fields() {
        let line = format_line("2026-09-13T02:39:42Z", Level::Inf, "connected", &[]);
        assert_eq!(line, "2026-09-13T02:39:42Z INF connected");
    }
    #[test]
    fn formats_a_line_with_fields_in_call_order() {
        let line = format_line(
            "2026-09-13T02:39:42Z",
            Level::Inf,
            "Registered tunnel connection",
            &[("connection", "1822c471"), ("protocol", "quic")],
        );
        assert_eq!(
            line,
            "2026-09-13T02:39:42Z INF Registered tunnel connection connection=1822c471 protocol=quic"
        );
    }
    #[test]
    fn renders_every_level() {
        assert!(format_line("t", Level::Inf, "m", &[]).contains(" INF "));
        assert!(format_line("t", Level::Wrn, "m", &[]).contains(" WRN "));
        assert!(format_line("t", Level::Err, "m", &[]).contains(" ERR "));
    }
}
