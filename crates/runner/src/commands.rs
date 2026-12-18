//! Command discovery reads bounded Markdown files and metadata already sent by a running
//! harness. It never invokes a program. Catalogs contain neither file paths nor prompt bodies.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use zerohead_core::{AdapterKind, HarnessCommandEntry, HarnessCommandSource, SlashExecutionMode};

const MAX_FILES: usize = 200;
const MAX_VISITED: usize = 1000;
const MAX_BYTES: u64 = 256 * 1024;

pub fn tty_only(name: &str) -> bool {
    matches!(
        name,
        "login" | "config" | "vim" | "terminal-setup" | "permissions" | "mcp"
    )
}

fn valid_part(part: &str) -> bool {
    part.starts_with(|c: char| c.is_ascii_alphanumeric())
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn valid_name(name: &str) -> bool {
    name.len() <= 96
        && name.split(':').all(valid_part)
        && crate::models::scrub_secrets(name) == name
}

pub fn passive_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<_> = names
        .map(|s| s.strip_prefix('/').unwrap_or(s))
        .filter(|s| valid_name(s) && !tty_only(&s.to_ascii_lowercase()))
        .take(MAX_FILES)
        .map(str::to_owned)
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn passive_commands(names: &[String]) -> Vec<HarnessCommandEntry> {
    passive_names(names.iter().map(String::as_str))
        .into_iter()
        .map(|name| HarnessCommandEntry {
            name,
            description: "Claude Code command".into(),
            source: HarnessCommandSource::Passive,
            execution_mode: SlashExecutionMode::NativePassthrough,
            // Only reviewed built-ins and text expansions have a chat safety classification.
            chat_safe: false,
        })
        .collect()
}

pub fn builtins(kind: AdapterKind) -> Vec<HarnessCommandEntry> {
    use AdapterKind::*;
    let table: &[(&str, &str, bool)] = match kind {
        ClaudeCode => &[
            ("compact", "Summarize the conversation", true),
            ("review", "Review changes", true),
            ("init", "Initialize project instructions", false),
        ],
        Antigravity => &[
            ("plan", "Plan an approach", true),
            ("compact", "Summarize the conversation", true),
            ("goal", "Work toward a goal", false),
            ("grill-me", "Ask clarifying questions", true),
            ("learn", "Save what was learned", false),
            ("boost", "Improve a workflow", false),
            ("schedule", "Schedule work", false),
            ("browser", "Use the browser", false),
            ("teamwork", "Delegate work", false),
        ],
        Codex => &[("review", "Review changes", true)],
        Opencode => &[("init", "Initialize project instructions", false)],
        _ => &[],
    };
    table
        .iter()
        .map(|&(name, description, chat_safe)| HarnessCommandEntry {
            name: name.into(),
            description: description.into(),
            chat_safe,
            source: HarnessCommandSource::Builtin,
            execution_mode: if kind == Codex {
                SlashExecutionMode::SkillExpansion
            } else {
                SlashExecutionMode::NativePassthrough
            },
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Flat,
    Nested,
    Skills,
}

/// The caller supplies the same trusted locations on discovery and on a later invocation.
pub struct CommandDirs<'a> {
    pub home: &'a Path,
    pub cwd: &'a Path,
    pub xdg_config_home: Option<&'a Path>,
}

impl CommandDirs<'_> {
    fn roots(&self, kind: AdapterKind) -> Vec<(PathBuf, Layout)> {
        use AdapterKind::*;
        use Layout::*;
        let home = self.home;
        let cwd = self.cwd;
        match kind {
            ClaudeCode => vec![
                (cwd.join(".claude/commands"), Nested),
                (home.join(".claude/commands"), Nested),
                (home.join(".claude/skills"), Skills),
            ],
            Antigravity => vec![
                (cwd.join(".agents/workflows"), Flat),
                (home.join(".gemini/config/skills"), Skills),
                (home.join(".gemini/antigravity-cli/skills"), Skills),
            ],
            Codex => vec![
                (cwd.join(".codex/skills"), Skills),
                (home.join(".codex/prompts"), Flat),
                (home.join(".codex/skills"), Skills),
            ],
            Opencode => vec![
                (cwd.join(".opencode/command"), Flat),
                (
                    self.xdg_config_home
                        .filter(|p| p.is_absolute())
                        .map(Path::to_owned)
                        .unwrap_or_else(|| home.join(".config"))
                        .join("opencode/command"),
                    Flat,
                ),
            ],
            Cursor => vec![
                (cwd.join(".cursor/commands"), Flat),
                (home.join(".cursor/commands"), Flat),
            ],
            Pi | Process | Http => vec![],
        }
    }

    fn sources(&self, kind: AdapterKind) -> Vec<Source> {
        let roots = self.roots(kind);
        if roots.is_empty() {
            return vec![];
        }
        let private = self.home.join(".pi");
        let target = private.canonicalize().ok();
        roots
            .into_iter()
            .filter_map(|(path, layout)| {
                if path.starts_with(&private) {
                    return None;
                }
                let root = path.canonicalize().ok()?;
                if target.as_ref().is_some_and(|pi| root.starts_with(pi)) {
                    return None;
                }
                Some(Source {
                    root,
                    layout,
                    private: target.clone(),
                })
            })
            .collect()
    }

    pub fn discover(&self, kind: AdapterKind) -> Vec<HarnessCommandEntry> {
        let mut commands = BTreeMap::new();
        let mut seen_roots = std::collections::HashSet::new();
        for source in self.sources(kind) {
            if !seen_roots.insert(source.root.clone()) {
                continue;
            }
            let mut count = 0;
            let mut visited = 0;
            source.visit(&source.root, &mut count, &mut visited, &mut |name| {
                commands
                    .entry(name.clone())
                    .or_insert_with(|| HarnessCommandEntry {
                        name,
                        description: "Local Markdown command".into(),
                        source: HarnessCommandSource::Disk,
                        execution_mode: SlashExecutionMode::SkillExpansion,
                        chat_safe: true,
                    });
            });
        }
        commands.into_values().collect()
    }

    /// Resolve a cached name again, checking containment on every read. No directory listing.
    pub fn read_prompt(&self, kind: AdapterKind, name: &str) -> Option<String> {
        if !valid_name(name) {
            return None;
        }
        self.sources(kind).iter().find_map(|source| {
            if source.layout != Layout::Nested && name.contains(':') {
                return None;
            }
            let mut path = source.root.join(name.split(':').collect::<PathBuf>());
            if source.layout == Layout::Skills {
                path.push("SKILL.md");
            } else {
                path.set_extension("md");
            }
            source.read(&path)
        })
    }
}

struct Source {
    root: PathBuf,
    layout: Layout,
    private: Option<PathBuf>,
}

impl Source {
    fn contained(&self, path: &Path) -> Option<PathBuf> {
        if self.private.as_ref().is_some_and(|p| path.starts_with(p)) {
            return None;
        }
        let target = path.canonicalize().ok()?;
        if self.private.as_ref().is_some_and(|p| target.starts_with(p)) {
            return None;
        }
        let relative = target.strip_prefix(&self.root).ok()?;
        let visible = relative.components().all(|c| {
            matches!(c, Component::Normal(s) if s.to_str().is_some_and(|s| !s.starts_with('.')))
        });
        visible.then_some(target)
    }

    fn read(&self, path: &Path) -> Option<String> {
        let target = self.contained(path)?;
        if !target.extension()?.eq_ignore_ascii_case("md") {
            return None;
        }
        let meta = target.metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let file = File::open(target).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut body = String::new();
        file.take(MAX_BYTES + 1).read_to_string(&mut body).ok()?;
        (body.len() <= MAX_BYTES as usize && !body.contains('\0')).then_some(body)
    }

    fn visit(
        &self,
        dir: &Path,
        count: &mut usize,
        visited: &mut usize,
        found: &mut impl FnMut(String),
    ) {
        if *count >= MAX_FILES || *visited >= MAX_VISITED {
            return;
        }
        let Ok(items) = fs::read_dir(dir) else { return };
        // Charge the whole batch before sorting or descending, including unreadable entries.
        let mut items: Vec<_> = items
            .take(MAX_VISITED - *visited)
            .inspect(|_| *visited += 1)
            .flatten()
            .collect();
        items.sort_by_key(|e| e.file_name());
        for entry in items {
            if *count >= MAX_FILES {
                break;
            }
            let path = entry.path();
            let Some(file) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if file.starts_with('.') {
                continue;
            }
            let (name, path) = match self.layout {
                Layout::Skills if valid_part(file) => (file.to_owned(), path.join("SKILL.md")),
                Layout::Skills => continue,
                Layout::Nested
                    if valid_part(file) && entry.file_type().is_ok_and(|ty| ty.is_dir()) =>
                {
                    // Do not recurse through directory links or beyond the command name limit.
                    if path
                        .strip_prefix(&self.root)
                        .is_ok_and(|rel| rel.as_os_str().len() < 96)
                        && self.contained(&path).is_some()
                    {
                        self.visit(&path, count, visited, found);
                    }
                    continue;
                }
                _ => {
                    let Ok(relative) = path.strip_prefix(&self.root) else {
                        continue;
                    };
                    let Some(stem) = file.strip_suffix(".md") else {
                        continue;
                    };
                    if !valid_part(stem) {
                        continue;
                    }
                    let name = relative
                        .with_extension("")
                        .iter()
                        .map(|s| s.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(":");
                    (name, path)
                }
            };
            if valid_name(&name) && self.read(&path).is_some() {
                *count += 1;
                found(name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AdapterKind::*;

    #[test]
    fn discovers_only_markdown_in_each_supported_layout_without_a_program() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let cwd = home.join("work");
        let config = home.join("config");
        let dirs = CommandDirs {
            home,
            cwd: &cwd,
            xdg_config_home: Some(&config),
        };
        for (kind, path, name) in [
            (ClaudeCode, ".claude/commands/docs/check.md", "docs:check"),
            (ClaudeCode, "work/.claude/commands/test.md", "test"),
            (ClaudeCode, ".claude/skills/example/SKILL.md", "example"),
            (Codex, ".codex/prompts/inspect.md", "inspect"),
            (Codex, ".codex/skills/reason/SKILL.md", "reason"),
            (Codex, "work/.codex/skills/fix/SKILL.md", "fix"),
            (
                Antigravity,
                ".gemini/config/skills/prepare/SKILL.md",
                "prepare",
            ),
            (
                Antigravity,
                ".gemini/antigravity-cli/skills/reflect/SKILL.md",
                "reflect",
            ),
            (Antigravity, "work/.agents/workflows/steps.md", "steps"),
            (Opencode, "config/opencode/command/explain.md", "explain"),
            (Opencode, "work/.opencode/command/changes.md", "changes"),
            (Cursor, ".cursor/commands/report.md", "report"),
            (Cursor, "work/.cursor/commands/trace.md", "trace"),
        ] {
            let file = home.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "Hello $ARGUMENTS").unwrap();
            assert!(
                dirs.discover(kind)
                    .iter()
                    .any(|e| e.name == name
                        && e.execution_mode == SlashExecutionMode::SkillExpansion),
                "{path}"
            );
            assert_eq!(
                dirs.read_prompt(kind, name).as_deref(),
                Some("Hello $ARGUMENTS")
            );
        }
        assert!(dirs.discover(Pi).is_empty());
        assert!(dirs.read_prompt(Pi, "private").is_none());
        assert!(dirs.read_prompt(ClaudeCode, "../escape").is_none());
    }

    #[test]
    fn hidden_binary_and_oversized_files_are_ignored_and_each_source_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let dirs = CommandDirs {
            home,
            cwd: home,
            xdg_config_home: None,
        };
        let root = home.join(".claude/commands");
        fs::create_dir_all(root.join(".hidden")).unwrap();
        for name in [".hidden/inside.md", ".secret.md", "script.sh", "binary.md"] {
            fs::write(root.join(name), b"\0x").unwrap();
        }
        fs::write(root.join("large.md"), vec![b'a'; MAX_BYTES as usize + 1]).unwrap();
        fs::write(root.join("exact.md"), vec![b'a'; MAX_BYTES as usize]).unwrap();
        assert_eq!(
            dirs.discover(ClaudeCode)
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["exact"]
        );
        for n in 0..210 {
            fs::write(root.join(format!("item{n}.md")), "safe").unwrap();
        }
        assert_eq!(dirs.discover(ClaudeCode).len(), 200);
    }

    #[test]
    fn rejected_entries_exhaust_the_shared_nested_visit_budget() {
        let dir = tempfile::tempdir().unwrap();
        let source = Source {
            root: dir.path().canonicalize().unwrap(),
            layout: Layout::Nested,
            private: None,
        };
        let nested = source.root.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("valid.md"), "safe").unwrap();
        for n in 0..MAX_VISITED {
            match n % 3 {
                0 => fs::create_dir(source.root.join(format!("empty{n}"))).unwrap(),
                1 => fs::write(source.root.join(format!(".hidden{n}.md")), "hidden").unwrap(),
                _ => fs::write(source.root.join(format!("binary{n}.md")), b"\0").unwrap(),
            }
        }
        let (mut count, mut visited) = (0, 0);
        source.visit(&source.root, &mut count, &mut visited, &mut |name| {
            panic!("unexpected command {name}")
        });
        assert_eq!(visited, MAX_VISITED);
        assert_eq!(count, 0);
        assert_eq!(
            source.read(&nested.join("valid.md")).as_deref(),
            Some("safe")
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_cannot_escape_or_reach_a_private_directory_even_by_its_real_name() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let dirs = CommandDirs {
            home,
            cwd: home,
            xdg_config_home: None,
        };
        let root = home.join(".claude/commands");
        let private = root.join("private");
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::create_dir_all(&private).unwrap();
        symlink(&private, home.join(".pi")).unwrap();
        fs::write(private.join("secret.md"), "private").unwrap();
        fs::write(root.join(".hidden/secret.md"), "hidden").unwrap();
        fs::write(home.join("outside.md"), "outside").unwrap();
        fs::write(root.join("script.sh"), "echo bad").unwrap();
        for (target, name) in [
            ("script.sh", "script.md"),
            ("../..//outside.md", "escape.md"),
            (".hidden/secret.md", "hidden.md"),
            ("private/secret.md", "private.md"),
        ] {
            symlink(target, root.join(name)).unwrap();
        }
        fs::create_dir(home.join(".cursor")).unwrap();
        symlink(home.join(".pi"), home.join(".cursor/commands")).unwrap();
        assert!(dirs.discover(ClaudeCode).is_empty());
        assert!(dirs.discover(Cursor).is_empty());
        assert!(dirs.read_prompt(ClaudeCode, "private:secret").is_none());
        assert!(dirs.read_prompt(Cursor, "secret").is_none());
    }
}
