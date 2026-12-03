use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, ensure};
use nsh_core::element::JsObject;
use serde::Deserialize;

use crate::config::{disabled_skill_paths, expand_home, save_skill_enabled};

#[derive(Clone, JsObject)]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
    pub source: String,
    pub path: String,
    pub enabled: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Frontmatter {
    name: String,
    description: String,
}

struct Skill {
    summary: SkillSummary,
    name: String,
    body: String,
}

fn scan(root: &Path, source: &str, skills: &mut Vec<Skill>, depth: usize) {
    if depth > 64 || !fs::symlink_metadata(root).is_ok_and(|metadata| metadata.is_dir()) {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_unstable_by_key(fs::DirEntry::file_name);
    for entry in entries {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if id.starts_with('.')
            || matches!(
                id.as_str(),
                "node_modules" | "venv" | "site-packages" | "__pycache__"
            )
        {
            continue;
        }
        let path = entry.path().join("SKILL.md");
        if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
            scan(&entry.path(), source, skills, depth + 1);
            continue;
        }
        const MAX_SKILL_BYTES: u64 = 1024 * 1024;
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        let mut text = String::new();
        if file
            .take(MAX_SKILL_BYTES + 1)
            .read_to_string(&mut text)
            .is_err()
            || text.len() as u64 > MAX_SKILL_BYTES
        {
            continue;
        }
        let Some((metadata, body)) = document(&text) else {
            continue;
        };
        let Some(path) = path.to_str().map(str::to_owned) else {
            continue;
        };
        let name = if metadata.name.trim().is_empty() {
            id.clone()
        } else {
            metadata.name
        };
        let summary = SkillSummary {
            name: id.clone(),
            description: metadata.description,
            source: source.to_owned(),
            path,
            enabled: true,
        };
        skills.push(Skill {
            summary,
            name,
            body: body.to_owned(),
        });
    }
}

fn document(text: &str) -> Option<(Frontmatter, &str)> {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    if first.trim() != "---" {
        return Some((Frontmatter::default(), text));
    }
    let mut end = first.len();
    for line in lines {
        if line.trim() == "---" {
            let metadata = serde_saphyr::from_str(&text[first.len()..end]).unwrap_or_default();
            return Some((metadata, &text[end + line.len()..]));
        }
        end += line.len();
    }
    None
}

fn catalog(cwd: &Path) -> Result<Vec<Skill>> {
    let mut skills = Vec::new();
    if let Some(home) = env::home_dir().filter(|path| !path.as_os_str().is_empty()) {
        scan(
            &home.join(".agents/skills"),
            "~/.agents/skills",
            &mut skills,
            0,
        );
        scan(&home.join(".yoke/skills"), "~/.yoke/skills", &mut skills, 0);
    }
    scan(
        &cwd.join(".agents/skills"),
        ".agents/skills",
        &mut skills,
        0,
    );
    let disabled = disabled_skill_paths()?;
    for skill in &mut skills {
        skill.summary.enabled = !disabled.contains(Path::new(&skill.summary.path));
    }
    Ok(skills)
}

fn effective_skills(skills: &[Skill]) -> BTreeMap<&str, &Skill> {
    let mut effective: BTreeMap<_, &Skill> = BTreeMap::new();
    for skill in skills {
        effective.retain(|_, existing| existing.name != skill.name);
        effective.insert(skill.summary.name.as_str(), skill);
    }
    effective
}

pub fn list(cwd: &Path) -> Result<Vec<SkillSummary>> {
    let skills = catalog(cwd)?;
    Ok(effective_skills(&skills)
        .into_values()
        .map(|skill| skill.summary.clone())
        .collect())
}

pub fn set_enabled(cwd: &Path, path: &str, enabled: bool) -> Result<()> {
    ensure!(
        catalog(cwd)?.iter().any(|skill| skill.summary.path == path),
        "找不到该技能。请重新打开 /skills。"
    );
    save_skill_enabled(path, enabled)
}

pub(crate) fn external_skill_path(cwd: &Path, path: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
    if path.starts_with(cwd) {
        return Ok(None);
    }
    let Some(home) = env::home_dir().filter(|path| path.is_absolute()) else {
        return Ok(None);
    };
    let Ok(resolved_home) = home.canonicalize() else {
        return Ok(None);
    };
    if ![&home, &resolved_home].into_iter().any(|home| {
        path.starts_with(home.join(".agents/skills")) || path.starts_with(home.join(".yoke/skills"))
    }) {
        return Ok(None);
    }
    for skill in catalog(cwd)?
        .into_iter()
        .filter(|skill| skill.summary.enabled)
    {
        let Some(directory) = Path::new(&skill.summary.path).parent() else {
            continue;
        };
        let Ok(relative_directory) = directory.strip_prefix(&home) else {
            continue;
        };
        // Resolve the home directory's alias, then let the file tool open
        // the skill and its descendants without following links.
        let resolved = resolved_home.join(relative_directory);
        if let Ok(relative) = path
            .strip_prefix(directory)
            .or_else(|_| path.strip_prefix(&resolved))
        {
            return Ok(Some((resolved, relative.to_owned())));
        }
    }
    Ok(None)
}

