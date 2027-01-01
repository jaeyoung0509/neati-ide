//! Snapshots and diffs through the `git` program.
//!
//! A snapshot is a tree object of the whole working directory, with untracked files that are not
//! ignored. It is written through a copy of the index, so the user's index and files stay untouched.

use crate::Result;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(root);
    // Set when running inside a git hook; they would redirect every call below.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        command.env_remove(name);
    }
    command
}

fn run(command: &mut Command) -> Result<String> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The closest directory at or above `from` that holds `.git`.
pub fn root_of(from: &Path) -> Option<PathBuf> {
    let from = from.canonicalize().ok()?;
    from.ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Writes the working directory as a tree and returns its id.
pub fn snapshot(root: &Path) -> Result<String> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let index = run(command(root).args(["rev-parse", "--git-path", "index"]))?;
    let index = root.join(index.trim_end_matches('\n'));
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let copy = index.with_file_name(format!("neati-goal-{}-{count}.index", std::process::id()));
    let result = (|| {
        let with_copy = |args: &[&str]| run(command(root).args(args).env("GIT_INDEX_FILE", &copy));
        if index.exists() {
            copy_index(&index, &copy)?;
        } else {
            with_copy(&["read-tree", "--empty"])?;
        }
        with_copy(&["add", "-A", "--", "."])?;
        Ok(with_copy(&["write-tree"])?.trim().to_owned())
    })();
    let _ = std::fs::remove_file(&copy);
    result
}

/// Copies the index with its modification time: git compares that with the files to find the ones
/// that may have changed right after the index was written.
fn copy_index(from: &Path, to: &Path) -> Result<()> {
    std::fs::copy(from, to)?;
    let modified = std::fs::metadata(from)?.modified()?;
    let file = std::fs::File::options().write(true).open(to)?;
    Ok(file.set_modified(modified)?)
}

/// Keeps `tree` from being garbage collected, under `refs/neati-goal/<name>`.
pub fn keep(root: &Path, name: &str, tree: &str) -> Result<()> {
    run(command(root).args(["update-ref", &format!("refs/neati-goal/{name}"), tree]))?;
    Ok(())
}

/// Text of `file` in `tree`, or `None` when the tree does not hold it.
pub fn show(root: &Path, tree: &str, file: &str) -> Option<String> {
    run(command(root).args(["show", &format!("{tree}:{file}")])).ok()
}

/// One changed file with the changed line ranges of its new side.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileDiff {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub deleted: bool,
    /// 1-based lines. A pure removal is given as the line it happened after.
    pub hunks: Vec<RangeInclusive<usize>>,
}

/// Changed files between two trees.
pub fn diff(root: &Path, old: &str, new: &str) -> Result<Vec<FileDiff>> {
    let text = run(command(root)
        .args([
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
            "--inter-hunk-context=0",
            "--no-color",
        ])
        .args([
            "--no-renames",
            "--unified=0",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            old,
            new,
            "--",
        ]))?;
    Ok(parse(&text))
}

fn parse(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    // Lines left in the current hunk. Content may itself look like a header.
    let (mut old_left, mut new_left) = (0, 0);
    for line in text.lines() {
        if old_left + new_left > 0 {
            let Some(file) = files.last_mut() else {
                continue;
            };
            match line.as_bytes().first() {
                Some(b'-') => {
                    old_left -= usize::from(old_left > 0);
                    file.removed += 1;
                }
                Some(b'+') => {
                    new_left -= usize::from(new_left > 0);
                    file.added += 1;
                }
                _ => {}
            }
        } else if let Some(sides) = line.strip_prefix("diff --git ") {
            files.push(FileDiff {
                path: path(sides),
                ..FileDiff::default()
            });
        } else if line.starts_with("deleted file mode") {
            if let Some(file) = files.last_mut() {
                file.deleted = true;
            }
        } else if let Some((old, new)) = hunk(line)
            && let Some(file) = files.last_mut()
        {
            (old_left, new_left) = (old.1, new.1);
            let start = new.0.max(1);
            file.hunks.push(start..=start + new.1.max(1) - 1);
        }
    }
    files
}

/// The path in `a/P b/P`. Without renames both sides are the same. Git quotes special characters.
fn path(sides: &str) -> String {
    let side = sides.get(..sides.len() / 2).unwrap_or(sides);
    let Some(quoted) = side.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return side.strip_prefix("a/").unwrap_or(side).to_owned();
    };
    let mut path = String::new();
    let mut characters = quoted.strip_prefix("a/").unwrap_or(quoted).chars();
    while let Some(c) = characters.next() {
        path.push(match c {
            '\\' => match characters.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some(other) => other,
                None => break,
            },
            _ => c,
        });
    }
    path
}

/// Reads `@@ -a,b +c,d @@` as `((a, b), (c, d))`.
fn hunk(line: &str) -> Option<((usize, usize), (usize, usize))> {
    let mut parts = line.strip_prefix("@@ ")?.split(' ');
    let mut side = |sign| {
        let part = parts.next()?.strip_prefix(sign)?;
        let (start, count) = part.split_once(',').unwrap_or((part, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some((side('-')?, side('+')?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_that_looks_like_a_header_stays_content() {
        let text = "diff --git a/a b.sql b/a b.sql\nindex 1..2 100644\n--- a/a b.sql\n+++ b/a b.sql\n\
                    @@ -1 +1,2 @@\n--- old comment\n+++ x\n+@@ -1 +1 @@\n@@ -9,2 +10,0 @@ fn\n-a\n-b\n";
        assert_eq!(
            parse(text),
            [FileDiff {
                path: "a b.sql".into(),
                added: 2,
                removed: 3,
                deleted: false,
                hunks: vec![1..=2, 10..=10],
            }]
        );
    }

    #[test]
    fn quoted_paths_are_read_back() {
        assert_eq!(
            path(r#""a/say \"hi\"\\.rs" "b/say \"hi\"\\.rs""#),
            r#"say "hi"\.rs"#
        );
        assert_eq!(path("a/x b/y.rs b/x b/y.rs"), "x b/y.rs");
    }
}
