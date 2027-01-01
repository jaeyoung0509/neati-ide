//! SQLite storage shared by the Claude Code hooks, the command line and the Winc plugin.

use crate::review::{Review, Step};
use crate::{Result, clip, git};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS goals (
  id INTEGER PRIMARY KEY, title TEXT NOT NULL, root TEXT NOT NULL, base TEXT NOT NULL,
  status TEXT NOT NULL, created INTEGER NOT NULL, closed INTEGER);
CREATE UNIQUE INDEX IF NOT EXISTS one_open_goal ON goals(root) WHERE closed IS NULL;
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY, goal INTEGER NOT NULL REFERENCES goals(id), at INTEGER NOT NULL,
  agent TEXT NOT NULL, session TEXT NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL,
  ok INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS events_of_goal ON events(goal, id);
CREATE TABLE IF NOT EXISTS reviews (
  id INTEGER PRIMARY KEY, goal INTEGER NOT NULL REFERENCES goals(id), at INTEGER NOT NULL,
  tree TEXT NOT NULL, summary TEXT NOT NULL, steps TEXT NOT NULL, uncovered TEXT NOT NULL,
  added INTEGER NOT NULL, removed INTEGER NOT NULL, files INTEGER NOT NULL);
-- done: 0 new, 2 shown to the agent, 1 answered by a review
CREATE TABLE IF NOT EXISTS feedback (
  id INTEGER PRIMARY KEY, goal INTEGER NOT NULL REFERENCES goals(id), at INTEGER NOT NULL,
  step TEXT NOT NULL, place TEXT NOT NULL, text TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0);
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Working,
    Waiting,
    Approved,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Approved => "approved",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub id: i64,
    pub title: String,
    pub root: PathBuf,
    /// Tree of the working directory when the goal started.
    pub base: String,
    pub status: Status,
}

/// What is known about one recorded event before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent {
    pub agent: &'static str,
    pub session: String,
    pub kind: &'static str,
    pub text: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub at: i64,
    pub kind: String,
    pub text: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feedback {
    pub id: i64,
    pub step: String,
    pub place: String,
    pub text: String,
}

pub struct Store {
    db: Connection,
}

pub fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs() as i64)
}

/// `NEATI_GOAL_DB`, or `~/.neati-goal/goals.db`.
pub fn default_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("NEATI_GOAL_DB") {
        return Ok(path.into());
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(Path::new(&home).join(".neati-goal").join("goals.db"))
}

fn goal(row: &Row) -> rusqlite::Result<Goal> {
    let status: String = row.get(4)?;
    Ok(Goal {
        id: row.get(0)?,
        title: row.get(1)?,
        root: PathBuf::from(row.get::<_, String>(2)?),
        base: row.get(3)?,
        status: match status.as_str() {
            "approved" => Status::Approved,
            "waiting" => Status::Waiting,
            _ => Status::Working,
        },
    })
}

const GOAL: &str = "SELECT id, title, root, base, status FROM goals";

