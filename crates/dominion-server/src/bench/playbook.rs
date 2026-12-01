//! A dominion-playbook checkout at a revision: its working tree, or a commit taken out of
//! git, and its files as the bench patches and sandboxes them.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// The top-level files an analyst's sandbox gets from the playbook.
pub const AGENT_FILES: [&str; 4] = ["AGENTS.md", "context", "skills", "data"];

/// A revision as `--rev` names it: a git revision, or `WORKTREE` for the working tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Rev {
    pub label: String,
    /// `None` is the working tree.
    pub rev: Option<String>,
    pub resolved_sha: String,
    pub dirty: bool,
}

pub fn is_worktree(rev: &str) -> bool {
    ["WORKTREE", "WORKING", "WT"].contains(&rev.to_uppercase().as_str())
}

pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("running git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} in {}: {}",
            args.join(" "),
            repo.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl Rev {
    pub fn resolve(repo: &Path, raw: &str) -> Result<Self, String> {
        if is_worktree(raw) {
            let sha = git(repo, &["rev-parse", "--short", "HEAD"])?
                .trim()
                .to_string();
            let dirty = !git(repo, &["status", "--porcelain"])?.trim().is_empty();
            return Ok(Self {
                label: format!("worktree({sha}{})", if dirty { "+dirty" } else { "" }),
                rev: None,
                resolved_sha: sha,
                dirty,
            });
        }
        let sha = git(repo, &["rev-parse", "--short", raw])?
            .trim()
            .to_string();
        Ok(Self {
            label: if raw == sha {
                sha.clone()
            } else {
                format!("{raw}({sha})")
            },
            rev: Some(raw.into()),
            resolved_sha: sha,
            dirty: false,
        })
    }
}

/// `git diff --stat` from `a` to `b`.
pub fn diff_stat(repo: &Path, a: &Rev, b: &Rev) -> String {
    let mut args = vec!["diff", "--stat"];
    match (&a.rev, &b.rev) {
        (Some(a), Some(b)) => args.extend([a.as_str(), b.as_str()]),
        (Some(a), None) => args.push(a),
        (None, Some(b)) => args.extend(["-R", b.as_str()]),
        (None, None) => return "(both revisions are working tree)".into(),
    }
    match git(repo, &args) {
        Ok(out) if out.trim().is_empty() => "(no diff)".into(),
        Ok(out) => out.trim().into(),
        Err(e) => e,
    }
}

/// The playbook's files at a revision, in a directory: the checkout itself for the
/// working tree, else a temporary copy of the commit's tree.
pub struct Snapshot {
    pub dir: PathBuf,
    pub label: String,
    _temp: Option<tempfile::TempDir>,
}

impl Snapshot {
    pub fn new(repo: &Path, rev: Option<&str>) -> Result<Self, String> {
        match rev.filter(|r| !is_worktree(r)) {
            None => Ok(Self {
                dir: repo.to_path_buf(),
                label: "working-tree".into(),
                _temp: None,
            }),
            Some(rev) => {
                let temp = tempfile::Builder::new()
                    .prefix("dominion-bench-playbook-")
                    .tempdir()
                    .map_err(|e| e.to_string())?;
                extract(repo, rev, &[], temp.path())?;
                Ok(Self {
                    dir: temp.path().to_path_buf(),
                    label: rev.into(),
                    _temp: Some(temp),
                })
            }
        }
    }

    /// The text of the playbook file at `path` (normalized by [`playbook_path`]).
    pub fn read(&self, path: &str) -> Result<String, String> {
        let rel = playbook_path(path).ok_or_else(|| format!("{path}: not a playbook file"))?;
        let full = self.dir.join(&rel);
        std::fs::read_to_string(&full).map_err(|e| format!("{rel}@{}: {e}", self.label))
    }
}

/// `git archive REV [PATHS]` extracted into `dest`.
pub fn extract(repo: &Path, rev: &str, paths: &[&str], dest: &Path) -> Result<(), String> {
    let mut archive = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["archive", "--format=tar", rev])
        .args(paths)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("running git archive: {e}"))?;
    let stdout = archive.stdout.take().ok_or("git archive has no stdout")?;
    let tar = Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(dest)
        .stdin(stdout)
        .output()
        .map_err(|e| format!("running tar: {e}"))?;
    let archived = archive.wait_with_output().map_err(|e| e.to_string())?;
    if !archived.status.success() {
        return Err(format!(
            "git archive {rev} in {}: {}",
            repo.display(),
            String::from_utf8_lossy(&archived.stderr).trim()
        ));
    }
    if !tar.status.success() {
        return Err(format!(
            "tar: {}",
            String::from_utf8_lossy(&tar.stderr).trim()
        ));
    }
    Ok(())
}

