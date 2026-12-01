use std::{collections::BTreeMap, env, fs, io::Read, path::Path};

use anyhow::{Result, anyhow, ensure};
use nsh_core::element::JsObject;
use serde::Deserialize;

#[derive(JsObject)]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
    pub source: String,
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

fn scan(root: &Path, source: &str, skills: &mut BTreeMap<String, Skill>, depth: usize) {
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
        let Ok(file) = fs::File::open(path) else {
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
        let name = if metadata.name.trim().is_empty() {
            id.clone()
        } else {
            metadata.name
        };
        let summary = SkillSummary {
            name: id.clone(),
            description: metadata.description,
            source: source.to_owned(),
        };
        skills.retain(|_, skill| skill.name != name);
        skills.insert(
            id,
            Skill {
                summary,
                name,
                body: body.to_owned(),
            },
        );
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

fn catalog(cwd: &Path) -> BTreeMap<String, Skill> {
    let mut skills = BTreeMap::new();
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
    skills
}

pub fn list(cwd: &Path) -> Vec<SkillSummary> {
    catalog(cwd)
        .into_values()
        .map(|skill| skill.summary)
        .collect()
}

pub fn prompt_for(cwd: &Path, name: &str, task: &str) -> Result<String> {
    let skills = catalog(cwd);
    let mut matches = skills
        .values()
        .filter(|skill| skill.summary.name == name || skill.name == name);
    let skill = matches
        .next()
        .ok_or_else(|| anyhow!("找不到技能 {name}。输入 /skills 查看可用技能。"))?;
    ensure!(
        matches.next().is_none(),
        "技能名 {name} 对应多个技能。输入 /skills 查看技能目录。"
    );
    let body = skill.body.trim();
    ensure!(!body.is_empty(), "技能 {name} 的 SKILL.md 缺少可用正文。");
    Ok(format!(
        "使用技能 {}。\n\n{}\n\n本次任务\n{}",
        skill.name, body, task
    ))
}
