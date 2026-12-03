use super::tests::{SAMPLES, repo};
use super::*;

struct Try {
    base: PathBuf,
    dir: PathBuf,
}

impl Try {
    fn new(files: &[(&str, &str)]) -> Try {
        let base = std::env::temp_dir().join(format!("gathr-edit-{}", crate::ids::span_id()));
        let dir = repo(&base, files);
        Try { base, dir }
    }

    async fn edit(&self, symbol: &str, how: How, text: &str) -> Result<Edited, String> {
        self.pick(symbol, how, text, None, None).await
    }

    async fn pick(
        &self,
        symbol: &str,
        how: How,
        text: &str,
        within: Option<&str>,
        line: Option<i64>,
    ) -> Result<Edited, String> {
        let files = view(&self.dir, indexed).await.unwrap().expect("a checkout");
        let edit = Edit {
            symbol: symbol.into(),
            how,
            text: text.into(),
            within: within.map(String::from),
            line,
            whole: false,
        };
        let store = self.base.join("code.db");
        super::edit(
            &store,
            &self.dir,
            files,
            &self.base.join("data"),
            &edit,
            |_| false,
        )
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.dir.join(path)).unwrap()
    }
}

impl Drop for Try {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Whether the file parses without an error.
fn clean(path: &str, text: &str) -> bool {
    let spec = lang::for_path(path).unwrap();
    let tree = extract::parse(spec, text.as_bytes()).unwrap();
    extract::first_error(&tree).is_none()
}

/// Per sample: a symbol (and a line to pick it), what replaces it, and a line to put beside it.
const EDITS: [(&str, &str, Option<i64>, &str, &str); 10] = [
    (
        "timer.rs",
        "State",
        None,
        "pub enum State {\n    Idle,\n}",
        "pub struct Wheel;",
    ),
    (
        "timer.ts",
        "Wheel",
        None,
        "export namespace Wheel {\n  export const size = 32;\n}",
        "export const late = 3;",
    ),
    (
        "TimerView.tsx",
        "TimerView",
        None,
        "export function TimerView() {\n  return <b />;\n}",
        "export const gap = 1;",
    ),
    (
        "timer.js",
        "Old/fire",
        None,
        "Old.prototype.fire = function () {\n  return 1;\n};",
        "const late = 3;",
    ),
    (
        "timer.py",
        "Timer/fire",
        None,
        "def fire(self) -> None:\n    self.due = 1",
        "def stop(self) -> None:\n    pass",
    ),
    (
        "timer.c",
        "timer_fire",
        Some(22),
        "int timer_fire(timer_t *t)\n{\n    return 0;\n}",
        "static int c;",
    ),
    (
        "timer.cpp",
        "Timer/fire",
        Some(17),
        "void Timer::fire() {\n}",
        "int late = 0;",
    ),
    (
        "Timer.cs",
        "Timer/Fire",
        None,
        "public void Fire()\n{\n}",
        "private int _c;",
    ),
    (
        "timer.go",
        "Timer/Fire",
        None,
        "func (t *Timer) Fire() {\n}",
        "var late = 1",
    ),
    (
        "Timer.java",
        "Timer/fire",
        None,
        "public void fire() {\n}",
        "private int c;",
    ),
];

#[tokio::test]
async fn each_language_takes_each_edit_and_still_parses() {
    let t = Try::new(&SAMPLES);
    let mut said = String::new();
    for (path, symbol, line, replacement, beside) in EDITS {
        for (how, text) in [
            (How::Replace, replacement),
            (How::Before, beside),
            (How::After, beside),
            (How::Delete, ""),
        ] {
            // A one-line text put before a symbol of several lines moves it down two.
            let line = line.map(|l| l + 2 * i64::from(matches!(how, How::After | How::Delete)));
            let edited = t.pick(symbol, how, text, Some(path), line).await;
            let edited = edited.unwrap_or_else(|e| panic!("{path} {how:?}: {e}"));
            assert!(edited.changed.is_some(), "{path} {how:?}: {}", edited.said);
            assert!(
                clean(path, &t.read(path)),
                "{path} {how:?}:\n{}",
                t.read(path)
            );
            if (path, how) == ("Timer.cs", How::Replace) {
                // Given without the method's indentation, it takes it.
                let method = "\n        public void Fire()\n        {\n        }\n    }\n";
                assert!(t.read(path).contains(method), "{}", t.read(path));
            }
            said.push_str(&edited.said);
            said.push('\n');
        }
    }
    assert_eq!(said, SAID, "{said}");
    assert_eq!(t.read("timer.py"), PY);
    assert_eq!(t.read("Timer.cs"), CS);
    assert_eq!(t.read("timer.rs"), RS);
}

const PY: &str = "\"\"\"A made-up timer.\"\"\"

DEFAULT_MS = 6


# A timer.
@dataclass
class Timer:
    due: int = DEFAULT_MS

