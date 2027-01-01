//! `appcheck repos`: which of the owner's repositories follow the standard. Reads only.
use crate::json::{J, parse};
use crate::{FILE, MARK};
use std::process::Command;

const QUERY: &str = "query($endCursor:String){viewer{repositories(first:50,after:$endCursor,ownerAffiliations:OWNER,isFork:false,isArchived:false,orderBy:{field:PUSHED_AT,direction:DESC}){
pageInfo{hasNextPage endCursor}nodes{name pushedAt limits:object(expression:\"HEAD:appcheck.json\"){id}agents:object(expression:\"HEAD:AGENTS.md\"){...on Blob{text}}claude:object(expression:\"HEAD:CLAUDE.md\"){...on Blob{text}}}}}}";

pub fn list() -> Result<bool, String> {
    let r = Command::new("gh").args(["api", "graphql", "--paginate", "--jq", ".data.viewer.repositories.nodes[]", "-f", &format!("query={QUERY}")]).output().map_err(|e| format!("cannot start gh: {e}"))?;
    if !r.status.success() { return Err(format!("gh: {}", String::from_utf8_lossy(&r.stderr).trim())); }
    let repos: Vec<J> = String::from_utf8_lossy(&r.stdout).lines().map(parse).collect::<Option<_>>().ok_or("gh gave no JSON")?;
    if repos.is_empty() { return Err("gh listed no repositories".into()); }
    println!("{:<32} {:<11} {:<6} LIMITS", "REPOSITORY", "LAST PUSH", "RULES");
    let yes = |b: bool| if b { "yes" } else { "-" };
    let mut follow = 0;
    for r in &repos {
        let rules = ["agents", "claude"].iter().any(|k| r.get(k).get("text").str().is_some_and(|t| t.contains(MARK)));
        let limits = !r.get("limits").none();
        follow += usize::from(rules && limits);
        println!("{:<32} {:<11} {:<6} {}", r.get("name").to_string(), r.get("pushedAt").to_string().chars().take(10).collect::<String>(), yes(rules), yes(limits));
    }
    println!("\n{follow} of {} follow the standard. RULES: in AGENTS.md or CLAUDE.md. LIMITS: {FILE}.", repos.len());
    Ok(true)
}
