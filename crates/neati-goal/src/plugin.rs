//! The main process of the Winc plugin: follows the database, draws the page and moves the editor.

use crate::language::Language;
use crate::page::{self, Mode, View};
use crate::wire;
use goal_core::review::{self, Review, Step};
use goal_core::store::{self, Event, Feedback, Goal, Status, Store};
use goal_core::{Result, git};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(700);

/// An editor tab that Winc keeps this process informed about.
struct Document {
    path: PathBuf,
    revision: u64,
}

/// What an answer from Winc continues.
enum Pending {
    /// Paste the command into the terminal that runs Claude Code.
    Terminals,
    Paste,
}

struct Plugin<W> {
    out: W,
    store: Store,
    root: Option<PathBuf>,
    pages: HashSet<String>,
    documents: HashMap<u64, Document>,
    pending: HashMap<u64, Pending>,
    sent: u64,
    goal: Option<Goal>,
    review: Option<Review>,
    events: Vec<Event>,
    requests: Vec<Feedback>,
    mode: Mode,
    at: Option<usize>,
    language: Language,
}

pub fn run() -> Result<()> {
    let store = Store::open(&store::default_path()?)?;
    let (sender, messages) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        while let Some(message) = wire::read(&mut input) {
            if sender.send(message).is_err() {
                return;
            }
        }
    });
    let mut plugin = Plugin::new(std::io::stdout(), store);
    let mut seen = plugin.store.version()?;
    loop {
        let done = match messages.recv_timeout(POLL) {
            Ok(message) if message["method"] == "winc/exit" => return Ok(()),
            Ok(message) => plugin.receive(&message),
            Err(mpsc::RecvTimeoutError::Timeout) => plugin.follow(&mut seen),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        };
        // One failure, such as a busy database, must not take the page down.
        if let Err(error) = done {
            eprintln!("neati-goal: {error}");
        }
    }
}

impl<W: std::io::Write> Plugin<W> {
    fn new(out: W, store: Store) -> Self {
        Self {
            out,
            store,
            root: None,
            pages: HashSet::new(),
            documents: HashMap::new(),
            pending: HashMap::new(),
            sent: 0,
            goal: None,
            review: None,
            events: Vec::new(),
            requests: Vec::new(),
            mode: Mode::default(),
            at: None,
            language: Language::default(),
        }
    }

    /// Reloads when another process has written to the database since `seen`.
    fn follow(&mut self, seen: &mut i64) -> Result<()> {
        let version = self.store.version()?;
        if version != *seen {
            self.reload()?;
            *seen = version;
        }
        Ok(())
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        Ok(wire::write(&mut self.out, &message)?)
    }

    fn request(&mut self, method: &str, params: Value, then: Option<Pending>) -> Result<()> {
        self.sent += 1;
        let id = self.sent;
        if let Some(then) = then {
            self.pending.insert(id, then);
        }
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        Ok(wire::write(&mut self.out, &message)?)
    }

    fn say(&mut self, english: &'static str, korean: &'static str) -> Result<()> {
        let message = self.language.pick(english, korean);
        self.notify("winc/notify", json!({"message": message}))
    }

    fn receive(&mut self, message: &Value) -> Result<()> {
        let params = &message["params"];
        let Some(method) = message["method"].as_str() else {
            return self.answered(message);
        };
        match method {
            "winc/initialize" | "winc/workspaceChanged" => {
                if method == "winc/initialize" {
                    self.language = language(params);
                }
                let path = params["workspace"]["path"].as_str();
                self.root = path.and_then(|path| git::root_of(Path::new(path)));
                self.at = None;
                self.reload()
            }
            "winc/settingsChanged" => {
                self.language = language(params);
                self.mark_all()?;
                self.draw()
            }
            "winc/pageOpened" => {
                self.pages.insert(text(params, "page"));
                self.draw()
            }
            "winc/pageClosed" => {
                self.pages.remove(&text(params, "page"));
                Ok(())
            }
            "winc/click" => self.click(&text(params, "id")),
            "winc/submit" => {
                let value = text(params, "value");
                self.ask_for_change(value.trim())
            }
            "winc/documentOpened" | "winc/documentChanged" => self.document(params),
            "winc/documentClosed" => {
                if let Some(id) = params["document"].as_u64() {
                    self.documents.remove(&id);
                }
                Ok(())
            }
            // Winc waits for an answer to every request.
            _ if message.get("id").is_some() => {
                let error = json!({"code": -32601, "message": "not supported"});
                let reply = json!({"jsonrpc": "2.0", "id": message["id"], "error": error});
                Ok(wire::write(&mut self.out, &reply)?)
            }
            _ => Ok(()),
        }
    }