/// Copies `src` to `dest`, directories recursively and symlinks as symlinks.
pub fn copy_tree(src: &Path, dest: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("copying {}: {e}", src.display());
    let meta = std::fs::symlink_metadata(src).map_err(fail)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(src).map_err(fail)?;
        std::os::unix::fs::symlink(target, dest).map_err(fail)?;
    } else if meta.is_dir() {
        std::fs::create_dir_all(dest).map_err(fail)?;
        for entry in std::fs::read_dir(src).map_err(fail)? {
            let entry = entry.map_err(fail)?;
            copy_tree(&entry.path(), &dest.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(src, dest).map_err(fail)?;
    }
    Ok(())
}

/// Copies the analyst's playbook files ([`AGENT_FILES`]) at `rev` (`None`: the working
/// tree) into `dest`, which must not exist or be empty, then links `CLAUDE.md` and each
/// CLI's skills folder to them, as the playbook itself does.
pub fn populate(playbook: &Path, rev: Option<&str>, dest: &Path) -> Result<(), String> {
    if dest.exists()
        && std::fs::read_dir(dest)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err(format!("{} exists and is not empty", dest.display()));
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    match rev.filter(|r| !is_worktree(r)) {
        Some(rev) => {
            let present: Vec<&str> = AGENT_FILES
                .into_iter()
                .filter(|name| git(playbook, &["cat-file", "-e", &format!("{rev}:{name}")]).is_ok())
                .collect();
            extract(playbook, rev, &present, dest)?;
        }
        None => {
            for name in AGENT_FILES {
                let src = playbook.join(name);
                if src.exists() {
                    copy_tree(&src, &dest.join(name))?;
                }
            }
        }
    }
    if !dest.join("AGENTS.md").exists() {
        return Err(format!(
            "no AGENTS.md copied from {}{}",
            playbook.display(),
            rev.map(|r| format!(" at {r}")).unwrap_or_default()
        ));
    }
    let fail = |e: std::io::Error| format!("{}: {e}", dest.display());
    std::os::unix::fs::symlink("AGENTS.md", dest.join("CLAUDE.md")).map_err(fail)?;
    for link in [".claude", ".agents"] {
        std::fs::create_dir(dest.join(link)).map_err(fail)?;
        std::os::unix::fs::symlink("../skills", dest.join(link).join("skills")).map_err(fail)?;
    }
    Ok(())
}

/// A path an agent read, as the playbook file it names: relative to the playbook, with
/// the CLIs' skill links (`.agents/skills`, `.claude/skills`) read as `skills`, which is
/// what git keeps. `None` for anything outside the playbook's files.
pub fn playbook_path(raw: &str) -> Option<String> {
    let mut rel = raw.trim();
    for prefix in ["/playbook/", "playbook/", "/work/"] {
        if let Some(rest) = rel.strip_prefix(prefix) {
            rel = rest;
            break;
        }
    }
    let rel = rel.trim_start_matches('/');
    let mut parts = vec![];
    for component in Path::new(rel).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.len() > 1 && matches!(parts[0], ".agents" | ".claude") && parts[1] == "skills" {
        parts.remove(0);
    }
    let path = parts.join("/");
    let inside =
        ["context", "skills", "data", "protocol"].contains(parts.first()?) && parts.len() > 1;
    (inside || ["AGENTS.md", "CLAUDE.md"].contains(&path.as_str())).then_some(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A playbook repository whose HEAD has version 1 of its files and whose working
    /// tree has version 2, with the CLIs' skill links git keeps.
    pub(crate) fn playbook_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |version: u8| {
            for (path, text) in [
                ("AGENTS.md", format!("# Playbook v{version}\n")),
                (
                    "context/strategy.md",
                    format!("# Strategy v{version}\nline 2\nline 3\n"),
                ),
                (
                    "skills/play-game/references/live-decisions.md",
                    format!("# Decisions at the table\n\nVersion {version}.\n"),
                ),
                (
                    "skills/play-game/SKILL.md",
                    format!("play v{version}\nsecond\nthird\n"),
                ),
                ("data/ratings.json", "{}\n".into()),
            ] {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
        };
        write(1);
        std::fs::write(root.join("README.md"), "not for analysts\n").unwrap();
        for link in [".agents", ".claude"] {
            std::fs::create_dir(root.join(link)).unwrap();
            std::os::unix::fs::symlink("../skills", root.join(link).join("skills")).unwrap();
        }
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "v1"]);
        write(2);
        dir
    }

    #[test]
    fn a_sandbox_holds_the_analysts_files_at_a_revision_and_the_working_tree() {
        let repo = playbook_repo();
        for (rev, version) in [(Some("HEAD"), 1), (None, 2), (Some("WORKTREE"), 2)] {
            let out = tempfile::tempdir().unwrap();
            let dest = out.path().join("sandbox");
            populate(repo.path(), rev, &dest).unwrap();
            let read = |p: &str| std::fs::read_to_string(dest.join(p)).unwrap();
            assert_eq!(read("AGENTS.md"), format!("# Playbook v{version}\n"));
            assert_eq!(read("CLAUDE.md"), read("AGENTS.md"));
            assert!(
                read(".agents/skills/play-game/SKILL.md").starts_with(&format!("play v{version}"))
            );
            assert!(
                read(".claude/skills/play-game/SKILL.md").starts_with(&format!("play v{version}"))
            );
            assert!(dest.join("data/ratings.json").exists());
            assert!(!dest.join("README.md").exists());
            assert!(populate(repo.path(), rev, &dest).is_err(), "not empty");
        }
    }

    #[test]
    fn revisions_resolve_and_snapshots_read_through_skill_links() {
        let repo = playbook_repo();
        let head = Rev::resolve(repo.path(), "HEAD").unwrap();
        assert!(head.label.starts_with("HEAD(") && head.rev.as_deref() == Some("HEAD"));
        let tree = Rev::resolve(repo.path(), "worktree").unwrap();
        assert_eq!(tree.label, format!("worktree({}+dirty)", head.resolved_sha));
        assert!(diff_stat(repo.path(), &head, &tree).contains("context/strategy.md"));

        let old = Snapshot::new(repo.path(), Some("HEAD")).unwrap();
        assert_eq!(
            old.read("/playbook/.agents/skills/play-game/SKILL.md")
                .unwrap(),
            "play v1\nsecond\nthird\n"
        );
        let new = Snapshot::new(repo.path(), None).unwrap();
        assert_eq!(new.label, "working-tree");
        assert!(
            new.read(".claude/skills/play-game/SKILL.md")
                .unwrap()
                .starts_with("play v2")
        );
        assert!(new.read("README.md").is_err());
    }

    #[test]
    fn skill_links_read_as_the_skills_git_keeps() {
        let cases = [
            (
                "/playbook/.agents/skills/play-game/SKILL.md",
                Some("skills/play-game/SKILL.md"),
            ),
            (
                ".claude/skills/kingdom-analysis/SKILL.md",
                Some("skills/kingdom-analysis/SKILL.md"),
            ),
            ("playbook/context/strategy.md", Some("context/strategy.md")),
            ("./skills/x.md", Some("skills/x.md")),
            ("/playbook/AGENTS.md", Some("AGENTS.md")),
            ("/etc/passwd", None),
            ("skills/../../secret", None),
            ("kingdoms/case.md", None),
            (".agents/agents/dominion.md", None),
            ("skills", None),
        ];
        for (raw, want) in cases {
            assert_eq!(playbook_path(raw).as_deref(), want, "{raw}");
        }
    }
}
