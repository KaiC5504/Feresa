//! What a move needs to know of the Claude Code on this device: whether it is signed in, where
//! it keeps its conversations, and its version.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use feresa_agents::env::claude_env;
use feresa_agents::{AgentProcess, Install, Output, Spawn, find_claude};
use futures_util::future::BoxFuture;
use serde::Deserialize;

const TIMEOUT: Duration = crate::patience::at_most(20);

pub trait ClaudeHome: Send + Sync {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeStatus {
    pub signed_in: bool,
    /// Empty when signed out and Claude Code did not say.
    pub projects_dir: PathBuf,
    pub version: String,
}

/// Asks the installed `claude`, found anew each time since it updates itself.
pub struct SystemClaudeHome {
    /// A program to ask in its place.
    pub exe: Option<PathBuf>,
}

impl ClaudeHome for SystemClaudeHome {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>> {
        let exe = self.exe.clone();
        Box::pin(async move {
            let install = find_claude(exe.as_deref())
                .await
                .context("Claude Code is not available")?;
            let said = tokio::time::timeout(TIMEOUT, auth_status(&install))
                .await
                .context("Claude Code took too long to say whether it is signed in")??;
            read_status(&said, install.version)
        })
    }
}

/// Refuses; the default, so a core that was not told about Claude Code never runs it.
pub struct NoClaudeHome;

impl ClaudeHome for NoClaudeHome {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>> {
        Box::pin(std::future::ready(Err(anyhow::anyhow!(
            "this core has no Claude Code"
        ))))
    }
}

/// What it prints holds the account, so it is only ever handed to `read_status`.
async fn auth_status(install: &Install) -> anyhow::Result<String> {
    let mut process = AgentProcess::spawn(Spawn {
        exe: install.exe.clone(),
        args: ["auth", "status", "--json"].map(Into::into).to_vec(),
        cwd: std::env::temp_dir(),
        env: claude_env(std::env::vars_os()),
    })
    .context("Claude Code did not start")?;
    process.close_stdin();
    let mut said = String::new();
    while let Output::Line(line) = process.next_line_or_exit().await {
        said.push_str(&line);
        said.push('\n');
    }
    Ok(said)
}

/// The two fields read of the answer. The rest names the account and is never kept.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    logged_in: bool,
    projects_directory: Option<PathBuf>,
}

fn read_status(said: &str, version: String) -> anyhow::Result<HomeStatus> {
    // The parser's own words can quote the answer.
    let AuthStatus {
        logged_in,
        projects_directory,
    } = serde_json::from_str(said)
        .map_err(|_| anyhow::anyhow!("Claude Code's sign-in status could not be read"))?;
    anyhow::ensure!(
        projects_directory.is_some() || !logged_in,
        "Claude Code did not say where it keeps its conversations"
    );
    Ok(HomeStatus {
        signed_in: logged_in,
        projects_dir: projects_directory.unwrap_or_default(),
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNED_IN: &str = r#"{
  "loggedIn": true,
  "authMethod": "claude.ai",
  "apiProvider": "firstParty",
  "email": "someone@example.com",
  "orgId": "00000000-0000-4000-8000-000000000000",
  "orgName": "someone@example.com's Organization",
  "subscriptionType": "max",
  "planTier": "max_20x",
  "projectsDirectory": "C:\\Users\\someone\\.claude\\projects"
}
"#;

    #[test]
    fn status_keeps_nothing_of_the_account() {
        let status = read_status(SIGNED_IN, "2.1.354".into()).unwrap();
        assert_eq!(
            status,
            HomeStatus {
                signed_in: true,
                projects_dir: r"C:\Users\someone\.claude\projects".into(),
                version: "2.1.354".into(),
            }
        );
        let kept = format!("{status:?}");
        for account in ["example.com", "max", "claude.ai", "0000"] {
            assert!(!kept.contains(account), "{kept}");
        }
    }

    #[test]
    fn a_signed_out_claude_needs_no_folder() {
        let said = r#"{"loggedIn": false, "authMethod": "none", "apiProvider": "firstParty"}"#;
        let status = read_status(said, "2.1.354".into()).unwrap();
        assert!(!status.signed_in);
        assert!(read_status(r#"{"loggedIn": true}"#, "2.1.354".into()).is_err());
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_not_repeated() {
        for said in [
            r#"{"loggedIn": "someone@example.com"}"#,
            "Signed in as someone@example.com",
            &SIGNED_IN[..SIGNED_IN.len() - 6],
        ] {
            let err = read_status(said, "2.1.354".into()).unwrap_err();
            assert!(!format!("{err:?}").contains("someone"), "{err:?}");
        }
    }
}
