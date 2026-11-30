use std::{env, path::Path};

use anyhow::{Result, anyhow, ensure};
use nsh_core::element::JsObject;
use tinyskills::{
    CollisionPolicy, SKILL_MD, Skill, SkillScope, TieBreak, resolve_collisions_with, resolve_skill,
    scan_root,
};

#[derive(JsObject)]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
    pub source: String,
}

fn catalog() -> Result<Vec<Skill>> {
    let cwd = env::current_dir()?;
    let home = env::home_dir();
    let personal = home
        .as_deref()
        .filter(|path| !path.as_os_str().is_empty())
        .into_iter()
        .flat_map(|path| {
            scan_root(&path.join(".agents/skills"), SkillScope::User)
                .into_iter()
                .chain(scan_root(&path.join(".yoke/skills"), SkillScope::User))
        });
    let project = scan_root(&cwd.join(".agents/skills"), SkillScope::Project);
    let skills = personal.chain(project).filter(|skill| {
        skill
            .location
            .as_deref()
            .and_then(Path::file_name)
            .is_some_and(|name| name == SKILL_MD)
    });
    Ok(resolve_collisions_with(
        skills,
        &CollisionPolicy {
            tie_break: TieBreak::LastWins,
            ..CollisionPolicy::default()
        },
    ))
}

pub fn list() -> Result<Vec<SkillSummary>> {
    Ok(catalog()?
        .into_iter()
        .map(|skill| {
            let source = if skill.scope == SkillScope::Project {
                ".agents/skills"
            } else if skill.location.as_ref().is_some_and(|path| {
                env::home_dir().is_some_and(|home| path.starts_with(home.join(".yoke/skills")))
            }) {
                "~/.yoke/skills"
            } else {
                "~/.agents/skills"
            };
            SkillSummary {
                name: skill.dir_name,
                description: skill.description,
                source: source.into(),
            }
        })
        .collect())
}

pub fn prompt_for(name: &str, task: &str) -> Result<String> {
    let skill = resolve_skill(catalog()?, name)
        .map_err(|error| anyhow!("{error}。输入 /skills 查看可用技能。"))?;
    let body = skill.body.as_deref().unwrap_or_default().trim();
    ensure!(!body.is_empty(), "技能 {name} 的 SKILL.md 缺少可用正文。");
    Ok(format!(
        "使用技能 {}。\n\n{}\n\n本次任务\n{}",
        skill.name, body, task
    ))
}
