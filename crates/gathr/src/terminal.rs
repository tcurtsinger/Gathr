//! Terminals beside the chat: shells the service runs on a pseudo console (ConPTY on Windows), so
//! they keep running while the window is closed and every window, and later the chat's agents, see
//! the same one. Each belongs to a chat. What one printed is kept, and saved under the data folder
//! with its tab, so after a restart the tab and its output come back, ended, to run again.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::Error;
use crate::ids::{now_us, ulid};
use crate::platform::env::Vars;

/// What is kept of what a terminal printed: its last bytes.
const KEPT: usize = 1 << 20;
/// Running terminals an agent may have started in one chat.
pub const AGENT_MOST: usize = 5;
/// The last lines of what a command printed that its agent is told when it ends.
const LAST_LINES: usize = 40;
/// How long an ended command's output may take to drain before its end is told without the rest.
const DRAIN: std::time::Duration = std::time::Duration::from_secs(2);

/// A terminal as the window and the agents see it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    pub chat: String,
    /// The tab's name: "Terminal", or the command an agent ran.
    pub name: String,
    pub folder: PathBuf,
    /// The agent that started it; none for the person's.
    pub agent: Option<String>,
    /// The command it runs in place of a shell the person types in.
    pub command: Option<String>,
    pub running: bool,
    /// How it ended, when it told.
    pub code: Option<u32>,
    pub created_us: i64,
    /// The agent's turn that ran it, whose message shows it while it runs. None for the person's, and in a terminal
    /// saved before it was kept: a missing field loads as none.
    pub turn: Option<String>,
    /// When its latest run began and ended.
    pub began_us: Option<i64>,
    pub ended_us: Option<i64>,
}

/// What changed, for the windows showing a chat: its list of terminals, or a terminal's output.
#[derive(Clone)]
pub enum Out {
    Listed(Arc<str>),
    Printed(Arc<str>, Arc<str>, Arc<[u8]>),
}

/// An agent's command that ended by itself, not stopped: the terminal, and its last lines as plain text.
#[derive(Clone)]
pub struct Ended {
    pub info: Info,
    pub last: String,
}

/// The most of a command's name a wake's words show.
const NAME_CHARS: usize = 80;
const WAKE: &str = "The terminal \"";
const NO_CODE: &str = "\" ended by itself, without saying how.";
const CODE: &str = "\" ended by itself, with exit code ";
const ID: &str = "; its id is ";
const FOR: &str = ", for terminal_read.";

impl Ended {
    /// Gathr's words to the agent its end wakes: how it ended, where it ran and its id, then its last lines, keys and
    /// secrets hidden as `terminal_read` hides them. `woke` reads the first of them back for the window.
    pub fn words(&self) -> String {
        let info = &self.info;
        let name: String = info
            .name
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(NAME_CHARS)
            .collect();
        let how = match info.code {
            Some(code) => format!("{CODE}{code}."),
            None => NO_CODE.to_string(),
        };
        let last = match self.last.is_empty() {
            true => "It printed nothing.".to_string(),
            false => format!("Its last lines:\n{}", crate::redact::redact(&self.last)),
        };
        let folder = info.folder.display();
        format!(
            "{WAKE}{name}{how}\n\nYou ran it in {folder}{ID}{}{FOR}\n\n{last}",
            info.id
        )
    }
}

/// What the window shows of a wake's words (`Ended::words`): the command's name, how it ended and the terminal's id,
/// as `{name, code, id}`; none for other words. A name may hold `"`.
pub fn woke(words: &str) -> Option<serde_json::Value> {
    let mut lines = words.lines();
    let first = lines.next()?.strip_prefix(WAKE)?;
    let (name, code) = match first.strip_suffix(NO_CODE) {
        Some(name) => (name, None),
        None => {
            let (name, code) = first.rsplit_once(CODE)?;
            (name, Some(code.strip_suffix('.')?.parse::<u32>().ok()?))
        }
    };
    let id = lines.nth(1)?.rsplit_once(ID)?.1.strip_suffix(FOR)?;
    Some(serde_json::json!({ "name": name, "code": code, "id": id }))
}