    fn document(&mut self, params: &Value) -> Result<()> {
        let (Some(id), Some(revision)) = (params["document"].as_u64(), params["revision"].as_u64())
        else {
            return Ok(());
        };
        if let Some(path) = params["path"].as_str() {
            let path = PathBuf::from(path);
            self.documents.insert(id, Document { path, revision });
        } else if let Some(document) = self.documents.get_mut(&id) {
            document.revision = revision;
        }
        self.mark(id)
    }

    fn reload(&mut self) -> Result<()> {
        let before = self.review.as_ref().map(|review| review.id);
        self.goal = match &self.root {
            Some(root) => self.store.latest_goal(root)?,
            None => None,
        };
        (self.review, self.events, self.requests) = match &self.goal {
            Some(goal) => (
                self.store.latest_review(goal.id)?,
                self.store.events(goal.id)?,
                self.store.open_feedback(goal.id)?,
            ),
            None => Default::default(),
        };
        if self.review.as_ref().map(|review| review.id) != before {
            self.at = None;
            // After a correction only the changed part needs another look.
            let again = (self.review.as_ref()).is_some_and(|r| r.steps.iter().any(|s| s.fresh));
            self.mode = if again { Mode::Quick } else { Mode::Full };
        }
        self.mark_all()?;
        self.draw()
    }

    fn step(&self) -> Option<&Step> {
        let review = self.review.as_ref()?;
        let index = *page::visible(review, self.mode).get(self.at?)?;
        review.steps.get(index)
    }

    /// First line of the current step in the file as it is now, and whether that is certain.
    fn line(&self) -> Option<(PathBuf, usize, bool)> {
        let place = self.step()?.place.as_ref()?;
        let path = self.root.as_ref()?.join(&place.file);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let found = review::locate(place, &text);
        let line = found.as_ref().map_or(place.start, |lines| *lines.start());
        Some((path, line, found.is_some()))
    }

    fn draw(&mut self) -> Result<()> {
        let lost = self.line().is_some_and(|(.., found)| !found);
        let nodes = page::nodes(&View {
            goal: self.goal.as_ref(),
            review: self.review.as_ref(),
            events: &self.events,
            requests: &self.requests,
            mode: self.mode,
            at: self.at,
            lost,
            language: self.language,
        });
        for page in self.pages.clone() {
            self.notify("winc/render", json!({"page": page, "nodes": nodes}))?;
        }
        Ok(())
    }

    fn click(&mut self, id: &str) -> Result<()> {
        let (name, number) = id.split_once(':').unwrap_or((id, ""));
        match name {
            "next" => self.go(self.at.map_or(0, |at| at + 1)),
            "previous" => self.go(self.at.unwrap_or(0).saturating_sub(1)),
            "step" => self.go(number.parse()?),
            "open" => self.show(),
            "mode" => {
                self.mode = if number == "quick" {
                    Mode::Quick
                } else {
                    Mode::Full
                };
                self.at = None;
                self.mark_all()?;
                self.draw()
            }
            "diff" => self.diff(),
            "file" => {
                let file = (self.review.as_ref())
                    .and_then(|r| r.uncovered.get(number.parse::<usize>().ok()?));
                let Some(path) = self
                    .root
                    .as_ref()
                    .zip(file)
                    .map(|(root, file)| root.join(file))
                else {
                    return Ok(());
                };
                if !path.exists() {
                    return self.say("This file was deleted.", "삭제된 파일입니다.");
                }
                self.notify("winc/openFile", json!({"path": path}))
            }
            "approve" => {
                let Some(goal) = self
                    .goal
                    .as_ref()
                    .filter(|goal| goal.status == Status::Waiting)
                else {
                    return Ok(());
                };
                self.store.set_status(goal.id, Status::Approved)?;
                self.reload()
            }
            _ => Ok(()),
        }
    }

    fn go(&mut self, at: usize) -> Result<()> {
        let count = (self.review.as_ref()).map_or(0, |r| page::visible(r, self.mode).len());
        if at >= count {
            return Ok(());
        }
        self.at = Some(at);
        self.draw()?;
        self.mark_all()?;
        self.show()
    }

