use super::*;
use std::path::PathBuf;

/// The made-up samples in `tests/code`, one per grammar.
pub(super) const SAMPLES: [(&str, &str); 10] = [
    ("timer.rs", include_str!("../../tests/code/timer.rs")),
    ("timer.ts", include_str!("../../tests/code/timer.ts")),
    (
        "TimerView.tsx",
        include_str!("../../tests/code/TimerView.tsx"),
    ),
    ("timer.js", include_str!("../../tests/code/timer.js")),
    ("timer.py", include_str!("../../tests/code/timer.py")),
    ("timer.c", include_str!("../../tests/code/timer.c")),
    ("timer.cpp", include_str!("../../tests/code/timer.cpp")),
    ("Timer.cs", include_str!("../../tests/code/Timer.cs")),
    ("timer.go", include_str!("../../tests/code/timer.go")),
    ("Timer.java", include_str!("../../tests/code/Timer.java")),
];

/// Git in `dir`, with none of the variables that would point it at another repository.
pub(super) fn git(dir: &Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    for var in crate::platform::env::LOCAL_GIT_VARS {
        command.env_remove(var);
    }
    let ran = command.args(args).current_dir(dir).output().unwrap();
    assert!(ran.status.success(), "git {args:?}: {ran:?}");
}

/// A new repository at `<base>/a` with `files` committed as written, line endings left alone.
pub(super) fn repo(base: &Path, files: &[(&str, &str)]) -> PathBuf {
    let dir = base.join("a");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "--quiet"]);
    for (key, value) in [
        ("core.autocrlf", "false"),
        ("user.name", "T"),
        ("user.email", "t@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&dir, &["config", key, value]);
    }
    for (path, text) in files {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    git(&dir, &["add", "--all"]);
    git(&dir, &["commit", "--quiet", "--no-verify", "-m", "start"]);
    dir
}

async fn ask(store: &Path, dir: &Path, ask: Ask) -> String {
    let files = view(dir, indexed).await.unwrap().expect("a checkout");
    answer(store, dir, files, &ask).unwrap()
}

fn find(name: &str, body: bool) -> Ask {
    Ask::Find {
        name: name.into(),
        kind: None,
        within: None,
        body,
    }
}

fn outline(path: &str) -> Ask {
    Ask::Outline {
        path: path.into(),
        from: None,
    }
}

/// How many forms of content the store holds.
fn stored(store: &Path) -> i64 {
    let c = Connection::open(store).unwrap();
    c.query_row("SELECT count(*) FROM files", [], |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn worktrees_share_one_store_and_a_crlf_checkout_keeps_its_own_ranges() {
    let base = std::env::temp_dir().join(format!("gathr-code-{}", crate::ids::span_id()));
    let a = repo(
        &base,
        &[
            ("src/timer.rs", SAMPLES[0].1),
            (
                "ui/view.ts",
                "/** Shows it. */\nexport function show(): void {}\n",
            ),
            ("README.md", "Not code.\n"),
        ],
    );
    let store = base.join("data").join("code").join("p1.db");
    let b = base.join("b");
    git(
        &a,
        &["worktree", "add", "--quiet", "-b", "b", b.to_str().unwrap()],
    );

    let said = ask(&store, &a, outline("ui/view.ts")).await;
    assert_eq!(said, "function show [1-2] function show(): void");
    assert_eq!(stored(&store), 2, "two files of code, the README left out");

    // The second worktree holds the same content: nothing is parsed again.
    let said = ask(&store, &b, find("Timer/fire", false)).await;
    assert_eq!(
        said,
        "src/timer.rs:22-25 method Timer/fire: pub fn fire(&mut self) (in impl Timer)\n\
         src/timer.rs:29-31 method Timer/fire: fn fire(&mut self) (in impl Fire for Timer)"
    );
    assert_eq!(stored(&store), 2);

    // A file changed in one worktree is parsed, once, and found only there.
    let changed = "/** Shows it. */\nexport function show(): void {}\nexport function hide() {}\n";
    std::fs::write(b.join("ui").join("view.ts"), changed).unwrap();
    let said = ask(&store, &b, find("hide", false)).await;
    assert_eq!(said, "ui/view.ts:3-3 function hide: function hide()");
    assert_eq!(stored(&store), 3);
    let said = ask(&store, &a, find("hide", false)).await;
    assert_eq!(said, "No symbol hide in your checkout.");
    let said = ask(&store, &b, find("hide", false)).await;
    assert_eq!(said, "ui/view.ts:3-3 function hide: function hide()");
    assert_eq!(stored(&store), 3);

    // Checked out with CRLF: the same blobs, other bytes on disk, so content of its own.
    git(&a, &["config", "core.autocrlf", "true"]);
    let c = base.join("c");
    git(
        &a,
        &["worktree", "add", "--quiet", "-b", "c", c.to_str().unwrap()],
    );
    let on_disk = std::fs::read_to_string(c.join("src").join("timer.rs")).unwrap();
    assert!(on_disk.contains("\r\n"), "checked out with CRLF");
    let lf = ask(&store, &a, find("Timer/due", true)).await;
    let crlf = ask(&store, &c, find("Timer/due", true)).await;
    assert_eq!(stored(&store), 5, "both files again, in their CRLF form");
    // Each from its own bytes: a range of the other form would cut the CRLF file's text short.
    let whole =
        "src/timer.rs:8-9 field Timer/due: pub due: u64\n/// When it fires.\n    pub due: u64,";
    assert_eq!(lf, whole);
    assert_eq!(crlf, whole);

    let said = ask(
        &store,
        &a,
        Ask::Uses {
            name: "fire".into(),
            within: None,
        },
    )
    .await;
    assert!(said.ends_with("src/timer.rs\n  Timer/fire: 30"), "{said}");

    // A static named bare, and inside a macro call, is a use; its own definition isn't.
    let count = "static DROPPED: u64 = 0;\n\nfn dropped() -> u64 {\n    DROPPED.min(1)\n}\n\n\
                 fn t() {\n    assert!(DROPPED >= 2);\n}\n";
    std::fs::write(a.join("src").join("count.rs"), count).unwrap();
    let uses = Ask::Uses {
        name: "DROPPED".into(),
        within: None,
    };
    let said = ask(&store, &a, uses).await;
    assert!(said.ends_with("count.rs\n  dropped: 4\n  t: 8"), "{said}");
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn each_language_outlines_its_sample_with_whole_ranges() {
    let base = std::env::temp_dir().join(format!("gathr-code-{}", crate::ids::span_id()));
    let dir = repo(&base, &SAMPLES);
    let store = base.join("code.db");
    let mut all = String::new();
    for (path, _) in SAMPLES {
        all.push_str(&format!(
            "== {path}\n{}\n",
            ask(&store, &dir, outline(path)).await
        ));
    }
    assert_eq!(all, OUTLINES, "{all}");

    // A symbol's whole range: what it starts and ends with.
    let ranges = [
        (
            "timer.rs",
            "Timer/due",
            None,
            "/// When it fires.\n",
            "pub due: u64,",
        ),
        (
            "timer.rs",
            "tests",
            None,
            "#[cfg(test)]\nmod tests {",
            "fn fires() {}\n}",
        ),
        ("timer.rs", "Fire", None, "pub trait Fire {", "}"),
        (
            "timer.ts",
            "Timer",
            Some("class"),
            "/**\n * A timer.\n */\n@sealed\nexport class",
            "}",
        ),
        (
            "timer.ts",
            "Timer/fire",
            None,
            "/** Fire it. */\n  fire(",
            "}",
        ),
        ("timer.ts", "b", None, "b = 2", "b = 2;"),
        (
            "TimerView.tsx",
            "TimerList",
            None,
            "/** A list, wrapped in memo. */\nexport",
            "});",
        ),
        (
            "timer.js",
            "Old/fire",
            None,
            "Old.prototype.fire = function",
            "};",
        ),
        ("timer.js", "extra", None, "exports.extra", "2;"),
        (
            "timer.py",
            "Timer",
            None,
            "# A timer.\n@dataclass\nclass",
            "self.due = 0",
        ),
        (
            "timer.py",
            "Timer/fire",
            None,
            "@log\n    def fire",
            "self.due = 0",
        ),
        (
            "timer.c",
            "timer_t",
            None,
            "/**\n * One timer.",
            "} timer_t;",
        ),
        (
            "timer.c",
            "timer_fire",
            None,
            "/* Fire a timer. */\nint",
            ");",
        ),
        (
            "timer.cpp",
            "Timer",
            Some("class"),
            "/// A timer that calls back once.\nclass",
            "};",
        ),
        ("timer.cpp", "State/Fired", None, "Fired", "Fired"),
        (
            "Timer.cs",
            "Timer/Fire",
            None,
            "/// <summary>Fire it now.</summary>\n",
            "}",
        ),
        ("Timer.cs", "_b", None, "_b", "_b"),
        (
            "timer.go",
            "Timer/Fire",
            None,
            "// Fire runs it.\nfunc",
            "}",
        ),
        (
            "timer.go",
            "Idle",
            None,
            "// Idle is a timer not armed.\n",
            "iota",
        ),
        (
            "Timer.java",
            "Timer/fire",
            None,
            "/** Fire it now. */\n    @Override",
            "}",
        ),
        ("Timer.java", "IDLE", None, "IDLE", "IDLE,"),
    ];
    for (path, name, kind, starts, ends) in ranges {
        let ask_one = Ask::Find {
            name: name.into(),
            kind: kind.map(String::from),
            within: Some(path.into()),
            body: true,
        };
        let said = ask(&store, &dir, ask_one).await;
        let (_, text) = said.split_once('\n').unwrap();
        // With two matches (a C prototype and its definition), the first one's text.
        let text = text.split(&format!("\n\n{path}:")).next().unwrap();
        assert!(
            text.starts_with(starts) && text.ends_with(ends),
            "{path} {name}:\n{said}"
        );
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn a_cut_outline_goes_on_from_the_line_it_names() {
    let base = std::env::temp_dir().join(format!("gathr-code-{}", crate::ids::span_id()));
    let mut src = String::from("pub struct Big;\n\nimpl Big {\n");
    for i in 0..600 {
        src.push_str(&format!(
            "    pub fn f{i}(&self) -> u64 {{\n        {i}\n    }}\n"
        ));
    }
    src.push_str("}\n");
    let dir = repo(&base, &[("big.rs", &src)]);
    let store = base.join("code.db");
    let mut from = None;
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let path = "big.rs".into();
        let said = ask(&store, &dir, Ask::Outline { path, from }).await;
        pages += 1;
        let (shown, last) = said.rsplit_once('\n').unwrap();
        let Some(at) = last.split("from: ").nth(1) else {
            seen.extend(said.lines().map(String::from));
            break;
        };
        let at = at.strip_suffix(" to go on.").unwrap();
        assert!(last.starts_with("… "), "{last}");
        seen.extend(shown.lines().map(String::from));
        from = Some(at.parse().unwrap());
    }
    assert!(pages > 1, "the outline was cut");
    let mut want = vec![
        "struct Big [1-1] pub struct Big;".to_string(),
        "impl Big [3-1804] impl Big".to_string(),
    ];
    want.extend((0..600).map(|i| {
        format!(
            "  method f{i} [{0}-{1}] pub fn f{i}(&self) -> u64",
            4 + 3 * i,
            6 + 3 * i
        )
    }));
    assert_eq!(seen, want);
    let _ = std::fs::remove_dir_all(&base);
}

const OUTLINES: &str = "\
== timer.rs
struct Timer [5-10] pub struct Timer
  field due [8-9] pub due: u64
enum State [12-15] pub enum State
  member Idle [13-13] Idle
  member Armed [14-14] Armed
trait Fire [17-19] pub trait Fire
  method fire [18-18] fn fire(&mut self);
impl Timer [21-26] impl Timer
  method fire [22-25] pub fn fire(&mut self)
impl Timer [28-32] impl Fire for Timer
  method fire [29-31] fn fire(&mut self)
module tests [34-38] mod tests
  function fires [36-37] fn fires()
== timer.ts
enum State [4-7] enum State
  member Idle [5-5] Idle
  member Armed [6-6] Armed = 2
class Timer [9-20] class Timer extends EventEmitter
  field due [14-14] private due: number
  method fire [16-19] fire(at: number): void
function parse [22-22] function parse(x: string): number;
function parse [23-25] function parse(x: string | number): number
function default [27-29] function (): Timer
module Wheel [31-33] namespace Wheel
  constant size [32-32] const size = 64;
module events [35-39] module \"events\"
  interface EventEmitter [36-38] interface EventEmitter
    method extra [37-37] extra(): void
constant a [41-41] const a = 1, b = 2;
constant b [41-41] const a = 1, b = 2;
== TimerView.tsx
type Props [3-5] type Props = {
function TimerView [7-10] function TimerView({ due }: Props)
function TimerList [12-15] const TimerList = memo(function TimerList({ dues }: { dues: number[] })
== timer.js
constant DEFAULT_MS [1-2] const DEFAULT_MS = 5;
function Old [4-5] function Old()
method fire [6-8] Old.prototype.fire = function ()
function extra [10-10] exports.extra = () =>
constant module.exports [11-11] module.exports = { Old };
== timer.py
constant DEFAULT_MS [3-3] DEFAULT_MS = 6
class Timer [6-14] class Timer:
  field due [9-9] due: int = DEFAULT_MS
  method fire [11-14] def fire(self) -> None:
== timer.c
struct timer_t [3-9] typedef struct timer
  field due [7-7] uint64_t due;
  field next [8-8] struct timer *next;
enum timer_state [11-14] enum timer_state
  member TIMER_IDLE [12-12] TIMER_IDLE
  member TIMER_FIRED [13-13] TIMER_FIRED = 4
constant a [16-16] static int a, b;
constant b [16-16] static int a, b;
function timer_fire [18-19] int timer_fire(timer_t *t);
function timer_fire [21-25] int timer_fire(timer_t *t)
== timer.cpp
namespace timing [3-21] namespace gathr::timing
  enum State [5-5] enum class State
    member Idle [5-5] Idle
    member Fired [5-5] Fired
  class Timer [7-14] class Timer
    method fire [10-10] void fire();
    field state_ [13-13] State state_ = State::Idle;
    method fire [16-19] void Timer::fire()
== Timer.cs
namespace Timing [3-24] namespace Gathr.Timing
  enum TimerState [5-9] public enum TimerState
    member Idle [7-7] Idle
    member Fired [8-8] Fired
  class Timer [11-23] [Serializable] public class Timer
    field _a [15-15] private int _a, _b;
    field _b [15-15] private int _a, _b;
    method Fire [17-22] [Obsolete(\"Use FireAsync\")] public void Fire()
== timer.go
constant Idle [5-6] Idle State = iota
constant Fired [7-7] Fired
type State [10-11] type State int
struct Timer [13-18] type Timer struct
  field Due [15-16] Due int
  field state [17-17] state State
  method Fire [20-23] func (t *Timer) Fire()
function New [25-26] func New() *Timer
== Timer.java
class Timer [3-21] @SuppressWarnings(\"unused\") public class Timer
  field a [8-8] private int a, b;
  field b [8-8] private int a, b;
  enum State [10-14] public enum State
    member IDLE [12-12] IDLE
    member FIRED [13-13] FIRED
  method fire [16-20] @Override public void fire()
";

/// The symbols of `src`, a Rust file, as `code_changes` compares them.
fn compared(src: &str) -> Vec<compare::Sym> {
    let spec = lang::for_path("a.rs").unwrap();
    let tree = extract::parse(spec, src.as_bytes()).unwrap();
    let x = extract::extract(spec, src.as_bytes(), &tree);
    (x.symbols.into_iter())
        .map(|s| compare::Sym {
            id: s.id as i64,
            parent: s.parent.map(|p| p as i64),
            kind: s.kind.into(),
            name_path: s.name_path,
            lines: (s.start_line as i64, s.end_line as i64),
            signature: s.signature,
            own: s.own,
        })
        .collect()
}

/// Each difference as `what kind path`.
fn diffs(base: &str, now: &str) -> Vec<String> {
    (compare::compare(&compared(base), &compared(now)).into_iter())
        .map(|d| format!("{:?} {} {}", d.what, d.sym.kind, d.sym.name_path))
        .collect()
}

#[test]
fn the_same_code_in_crlf_is_unchanged_and_a_change_in_a_method_leaves_its_impl() {
    let base = SAMPLES[0].1;
    assert_eq!(
        diffs(base, &base.replace('\n', "\r\n")),
        Vec::<String>::new()
    );
    let now = base.replace("self.due = 0;", "self.due = 1;\n        self.due += 1;");
    assert_eq!(
        diffs(base, &now.replace('\n', "\r\n")),
        ["Changed method Timer/fire"]
    );
}

#[test]
fn new_changed_and_gone_symbols_are_told_apart() {
    let base = "fn a() {}\n\nfn b() {}\n\n#[cfg(unix)]\nfn c() {}\n#[cfg(windows)]\nfn c() {}\n";
    let now = "fn a() { 1; }\n\n#[cfg(unix)]\nfn c() {}\n#[cfg(windows)]\nfn c() { 2; }\n\n\
               impl S {\n    fn d() {}\n}\n";
    assert_eq!(
        diffs(base, now),
        [
            "Changed function a",
            "Changed function c",
            "New impl S",
            "Gone function b"
        ]
    );
}