struct Term {
    info: Info,
    kept: VecDeque<u8>,
    /// Every byte it printed since it started, kept or not: where a read left off.
    printed: u64,
    /// `printed` as its latest run began: what that run printed comes after.
    began: u64,
    size: (u16, u16),
    /// While it runs: what is typed, in order, to its own thread, as a write blocks while the program doesn't read.
    writer: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    master: Option<Box<dyn MasterPty + Send>>,
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    /// Stop, or a Ctrl+C typed to it, ended it: how it ended says nothing, and its agent isn't told.
    stopped: bool,
    /// `terminal_run` is still waiting to answer: an end now is in its answer, so its agent isn't woken for it.
    watched: bool,
}

/// Every terminal, shared by the window's sockets and the agents' tools. Cloning shares them.
#[derive(Clone)]
pub struct Terminals {
    dir: PathBuf,
    terms: Arc<Mutex<HashMap<String, Term>>>,
    out: broadcast::Sender<Out>,
    /// Apart from `out`, so a terminal printing fast can't push an end out of a slow listener's reach.
    ends: broadcast::Sender<Ended>,
    /// The agents' commands still running as the service last stopped, found at load.
    cut: Arc<[Info]>,
}

impl Terminals {
    /// The terminals saved in `dir`, each ended: none runs until asked again.
    pub fn load(dir: PathBuf) -> Terminals {
        let (mut terms, mut cut) = (HashMap::new(), Vec::new());
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let read = std::fs::read(&path).ok();
            let Some(mut info) = read.and_then(|b| serde_json::from_slice::<Info>(&b).ok()) else {
                continue;
            };
            let log = path.with_extension("log");
            // Still running as the service stopped: it ended about when its output was last saved.
            let stopped_running = info.running && info.ended_us.is_none();
            if stopped_running {
                let saved = std::fs::metadata(&log).and_then(|m| m.modified()).ok();
                let since = saved.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                info.ended_us = Some(since.map_or_else(now_us, |d| d.as_micros() as i64));
            }
            info.running = false;
            if stopped_running && info.agent.is_some() {
                cut.push(info.clone());
            }
            let kept = std::fs::read(log).unwrap_or_default();
            let term = Term {
                info,
                printed: kept.len() as u64,
                began: 0,
                kept: kept.into(),
                size: (80, 24),
                writer: None,
                master: None,
                killer: None,
                stopped: false,
                watched: false,
            };
            terms.insert(term.info.id.clone(), term);
        }
        Terminals {
            dir,
            terms: Arc::new(Mutex::new(terms)),
            out: broadcast::channel(256).0,
            ends: broadcast::channel(64).0,
            cut: cut.into(),
        }
    }

    /// The agents' commands the last stop ended as they ran: each gets a carry-on (`gathr::carry`).
    pub fn cut(&self) -> &[Info] {
        &self.cut
    }

    /// Their carry-ons are saved: they are saved ended, so the next start reads them so.
    pub fn settle(&self) {
        for info in self.cut.iter() {
            self.save(info, None);
        }
    }

    /// The agents' commands running now that nobody stopped.
    pub fn agents_running(&self) -> Vec<Info> {
        let terms = self.terms.lock().unwrap();
        let running = terms.values().filter(|t| t.info.running && !t.stopped);
        let agents = running.filter(|t| t.info.agent.is_some());
        agents.map(|t| t.info.clone()).collect()
    }

    pub fn watch(&self) -> broadcast::Receiver<Out> {
        self.out.subscribe()
    }

    /// Each agent's command that ends by itself.
    pub fn ends(&self) -> broadcast::Receiver<Ended> {
        self.ends.subscribe()
    }

    /// The chat's terminals, oldest first.
    pub fn list(&self, chat: &str) -> Vec<Info> {
        let terms = self.terms.lock().unwrap();
        let mut list: Vec<Info> = terms
            .values()
            .filter(|t| t.info.chat == chat)
            .map(|t| t.info.clone())
            .collect();
        list.sort_by_key(|i| i.created_us);
        list
    }

    pub fn info(&self, id: &str) -> Option<Info> {
        self.terms.lock().unwrap().get(id).map(|t| t.info.clone())
    }

    /// What it printed and still keeps.
    pub fn kept(&self, id: &str) -> Vec<u8> {
        let terms = self.terms.lock().unwrap();
        let kept = terms.get(id).map(|t| t.kept.iter().copied().collect());
        kept.unwrap_or_default()
    }

    /// What it printed after `since` (a mark an earlier read gave, or from what it keeps), as plain
    /// text, and the mark to read on from.
    pub fn since(&self, id: &str, since: Option<u64>) -> Option<(String, u64)> {
        let terms = self.terms.lock().unwrap();
        let t = terms.get(id)?;
        let first = t.printed - t.kept.len() as u64;
        let from = since.unwrap_or(first).clamp(first, t.printed);
        let bytes: Vec<u8> = t
            .kept
            .iter()
            .skip((from - first) as usize)
            .copied()
            .collect();
        Some((plain(&bytes), t.printed))
    }

    /// Starts a terminal in `folder`: a shell, or `command` in one, for the agent's `turn` when an agent ran it. Its id.
    pub fn open(
        &self,
        chat: &str,
        folder: &Path,
        agent: Option<&str>,
        turn: Option<&str>,
        command: Option<&str>,
        vars: Vars,
    ) -> Result<String, Error> {
        if let Some(agent) = agent {
            let terms = self.terms.lock().unwrap();
            let theirs = terms.values().filter(|t| {
                t.info.chat == chat && t.info.running && t.info.agent.as_deref() == Some(agent)
            });
            if theirs.count() >= AGENT_MOST {
                let why = format!("{AGENT_MOST} terminals of yours already run in this chat");
                return Err(Error::Refused(why));
            }
        }
        let now = now_us();
        let info = Info {
            id: ulid(now),
            chat: chat.into(),
            name: command.unwrap_or("Terminal").into(),
            folder: folder.into(),
            agent: agent.map(Into::into),
            command: command.map(Into::into),
            running: false,
            code: None,
            created_us: now,
            turn: turn.map(Into::into),
            began_us: None,
            ended_us: None,
        };
        let id = info.id.clone();
        let term = Term {
            info,
            kept: VecDeque::new(),
            printed: 0,
            began: 0,
            size: (80, 24),
            writer: None,
            master: None,
            killer: None,
            stopped: false,
            watched: agent.is_some(),
        };
        self.terms.lock().unwrap().insert(id.clone(), term);
        if let Err(e) = self.start(&id, vars) {
            self.terms.lock().unwrap().remove(&id);
            return Err(e);
        }
        Ok(id)
    }

    /// Runs an ended terminal again in its tab, under what it printed before.
    pub fn again(&self, id: &str, vars: Vars) -> Result<(), Error> {
        let running = self.info(id).map(|i| i.running);
        match running {
            None => Err(Error::Refused("No such terminal".into())),
            Some(true) => Ok(()),
            Some(false) => self.start(id, vars),
        }
    }

    fn start(&self, id: &str, vars: Vars) -> Result<(), Error> {
        let (folder, command, size) = {
            let terms = self.terms.lock().unwrap();
            let t = terms
                .get(id)
                .ok_or_else(|| Error::Other("No such terminal".into()))?;
            (t.info.folder.clone(), t.info.command.clone(), t.size)
        };
        let failed = |e: Box<dyn std::error::Error>| Error::Other(e.to_string());
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                cols: size.0,
                rows: size.1,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| failed(e.into()))?;
        let mut cmd = shell(&vars, command.as_deref());
        cmd.cwd(&folder);
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| failed(e.into()))?;
        drop(pair.slave);
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| failed(e.into()))?;
        let mut writer = pair.master.take_writer().map_err(|e| failed(e.into()))?;
        let (typed, keys) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for bytes in keys {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        {
            let mut terms = self.terms.lock().unwrap();
            let t = terms
                .get_mut(id)
                .ok_or_else(|| Error::Other("No such terminal".into()))?;
            t.killer = Some(child.clone_killer());
            t.writer = Some(typed);
            t.master = Some(pair.master);
            t.info.running = true;
            t.info.code = None;
            (t.info.began_us, t.info.ended_us) = (Some(now_us()), None);
            t.stopped = false;
            t.began = t.printed;
            self.save(&t.info, None);
            let _ = self.out.send(Out::Listed(t.info.chat.as_str().into()));
        }
        let me = self.clone();
        let read_id = id.to_string();
        let (drained, read_all) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            me.read(&read_id, reader);
            let _ = drained.send(());
        });
        let me = self.clone();
        let id = id.to_string();
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|s| s.exit_code());
            me.close_console(&id);
            // The wait and the reader run apart: its last lines are in only once the reader has drained. Until then
            // it still runs, so Run again can't start a second run under this one's end.
            let _ = read_all.recv_timeout(DRAIN);
            me.ended(&id, code);
        });
        Ok(())
    }

    fn read(&self, id: &str, mut reader: Box<dyn Read + Send>) {
        let mut buf = [0u8; 16 * 1024];
        // portable-pty enables ConPTY's inherit-cursor flag without an opt-out. Answer its first
        // position query here, and keep it out of xterm so a window cannot answer it a second time.
        let mut cursor = cfg!(windows);
        let mut pending = Vec::new();
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            pending.extend_from_slice(&buf[..n]);
            let mut held = 0;
            if cursor {
                const QUERY: &[u8] = b"\x1b[6n";
                if let Some(at) = pending.windows(QUERY.len()).position(|w| w == QUERY) {
                    pending.drain(at..at + QUERY.len());
                    if self.input(id, b"\x1b[1;1R").is_err() {
                        break;
                    }
                    cursor = false;
                } else {
                    held = (1..QUERY.len())
                        .rev()
                        .find(|&n| pending.ends_with(&QUERY[..n]))
                        .unwrap_or(0);
                }
            }
            let printed = pending.len() - held;
            let bytes = &pending[..printed];
            let mut terms = self.terms.lock().unwrap();
            let Some(t) = terms.get_mut(id) else { break };
            t.kept.extend(bytes);
            t.printed += bytes.len() as u64;
            let over = t.kept.len().saturating_sub(KEPT);
            t.kept.drain(..over);
            let chat: Arc<str> = t.info.chat.as_str().into();
            let _ = self.out.send(Out::Printed(chat, id.into(), bytes.into()));
            pending.drain(..printed);
        }
    }

    /// Closing the console ends the reader on Windows, where the shell's end doesn't.
    fn close_console(&self, id: &str) {
        let mut terms = self.terms.lock().unwrap();
        let Some(t) = terms.get_mut(id) else { return };
        t.writer = None;
        t.master = None;
        t.killer = None;
    }

    /// The run ended: saved and listed so, and an agent's run that ended by itself told to whoever waits on `ends`,
    /// with its last lines.
    fn ended(&self, id: &str, code: Option<u32>) {
        let mut terms = self.terms.lock().unwrap();
        let Some(t) = terms.get_mut(id) else { return };
        t.info.running = false;
        t.info.code = code.filter(|_| !t.stopped);
        t.info.ended_us = Some(now_us());
        self.save(&t.info, Some(&t.kept));
        let _ = self.out.send(Out::Listed(t.info.chat.as_str().into()));
        if t.stopped || t.watched || t.info.agent.is_none() {
            return;
        }
        let first = t.printed - t.kept.len() as u64;
        let skip = t.began.saturating_sub(first) as usize;
        let text = plain(&t.kept.iter().skip(skip).copied().collect::<Vec<u8>>());
        let lines: Vec<&str> = text.trim_end().lines().collect();
        let last = lines[lines.len().saturating_sub(LAST_LINES)..].join("\n");
        let _ = self.ends.send(Ended {
            info: t.info.clone(),
            last,
        });
    }

    /// `terminal_run` answers now: how it is, read as the watch ends, so an end after is told by a wake and one before
    /// only in the answer.
    pub fn answered(&self, id: &str) -> Option<Info> {
        let mut terms = self.terms.lock().unwrap();
        let t = terms.get_mut(id)?;
        t.watched = false;
        Some(t.info.clone())
    }

    /// Keys the person, or an agent, typed, handed to its writing thread without waiting. A Ctrl+C among them stops it,
    /// as Stop does.
    pub fn input(&self, id: &str, bytes: &[u8]) -> Result<(), Error> {
        let mut terms = self.terms.lock().unwrap();
        let ended = || Error::Refused("That terminal has ended".into());
        let Term {
            writer, stopped, ..
        } = terms.get_mut(id).ok_or_else(ended)?;
        let writer = writer.as_ref().ok_or_else(ended)?;
        *stopped |= bytes.contains(&0x03);
        writer.send(bytes.to_vec()).map_err(|_| ended())
    }

    /// The size the window shows it at. The last window to say wins.
    pub fn resize(&self, id: &str, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(2, 1000), rows.clamp(1, 500));
        let mut terms = self.terms.lock().unwrap();
        let Some(t) = terms.get_mut(id) else { return };
        t.size = (cols, rows);
        if let Some(master) = &t.master {
            let size = PtySize {
                cols,
                rows,
                pixel_width: 0,
                pixel_height: 0,
            };
            let _ = master.resize(size);
        }
    }

    /// Ends what it runs; the tab stays, with its output.
    pub fn stop(&self, id: &str) {
        let mut terms = self.terms.lock().unwrap();
        let Some(t) = terms.get_mut(id) else { return };
        if let Some(killer) = t.killer.as_mut() {
            t.stopped = true;
            let _ = killer.kill();
        }
    }

    /// Ends it and forgets it, tab and output.
    pub fn close(&self, id: &str) {
        self.stop(id);
        let Some(t) = self.terms.lock().unwrap().remove(id) else {
            return;
        };
        let _ = std::fs::remove_file(self.dir.join(format!("{id}.json")));
        let _ = std::fs::remove_file(self.dir.join(format!("{id}.log")));
        let _ = self.out.send(Out::Listed(t.info.chat.as_str().into()));
    }

    /// Ends what a chat being archived runs.
    pub fn stop_chat(&self, chat: &str) {
        for info in self.list(chat).iter().filter(|i| i.running) {
            self.stop(&info.id);
        }
    }

    /// Every terminal of a chat being deleted.
    pub fn close_chat(&self, chat: &str) {
        for info in self.list(chat) {
            self.close(&info.id);
        }
    }

    /// The service is stopping: each is saved with what it printed, and one that runs is ended with
    /// no word, so it stays saved running: the next start (`load`) reads which the stop ended, a crash
    /// alike. One stopped already is saved ended.
    pub fn stop_all(&self) {
        let terms = std::mem::take(&mut *self.terms.lock().unwrap());
        for mut t in terms.into_values().filter(|t| t.info.running) {
            if t.stopped {
                (t.info.running, t.info.ended_us) = (false, Some(now_us()));
            }
            self.save(&t.info, Some(&t.kept));
            if let Some(killer) = t.killer.as_mut() {
                let _ = killer.kill();
            }
        }
    }

    fn save(&self, info: &Info, kept: Option<&VecDeque<u8>>) {
        let _ = std::fs::create_dir_all(&self.dir);
        let path = self.dir.join(format!("{}.json", info.id));
        if let Ok(json) = serde_json::to_vec(info) {
            let _ = std::fs::write(&path, json);
        }
        if let Some(kept) = kept {
            let (a, b) = kept.as_slices();
            let _ = std::fs::write(path.with_extension("log"), [a, b].concat());
        }
    }
}

