//! `appcheck repos`: which of the owner's repositories follow the standard. Reads only.
//! It fails when one that was started after the standard doesn't, unless its GitHub topic says that it holds no app.
use crate::json::{J, parse};
use crate::{FILE, MARK};
use std::process::Command;

/// The day the standard began. Older repositories join when the owner says so.
const SINCE: &str = "2027-01-01";
/// The GitHub topic of a repository without an app, such as notes or a throwaway test.
const NO_APP: &str = "no-app";

const QUERY: &str = "query($endCursor:String){viewer{repositories(first:50,after:$endCursor,ownerAffiliations:OWNER,isFork:false,isArchived:false,orderBy:{field:PUSHED_AT,direction:DESC}){
pageInfo{hasNextPage endCursor}nodes{name pushedAt createdAt repositoryTopics(first:20){nodes{topic{name}}}limits:object(expression:\"HEAD:appcheck.json\"){id}agents:object(expression:\"HEAD:AGENTS.md\"){...on Blob{text}}claude:object(expression:\"HEAD:CLAUDE.md\"){...on Blob{text}}}}}}";

pub fn list() -> Result<bool, String> {
    let r = Command::new("gh").args(["api", "graphql", "--paginate", "--jq", ".data.viewer.repositories.nodes[]", "-f", &format!("query={QUERY}")]).output().map_err(|e| format!("cannot start gh: {e}"))?;
    if !r.status.success() { return Err(format!("gh: {}", String::from_utf8_lossy(&r.stderr).trim())); }
    let repos: Vec<J> = String::from_utf8_lossy(&r.stdout).lines().map(parse).collect::<Option<_>>().ok_or("gh gave no JSON")?;
    if repos.is_empty() { return Err("gh listed no repositories".into()); }
    println!("{:<32} {:<11} {:<6} LIMITS", "REPOSITORY", "LAST PUSH", "RULES");
    let yes = |b: bool| if b { "yes" } else { "-" };
    let mut follow = 0;
    let mut late = Vec::new();
    for r in &repos {
        let rules = ["agents", "claude"].iter().any(|k| r.get(k).get("text").str().is_some_and(|t| t.contains(MARK)));
        let limits = !r.get("limits").none();
        follow += usize::from(rules && limits);
        let app = !r.get("repositoryTopics").get("nodes").items().iter().any(|t| t.get("topic").get("name").str() == Some(NO_APP));
        // Compared as text, which for these dates is the same as by time.
        if app && !(rules && limits) && r.get("createdAt").str().is_some_and(|d| d >= SINCE) { late.push(r.get("name").to_string()); }
        println!("{:<32} {:<11} {:<6} {}", r.get("name").to_string(), r.get("pushedAt").to_string().chars().take(10).collect::<String>(), yes(rules), yes(limits));
    }
    println!("\n{follow} of {} follow the standard. RULES: in AGENTS.md or CLAUDE.md. LIMITS: {FILE}.", repos.len());
    if !late.is_empty() { println!("Started since {SINCE} without the standard: {}", late.join(", ")); }
    Ok(late.is_empty())
}