impl Store {
    /// Opens the database, readable by its owner only: it holds prompts and code.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|dir| !dir.exists()) {
            std::fs::create_dir_all(dir)?;
            restrict(dir, 0o700)?;
        }
        let db = Connection::open(path)?;
        restrict(path, 0o600)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db })
    }

    /// A number that changes whenever another connection has written.
    pub fn version(&self) -> Result<i64> {
        Ok(self
            .db
            .query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }

    pub fn open_goal(&self, root: &Path) -> Result<Option<Goal>> {
        let sql = format!("{GOAL} WHERE root = ? AND closed IS NULL");
        let found = self.db.query_row(&sql, [root.to_string_lossy()], goal);
        Ok(found.optional()?)
    }

    /// The open goal of `root`, or else the one closed last.
    pub fn latest_goal(&self, root: &Path) -> Result<Option<Goal>> {
        let sql = format!("{GOAL} WHERE root = ? ORDER BY closed IS NULL DESC, id DESC LIMIT 1");
        let found = self.db.query_row(&sql, [root.to_string_lossy()], goal);
        Ok(found.optional()?)
    }

    /// Starts a goal at the current state of the working directory.
    pub fn start_goal(&self, root: &Path, title: &str) -> Result<Goal> {
        if let Some(open) = self.open_goal(root)? {
            return Err(format!("goal {} is still open: {}", open.id, open.title).into());
        }
        let title = clip(title.trim().lines().next().unwrap_or_default(), 120);
        if title.is_empty() {
            return Err("a goal needs a title".into());
        }
        let base = git::snapshot(root)?;
        self.db.execute(
            "INSERT INTO goals (title, root, base, status, created) VALUES (?, ?, ?, 'working', ?)",
            params![title, root.to_string_lossy(), base, now()],
        )?;
        let id = self.db.last_insert_rowid();
        git::keep(root, &format!("{id}/base"), &base)?;
        Ok(self.open_goal(root)?.ok_or("the goal was closed")?)
    }

    pub fn set_status(&self, goal: i64, status: Status) -> Result<()> {
        let closed = (status == Status::Approved).then(now);
        self.db.execute(
            "UPDATE goals SET status = ?, closed = ? WHERE id = ?",
            params![status.name(), closed, goal],
        )?;
        Ok(())
    }

    pub fn rename(&self, goal: i64, title: &str) -> Result<()> {
        self.db.execute(
            "UPDATE goals SET title = ? WHERE id = ?",
            params![title, goal],
        )?;
        Ok(())
    }

    pub fn record(&self, goal: i64, event: &NewEvent) -> Result<()> {
        self.db.execute(
            "INSERT INTO events (goal, at, agent, session, kind, text, ok)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![
                goal,
                now(),
                event.agent,
                event.session,
                event.kind,
                event.text,
                event.ok
            ],
        )?;
        Ok(())
    }

    /// All events of a goal, oldest first.
    pub fn events(&self, goal: i64) -> Result<Vec<Event>> {
        let mut statement = (self.db)
            .prepare("SELECT at, kind, text, ok FROM events WHERE goal = ? ORDER BY id")?;
        let rows = statement.query_map([goal], |row| {
            Ok(Event {
                at: row.get(0)?,
                kind: row.get(1)?,
                text: row.get(2)?,
                ok: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn latest_review(&self, goal: i64) -> Result<Option<Review>> {
        let row = (self.db)
            .query_row(
                "SELECT id, tree, summary, steps, uncovered, added, removed, files
                 FROM reviews WHERE goal = ? ORDER BY id DESC LIMIT 1",
                [goal],
                |row| {
                    Ok((
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        Review {
                            id: row.get(0)?,
                            tree: row.get(1)?,
                            summary: row.get(2)?,
                            steps: Vec::new(),
                            uncovered: Vec::new(),
                            added: row.get(5)?,
                            removed: row.get(6)?,
                            files: row.get(7)?,
                        },
                    ))
                },
            )
            .optional()?;
        let Some((steps, uncovered, mut review)) = row else {
            return Ok(None);
        };
        review.steps = serde_json::from_str::<Vec<Step>>(&steps)?;
        review.uncovered = serde_json::from_str(&uncovered)?;
        Ok(Some(review))
    }

    /// Stores a review. The requests the agent has seen are done, and the goal waits for its user.
    pub fn save_review(&mut self, goal: &Goal, review: &Review) -> Result<i64> {
        let transaction = self.db.transaction()?;
        transaction.execute(
            "INSERT INTO reviews (goal, at, tree, summary, steps, uncovered, added, removed, files)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                goal.id,
                now(),
                review.tree,
                review.summary,
                serde_json::to_string(&review.steps)?,
                serde_json::to_string(&review.uncovered)?,
                review.added,
                review.removed,
                review.files
            ],
        )?;
        let id = transaction.last_insert_rowid();
        transaction.execute(
            "UPDATE feedback SET done = 1 WHERE goal = ? AND done = 2",
            [goal.id],
        )?;
        transaction.execute(
            "UPDATE goals SET status = 'waiting' WHERE id = ?",
            [goal.id],
        )?;
        transaction.commit()?;
        git::keep(
            &goal.root,
            &format!("{}/review-{id}", goal.id),
            &review.tree,
        )?;
        Ok(id)
    }

    pub fn add_feedback(&self, goal: i64, step: &str, place: &str, text: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO feedback (goal, at, step, place, text) VALUES (?, ?, ?, ?, ?)",
            params![goal, now(), step, place, text],
        )?;
        self.set_status(goal, Status::Working)
    }

    /// Notes that the agent has read these requests, so that its next review answers them.
    pub fn show_feedback(&self, requests: &[Feedback]) -> Result<()> {
        for request in requests {
            self.db
                .execute("UPDATE feedback SET done = 2 WHERE id = ?", [request.id])?;
        }
        Ok(())
    }

    /// Requests that no review has answered yet.
    pub fn open_feedback(&self, goal: i64) -> Result<Vec<Feedback>> {
        let mut statement = self.db.prepare(
            "SELECT id, step, place, text FROM feedback WHERE goal = ? AND done != 1 ORDER BY id",
        )?;
        let rows = statement.query_map([goal], |row| {
            Ok(Feedback {
                id: row.get(0)?,
                step: row.get(1)?,
                place: row.get(2)?,
                text: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict(_: &Path, _: u32) -> Result<()> {
    Ok(())
}