/// The person's shell, or `command` run by it, on a pseudo console.
fn shell(vars: &Vars, command: Option<&str>) -> CommandBuilder {
    let (program, args) = shell_program(vars, command);
    let mut cmd = CommandBuilder::new(program);
    cmd.args(args);
    cmd.env_clear();
    for (k, v) in vars {
        cmd.env(k, v);
    }
    if !cfg!(windows) {
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
    }
    cmd
}

/// The person's shell and its arguments, to run `command` in it or, with none, to type in: on Windows PowerShell 7
/// where it's installed, else Windows PowerShell; elsewhere the login shell. A wait's check runs in it too.
pub fn shell_program(vars: &Vars, command: Option<&str>) -> (PathBuf, Vec<String>) {
    let var = |name: &str| {
        let found = vars.iter().find(|(k, _)| k.eq_ignore_ascii_case(name));
        found.map(|(_, v)| v.clone())
    };
    let (program, mut args, run) = if cfg!(windows) {
        let path = var("PATH").unwrap_or_default();
        let pwsh = crate::platform::find_program("pwsh", &path);
        let program = pwsh.unwrap_or_else(|| PathBuf::from("powershell.exe"));
        (program, vec!["-NoLogo".to_string()], "-Command")
    } else {
        let program = var("SHELL").unwrap_or_else(|| OsString::from("/bin/sh"));
        (PathBuf::from(program), vec!["-l".to_string()], "-c")
    };
    if let Some(command) = command {
        args.extend([run.to_string(), command.to_string()]);
    }
    (program, args)
}

