//! Messages on standard error, as Marker's logger writes them.

use std::time::{SystemTime, UNIX_EPOCH};

/// The levels of Python's `logging`.
const LEVELS: [(&str, u8); 5] = [("DEBUG", 10), ("INFO", 20), ("WARNING", 30), ("ERROR", 40), ("CRITICAL", 50)];

fn write(level: &str, message: &str) {
    let rank = |name: &str| LEVELS.iter().find(|l| l.0 == name).map(|l| l.1);
    let least = std::env::var("LOGLEVEL").ok().and_then(|l| rank(&l)).unwrap_or(20);
    if rank(level).is_some_and(|r| r >= least) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        eprintln!("{},{:03} [{level}] marker: {message}", timestamp(now.as_secs()), now.subsec_millis());
    }
}

/// Seconds since 1970 as a date and time in UTC.
fn timestamp(seconds: u64) -> String {
    let (days, rest) = ((seconds / 86400) as i64, seconds % 86400);
    // Howard Hinnant's algorithm: eras of 400 years that start on 1 March.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day = z.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let shifted = (5 * day + 2) / 153;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    let day = day - (153 * shifted + 2) / 5 + 1;
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rest / 3600, rest / 60 % 60, rest % 60)
}

pub fn debug(message: &str) {
    write("DEBUG", message);
}

pub fn info(message: &str) {
    write("INFO", message);
}

pub fn warning(message: &str) {
    write("WARNING", message);
}

pub fn error(message: &str) {
    write("ERROR", message);
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(super::timestamp(951_827_696), "2000-02-29 12:34:56");
    }
}