fn resolve_skill<'a>(skills: &BTreeMap<&str, &'a Skill>, name: &str) -> Result<&'a Skill> {
    let mut matches = skills
        .values()
        .copied()
        .filter(|skill| skill.summary.name == name || skill.name == name);
    let skill = matches
        .next()
        .ok_or_else(|| anyhow!("找不到技能 {name}。输入 /skills 查看可用技能。"))?;
    ensure!(
        matches.next().is_none(),
        "技能名 {name} 对应多个技能。输入 /skills 查看技能目录。"
    );
    ensure!(
        skill.summary.enabled,
        "技能 {name} 已禁用。输入 /skills 可重新启用。"
    );
    Ok(skill)
}

fn resolve_linked_skill<'a>(skills: &'a [Skill], path: &str) -> Result<&'a Skill> {
    let requested = if path.starts_with("file://") {
        url::Url::parse(path)?
            .to_file_path()
            .map_err(|_| anyhow!("技能链接必须指向本地 SKILL.md 文件。"))?
    } else {
        expand_home(Path::new(path.strip_prefix("skill://").unwrap_or(path)))
    };
    ensure!(
        requested.is_absolute(),
        "技能链接需要 SKILL.md 的绝对路径。"
    );
    let canonical = requested.canonicalize().ok();
    let skill = skills.iter().find(|skill| {
        let known = Path::new(&skill.summary.path);
        known == requested
            || canonical
                .as_ref()
                .is_some_and(|path| known.canonicalize().is_ok_and(|known| known == *path))
    });
    let skill =
        skill.ok_or_else(|| anyhow!("找不到链接指向的技能 {path}。输入 /skills 查看可用技能。"))?;
    ensure!(
        skill.summary.enabled,
        "链接指向的技能 {} 已禁用。输入 /skills 可重新启用。",
        skill.name
    );
    Ok(skill)
}

enum SkillMention<'a> {
    Name(&'a str),
    Link { label: &'a str, path: &'a str },
}

fn mention_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')
}

fn mentioned_skills(task: &str) -> impl Iterator<Item = SkillMention<'_>> {
    let mut link_end = 0;
    task.match_indices('$').filter_map(move |(index, _)| {
        let prefix = &task[..index];
        if index < link_end || prefix.ends_with(|ch| mention_char(ch) || matches!(ch, '\\' | '$')) {
            return None;
        }
        let rest = &task[index + 1..];
        let end = rest.find(|ch| !mention_char(ch)).unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        let name = &rest[..end];
        if prefix.ends_with('[')
            && let Some(after_label) = rest[end..].strip_prefix(']')
            && let Some((path, tail)) = after_label
                .trim_start()
                .strip_prefix('(')
                .and_then(|target| target.split_once(')'))
        {
            link_end = task.len() - tail.len();
            let path = path.trim();
            return path
                .rsplit(['/', '\\'])
                .next()
                .is_some_and(|file| file.eq_ignore_ascii_case("SKILL.md"))
                .then_some(SkillMention::Link { label: name, path });
        }
        (!matches!(rest.as_bytes().get(end), Some(b'/' | b'\\')))
            .then_some(SkillMention::Name(name))
    })
}

pub fn expand_prompt(cwd: &Path, explicit_skill: Option<&str>, task: &str) -> Result<String> {
    let mentions = mentioned_skills(task).collect::<Vec<_>>();
    if explicit_skill.is_none() && mentions.is_empty() {
        return Ok(task.to_owned());
    }
    let skills = catalog(cwd)?;
    let effective = effective_skills(&skills);
    let mut linked_names = HashSet::new();
    let mut chosen = Vec::new();
    for mention in &mentions {
        if let SkillMention::Link { label, path } = mention {
            let skill = resolve_linked_skill(&skills, path)?;
            linked_names.extend([*label, &skill.name, &skill.summary.name]);
            chosen.push(skill);
        }
    }
    if let Some(name) = explicit_skill {
        chosen.push(resolve_skill(&effective, name)?);
    }
    chosen.extend(mentions.into_iter().filter_map(|mention| {
        let SkillMention::Name(name) = mention else {
            return None;
        };
        if linked_names.contains(name) {
            return None;
        }
        resolve_skill(&effective, name).ok()
    }));

    let mut selected = HashSet::new();
    let mut instructions = String::new();
    for skill in chosen {
        if selected.insert(&skill.summary.path) {
            let body = skill.body.trim();
            ensure!(
                !body.is_empty(),
                "技能 {} 的 SKILL.md 缺少可用正文。",
                skill.name
            );
            instructions.push_str(&format!(
                "使用技能 {}。技能文件位于 `{}`。相对路径以该文件所在目录为基准。查找技能资料时，用 list 列目录，用 file_read 读文件，均传入绝对路径。\n\n{}\n\n",
                skill.name, skill.summary.path, body
            ));
        }
    }
    if instructions.is_empty() {
        return Ok(task.to_owned());
    }
    instructions.push_str("本次任务\n");
    instructions.push_str(task);
    Ok(instructions)
}