/// What a terminal printed as a person reads it: without colours and other escapes, a line redrawn
/// in place (`\r`, a progress bar) as it was last drawn.
pub fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI: parameters, then one final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC and the like: to BEL or ESC \.
                Some(']' | 'P' | '_' | '^') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => {
                let start = out.rfind('\n').map_or(0, |n| n + 1);
                out.truncate(start);
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A terminal saved before its turn and times were kept still loads, ended, with its output.
    #[test]
    fn a_terminal_saved_without_its_turn_still_loads() {
        let dir = std::env::temp_dir().join(format!("gathr-terminals-{}", crate::ids::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let id = "01JZ0000000000000000000000";
        let old = serde_json::json!({
            "id": id, "chat": "chat", "name": "npm run dev", "folder": "/tmp", "agent": "ann",
            "command": "npm run dev", "running": true, "code": null, "created_us": 1_700_000_000_000_000_i64,
        });
        std::fs::write(dir.join(format!("{id}.json")), old.to_string()).unwrap();
        std::fs::write(dir.join(format!("{id}.log")), "ready\r\n").unwrap();
        let terminals = Terminals::load(dir.clone());
        let info = terminals.info(id).expect("the old terminal loads");
        assert_eq!(info.agent.as_deref(), Some("ann"));
        assert!(!info.running && info.turn.is_none() && info.began_us.is_none());
        assert!(info.ended_us.is_some(), "it ended as the service stopped");
        assert_eq!(terminals.kept(id), b"ready\r\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_secret_in_an_ended_commands_last_lines_is_hidden() {
        let info = serde_json::json!({
            "id": "t", "chat": "chat", "name": "npm run dev", "folder": "/tmp", "agent": "ann",
            "command": "npm run dev", "running": false, "code": 0, "created_us": 0,
        });
        let last = "ready\nkey sk-ant-api03-abcdefghijklmnopqrst".to_string();
        let words = Ended {
            info: serde_json::from_value(info).unwrap(),
            last,
        }
        .words();
        assert!(
            !words.contains("sk-ant-api03") && words.contains("ready"),
            "{words}"
        );
    }

    /// The person's command ending by itself tells no end; an agent's does, each run once, with its own last lines.
    #[test]
    fn only_an_agents_command_tells_its_end_once_a_run() {
        let dir = std::env::temp_dir().join(format!("gathr-terminals-{}", crate::ids::uuid()));
        let terminals = Terminals::load(dir.clone());
        let mut ends = terminals.ends();
        let vars: Vars = std::env::vars_os().collect();
        let here = std::env::temp_dir();
        // Answered at once, as terminal_run would be: these end after.
        let open = |agent, command: String| {
            let opened = terminals.open("chat", &here, agent, None, Some(&command), vars.clone());
            let id = opened.unwrap();
            terminals.answered(&id);
            id
        };
        let later = match cfg!(windows) {
            true => "Start-Sleep 1; echo",
            false => "sleep 1; echo",
        };
        let mut next = || {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                match ends.try_recv() {
                    Ok(ended) => break ended,
                    Err(_) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(50))
                    }
                    Err(e) => panic!("no end told: {e}"),
                }
            }
        };
        open(None, format!("{later} the-persons"));
        let theirs = open(Some("ann"), format!("{later} the-agents"));
        let ended = next();
        assert_eq!(ended.info.id, theirs);
        assert!(
            ended.last.trim_end().ends_with("the-agents"),
            "{}",
            ended.last
        );

        // Run again in its tab: told once more, with only what this run printed.
        terminals.again(&theirs, vars.clone()).unwrap();
        let again = next();
        assert_eq!(again.info.id, theirs);
        assert_eq!(
            again.last.matches("the-agents").count(),
            1,
            "{}",
            again.last
        );
        std::thread::sleep(Duration::from_secs(3));
        assert!(ends.try_recv().is_err(), "a run told twice");
        terminals.close_chat("chat");
        let _ = std::fs::remove_dir_all(dir);
    }
}