    /// Opens the code of the current step. Winc allows this only right after a click.
    fn show(&mut self) -> Result<()> {
        match self.line() {
            Some((path, line, _)) if path.exists() => self.notify(
                "winc/openFile",
                json!({"path": path, "line": line, "view": "text"}),
            ),
            _ => Ok(()),
        }
    }

    fn diff(&mut self) -> Result<()> {
        let (Some(goal), Some(place)) = (&self.goal, self.step().and_then(|s| s.place.as_ref()))
        else {
            return Ok(());
        };
        let before = git::show(&goal.root, &goal.base, &place.file).unwrap_or_default();
        let params = json!({
            "id": format!("goal-{}-{}", goal.id, place.file),
            "title": place.file,
            "left": {"title": self.language.pick("When the goal started", "Goal 시작 시점"), "text": before},
            "right": {"title": self.language.pick("Now", "현재"), "path": goal.root.join(&place.file)},
        });
        self.request("winc/showDiff", params, None)
    }

    fn mark_all(&mut self) -> Result<()> {
        for id in self.documents.keys().copied().collect::<Vec<_>>() {
            self.mark(id)?;
        }
        Ok(())
    }

    /// Writes the title of the current step behind its first line, and clears other documents.
    fn mark(&mut self, id: u64) -> Result<()> {
        let Some(document) = self.documents.get(&id) else {
            return Ok(());
        };
        let here = self.line().filter(|(path, ..)| *path == document.path);
        let items = match (here, self.step()) {
            (Some((_, line, _)), Some(step)) => {
                let (name, tone) = page::label(step.kind, self.language);
                json!([{"line": line, "text": format!("◀ {name}: {}", step.title), "tone": tone,
                        "icon": "winc:run", "tooltip": step.why}])
            }
            _ => json!([]),
        };
        let params = json!({"document": id, "revision": document.revision, "items": items});
        self.notify("winc/setDecorations", params)
    }

    fn ask_for_change(&mut self, request: &str) -> Result<()> {
        let (Some(goal), Some(step)) = (&self.goal, self.step()) else {
            return Ok(());
        };
        if request.is_empty() || goal.status == Status::Approved {
            return Ok(());
        }
        let place = step.place.as_ref().map(page::position).unwrap_or_default();
        self.store
            .add_feedback(goal.id, &step.title, &place, request)?;
        self.reload()?;
        self.request("winc/listTerminals", json!({}), Some(Pending::Terminals))
    }

    fn answered(&mut self, message: &Value) -> Result<()> {
        let Some(pending) = message["id"]
            .as_u64()
            .and_then(|id| self.pending.remove(&id))
        else {
            return Ok(());
        };
        let saved = |plugin: &mut Self| {
            plugin.say(
                "Your request is saved. Run /neati:fix in Claude Code.",
                "수정 요청을 저장했습니다. Claude Code에서 /neati:fix 를 실행하세요.",
            )
        };
        match pending {
            Pending::Terminals => {
                let list = message["result"]["terminals"].as_array();
                let tab = list.and_then(|list| claude(list)).cloned();
                match tab {
                    Some(tab) => {
                        let params = json!({"tab": tab, "text": "/neati:fix", "show": true});
                        self.request("winc/pasteTerminalText", params, Some(Pending::Paste))
                    }
                    None => saved(self),
                }
            }
            Pending::Paste if message.get("error").is_some() => saved(self),
            Pending::Paste => self.say(
                "/neati:fix is in the Claude terminal. Press Enter there to start.",
                "Claude 터미널에 /neati:fix 를 넣었습니다. Enter를 누르면 시작합니다.",
            ),
        }
    }
}

/// The terminal that runs Claude Code. A title may only mention it, so the process counts more.
fn claude(terminals: &[Value]) -> Option<&Value> {
    let names = |terminal: &Value, key: &str| {
        let name = terminal[key].as_str().unwrap_or_default();
        name.to_lowercase().contains("claude")
    };
    let found = (terminals.iter())
        .filter(|terminal| names(terminal, "process") || names(terminal, "title"))
        .max_by_key(|terminal| (names(terminal, "process"), terminal["active"] == true));
    found.map(|terminal| &terminal["tab"])
}

fn language(params: &Value) -> Language {
    Language::of_setting(params["settings"]["language"].as_str())
}

fn text(params: &Value, key: &str) -> String {
    params[key].as_str().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests;