    def stop(self) -> None:
        pass

    def stop(self) -> None:
        pass
";

const CS: &str = "using System;

namespace Gathr.Timing
{
    public enum TimerState
    {
        Idle,
        Fired,
    }

    /// <summary>A timer that fires once.</summary>
    [Serializable]
    public class Timer
    {
        private int _a, _b;

        private int _c;

        private int _c;
    }
}
";

const SAID: &str = "Replaced State in timer.rs: lines 12-15 are now 12-14.
Added lines 12-12 before State in timer.rs.
Added lines 18-18 after State in timer.rs.
Deleted State, lines 14-16, from timer.rs.
Replaced Wheel in timer.ts: lines 31-33 are now 31-33.
Added lines 31-31 before Wheel in timer.ts.
Added lines 37-37 after Wheel in timer.ts.
Deleted Wheel, lines 33-35, from timer.ts.
Replaced TimerView in TimerView.tsx: lines 7-10 are now 7-9.
Added lines 7-7 before TimerView in TimerView.tsx.
Added lines 13-13 after TimerView in TimerView.tsx.
Deleted TimerView, lines 9-11, from TimerView.tsx.
Replaced Old/fire in timer.js: lines 6-8 are now 6-8.
Added lines 6-6 before Old/fire in timer.js.
Added lines 12-12 after Old/fire in timer.js.
Deleted Old/fire, lines 8-10, from timer.js.
Replaced Timer/fire in timer.py: lines 11-14 are now 11-12.
Added lines 11-12 before Timer/fire in timer.py.
Added lines 17-18 after Timer/fire in timer.py.
Deleted Timer/fire, lines 14-15, from timer.py.
Replaced timer_fire in timer.c: lines 21-25 are now 21-24.
Added lines 21-21 before timer_fire in timer.c.
Added lines 28-28 after timer_fire in timer.c.
Deleted timer_fire, lines 23-26, from timer.c.
Replaced gathr/timing/Timer/fire in timer.cpp: lines 16-19 are now 16-17.
Added lines 16-16 before gathr/timing/Timer/fire in timer.cpp.
Added lines 21-21 after gathr/timing/Timer/fire in timer.cpp.
Deleted gathr/timing/Timer/fire, lines 18-19, from timer.cpp.
Replaced Gathr/Timing/Timer/Fire in Timer.cs: lines 17-22 are now 17-19.
Added lines 17-17 before Gathr/Timing/Timer/Fire in Timer.cs.
Added lines 23-23 after Gathr/Timing/Timer/Fire in Timer.cs.
Deleted Gathr/Timing/Timer/Fire, lines 19-21, from Timer.cs.
Replaced Timer/Fire in timer.go: lines 20-23 are now 20-21.
Added lines 20-20 before Timer/Fire in timer.go.
Added lines 25-25 after Timer/Fire in timer.go.
Deleted Timer/Fire, lines 22-23, from timer.go.
Replaced Timer/fire in Timer.java: lines 16-20 are now 16-17.
Added lines 16-16 before Timer/fire in Timer.java.
Added lines 21-21 after Timer/fire in Timer.java.
Deleted Timer/fire, lines 18-19, from Timer.java.
";

const RS: &str = "//! A made-up timer.

mod wheel;

/// A timer.
#[derive(Debug, Clone)]
pub struct Timer {
    /// When it fires.
    pub due: u64,
}

pub struct Wheel;

pub struct Wheel;

pub trait Fire {
    fn fire(&mut self);
}

impl Timer {
    /// Fire it.
    pub fn fire(&mut self) {
        self.due = 0;
    }
}

impl Fire for Timer {
    fn fire(&mut self) {
        Timer::fire(self);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fires() {}
}
";

/// Per language: a sample, a line of a symbol of several lines, the text it starts with, a comment to
/// put before it, its text to put back without the comment, and a new item to put before it.
const BEFORE: [(&str, i64, &str, &str, &str, &str); 2] = [
    (
        "timer.rs",
        30,
        "    fn fire(&mut self) {\n",
        "// Calls the inherent one.",
        "fn fire(&mut self) {\n    Timer::fire(self);\n}",
        "fn stop(&mut self) {}",
    ),
    (
        "timer.py",
        12,
        "    @log\n",
        "# Fires once.",
        "@log\ndef fire(self) -> None:\n    \"\"\"Run it.\"\"\"\n    self.due = 0",
        "def stop(self) -> None:\n    pass",
    ),
];

#[tokio::test]
async fn a_comment_put_before_a_symbol_joins_it_and_a_new_item_keeps_a_blank_line() {
    for (path, line, at, comment, back, item) in BEFORE {
        let sample = SAMPLES.iter().find(|(p, _)| *p == path).unwrap().1;
        let t = Try::new(&[(path, sample)]);
        let pick = |how, text, line| t.pick("Timer/fire", how, text, None, Some(line));
        pick(How::Before, comment, line).await.unwrap();
        let joined = sample.replace(at, &format!("    {comment}\n{at}"));
        assert_eq!(t.read(path), joined, "{path}");

        let files = view(&t.dir, indexed).await.unwrap().expect("a checkout");
        let find = Ask::Find {
            name: "Timer/fire".into(),
            kind: None,
            within: Some(path.into()),
            body: true,
        };
        let said = answer(&t.base.join("code.db"), &t.dir, files, &find).unwrap();
        // Its text, as the find gives it after the symbol's line, starts with the comment.
        assert!(said.contains(&format!("\n{comment}\n{at}")), "{said}");

        pick(How::Replace, back, line + 1).await.unwrap();
        assert_eq!(t.read(path), sample, "{path}");

        pick(How::Before, item, line).await.unwrap();
        let indented: Vec<String> = item.lines().map(|l| format!("    {l}")).collect();
        let apart = sample.replace(at, &format!("{}\n\n{at}", indented.join("\n")));
        assert_eq!(t.read(path), apart, "{path}");
    }
}

#[tokio::test]
async fn a_crlf_file_is_edited_on_its_own_bytes_and_stays_crlf() {
    let crlf = SAMPLES[4].1.replace('\n', "\r\n");
    let t = Try::new(&[("timer.py", &crlf)]);
    let text = "def fire(self) -> None:\n    \"\"\"Run it again.\"\"\"\n    self.due = 1\n";
    let edited = t.edit("Timer/fire", How::Replace, text).await.unwrap();
    assert_eq!(
        edited.said,
        "Replaced Timer/fire in timer.py: lines 11-14 are now 11-13."
    );
    let want = SAMPLES[4]
        .1
        .replace(
            "    @log\n    def fire(self) -> None:\n        \"\"\"Run it.\"\"\"\n        self.due = 0",
            "    def fire(self) -> None:\n        \"\"\"Run it again.\"\"\"\n        self.due = 1",
        )
        .replace('\n', "\r\n");
    assert_eq!(t.read("timer.py"), want);

    // Given with the method's own indentation and a line ending in front, it lands the same.
    let text =
        "\n    def fire(self) -> None:\n        \"\"\"Run it again.\"\"\"\n        self.due = 1\n";
    t.edit("Timer/fire", How::Replace, text).await.unwrap();
    assert_eq!(t.read("timer.py"), want);
}

#[tokio::test]
async fn several_matches_are_refused_until_in_or_line_picks_one() {
    let go = SAMPLES[8].1;
    let t = Try::new(&[
        ("timer.rs", SAMPLES[0].1),
        ("a/timer.go", go),
        ("b/timer.go", go),
    ]);
    let said = t.edit("Timer/fire", How::Delete, "").await.unwrap();
    assert_eq!(
        said.said,
        "2 symbols match Timer/fire, so nothing was written: give in (a file) or line (any line inside \
         the one you mean).\n\
         timer.rs:22-25 method Timer/fire: pub fn fire(&mut self) (in impl Timer)\n\
         timer.rs:29-31 method Timer/fire: fn fire(&mut self) (in impl Fire for Timer)"
    );
    assert!(said.changed.is_none());
    assert_eq!(t.read("timer.rs"), SAMPLES[0].1);
    let said = t.pick("Timer/fire", How::Delete, "", None, Some(3)).await;
    assert!(
        said.unwrap()
            .said
            .starts_with("No symbol Timer/fire covers line 3")
    );

    let said = t.pick("Timer/fire", How::Delete, "", None, Some(30)).await;
    assert_eq!(
        said.unwrap().said,
        "Deleted Timer/fire, lines 29-31, from timer.rs."
    );
    assert!(t.read("timer.rs").contains("impl Fire for Timer {\n}\n"));
    let said = t.edit("Fire", How::Delete, "").await.unwrap().said;
    assert!(said.starts_with("3 symbols match Fire"), "{said}");
    let said = t.pick("Fire", How::Delete, "", Some("b"), None).await;
    assert_eq!(
        said.unwrap().said,
        "Deleted Timer/Fire, lines 20-23, from b/timer.go."
    );
    assert_eq!(t.read("a/timer.go"), go);
}

#[tokio::test]
async fn an_edit_that_breaks_the_parse_is_refused_and_writes_nothing() {
    let t = Try::new(&[("timer.rs", SAMPLES[0].1)]);
    let broke = t
        .pick(
            "Timer/fire",
            How::Replace,
            "fn fire(&mut self) {",
            None,
            Some(23),
        )
        .await;
    assert_eq!(
        broke.unwrap_err(),
        "the edit would leave a parse error near line 35 of timer.rs, so nothing was written."
    );
    assert_eq!(t.read("timer.rs"), SAMPLES[0].1);
}

#[tokio::test]
async fn a_delete_leaves_one_blank_line_of_two() {
    let t = Try::new(&[("timer.rs", SAMPLES[0].1)]);
    let said = t.edit("State", How::Delete, "").await.unwrap();
    assert_eq!(said.said, "Deleted State, lines 12-15, from timer.rs.");
    let want = SAMPLES[0].1.replace(
        "pub enum State {\n    Idle,\n    Armed { at: u64 },\n}\n\n",
        "",
    );
    assert_eq!(t.read("timer.rs"), want);
    let changed = said.changed.unwrap();
    assert_eq!((changed.added, changed.removed), (0, 5));
    // Its lines as a file tool's step keeps them.
    assert_eq!(
        changed.diff.unwrap(),
        "@@ -9,11 +9,6 @@\n     pub due: u64,\n }\n \n-pub enum State {\n-    Idle,\n-    Armed { at: u64 },\n\
         -}\n-\n pub trait Fire {\n     fn fire(&mut self);\n }\n"
    );
}
