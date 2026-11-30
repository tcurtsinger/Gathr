//! The plain log for what happens before the database opens, or after it can't take a
//! write (0019). Lines are redacted as they're written; the next good start copies them
//! into the event record and empties the file.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use crate::ids::{now_us, utc};
use crate::redact::redact;

/// The most of the log that's kept and read: a start that fails every few seconds, for days,
/// must not fill the disk. Past it, `append` keeps only the newest half.
const CAP: u64 = 256 * 1024;

#[derive(Debug, Clone)]
pub struct CrashLog {
    path: PathBuf,
}

impl CrashLog {
    pub fn new(path: PathBuf) -> Self {
        CrashLog { path }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Appends one line. Errors are dropped: this is the place of last resort.
    pub fn append(&self, line: &str) {
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > CAP) {
            let _ = std::fs::write(&self.path, self.tail(CAP / 2));
        }
        let text = format!(
            "{} {}\n",
            utc(now_us()),
            redact(line.trim_end()).replace('\n', " | ")
        );
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = file.write_all(text.as_bytes());
        }
    }

    /// The last `n` lines, oldest first. Empty when there's no log.
    pub fn last_lines(&self, n: usize) -> Vec<String> {
        let text = self.tail(CAP);
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(n)..]
            .iter()
            .map(|l| l.to_string())
            .collect()
    }

    /// Every line, emptying the file.
    pub fn take(&self) -> Vec<String> {
        let lines = self.last_lines(usize::MAX);
        if !lines.is_empty() {
            let _ = std::fs::write(&self.path, b"");
        }
        lines
    }

    /// The whole lines in the file's last `bytes`: a log written before it had a cap may be huge.
    fn tail(&self, bytes: u64) -> String {
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return String::new();
        };
        let from = file.metadata().map_or(0, |m| m.len().saturating_sub(bytes));
        let mut text = Vec::new();
        if file.seek(SeekFrom::Start(from)).is_err()
            || file.take(bytes).read_to_end(&mut text).is_err()
        {
            return String::new();
        }
        let text = String::from_utf8_lossy(&text).into_owned();
        match from {
            0 => text,
            // Cut part way: the first line is only the end of one.
            _ => text
                .split_once('\n')
                .map_or(String::new(), |(_, rest)| rest.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CAP, CrashLog};

    #[test]
    fn a_log_past_its_cap_keeps_its_newest_lines_and_stays_under_it() {
        let root = std::env::temp_dir().join(format!("gathr-crash-cap-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let log = CrashLog::new(root.join("crash.log"));
        let filler = "x".repeat(200);
        let mut biggest = 0;
        for i in 0..5_000 {
            log.append(&format!("line {i} {filler}"));
            biggest = biggest.max(std::fs::metadata(log.path()).unwrap().len());
        }
        let last = log.last_lines(2);
        let all = log.last_lines(usize::MAX);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(biggest <= CAP + 300, "the log grew to {biggest} bytes");
        assert!(
            last[0].contains("line 4998 ") && last[1].contains("line 4999 "),
            "{last:?}"
        );
        assert!(all.len() > 100, "only {} lines kept", all.len());
        assert!(
            all.iter().all(|l| l.contains(&filler)),
            "a line kept only in part"
        );
    }

    #[test]
    fn a_huge_log_from_before_the_cap_is_read_only_at_its_end() {
        let root = std::env::temp_dir().join(format!("gathr-crash-huge-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("crash.log");
        let old = format!("{}\nlast old line\n", "y".repeat(3 * CAP as usize));
        std::fs::write(&path, old).unwrap();
        let log = CrashLog::new(path);
        let read = log.last_lines(usize::MAX);
        log.append("new line");
        let size = std::fs::metadata(log.path()).unwrap().len();
        let after = log.last_lines(usize::MAX);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(read, ["last old line"]);
        assert!(size < CAP, "{size} bytes after appending");
        assert_eq!(after.len(), 2, "{after:?}");
        assert!(after[1].ends_with("new line"), "{after:?}");
    }
}
