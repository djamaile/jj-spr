/*
 * Copyright (c) Radical HQ Limited
 *
 * This source code is licensed under the MIT license found in the
 * LICENSE file in the root directory of this source tree.
 */

//! A Jujutsu subcommand for submitting and updating GitHub Pull Requests from
//! local Jujutsu commits that may be amended and rebased. Pull Requests can be
//! stacked to allow for a series of code reviews of interdependent code.

use clap::{Parser, Subcommand};
use jj_spr::{
    commands,
    config::{get_auth_token, get_config_bool, get_config_value},
    error::{Error, Result, ResultExt},
    output::output,
};

#[derive(Parser, Debug)]
#[clap(
    name = "jj-spr",
    version,
    about = "Jujutsu subcommand: Submit pull requests for individual, amendable, rebaseable commits to GitHub"
)]
pub struct Cli {
    /// GitHub personal access token (if not given taken from jj config
    /// spr.githubAuthToken)
    #[clap(long)]
    github_auth_token: Option<String>,

    /// GitHub repository ('org/name', if not given taken from config
    /// spr.githubRepository)
    #[clap(long)]
    github_repository: Option<String>,

    /// prefix to be used for branches created for pull requests (if not given
    /// taken from jj config spr.branchPrefix, defaulting to
    /// 'spr/<GITHUB_USERNAME>/')
    #[clap(long)]
    branch_prefix: Option<String>,

    #[clap(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Interactive assistant for configuring spr in a local GitHub-backed Git
    /// repository
    Init,

    /// Create a new or update an existing Pull Request on GitHub from the
    /// current HEAD commit
    Diff(commands::diff::DiffOptions),

    /// Reformat commit message
    Format(commands::format::FormatOptions),

    /// Land a reviewed Pull Request
    Land(commands::land::LandOptions),

    /// Update local commit message with content on GitHub
    Amend(commands::amend::AmendOptions),

    /// List open Pull Requests on GitHub and their review decision
    List,

    /// Create a new branch with the contents of an existing Pull Request
    Patch(commands::patch::PatchOptions),

    /// Close a Pull request
    Close(commands::close::CloseOptions),

    /// Navigate to the parent commit in the stack
    Up,

    /// Navigate to a child commit in the stack
    Down,

    /// Navigate to the top of the stack (furthest from trunk)
    Top,

    /// Navigate to the bottom of the stack (closest to trunk)
    Bottom,

    /// Sync the stack with trunk after commits have landed
    Sync(commands::sync::SyncOptions),
}

#[derive(Debug, thiserror::Error)]
pub enum OptionsError {
    #[error("GitHub repository must be given as 'OWNER/REPO', but given value was '{0}'")]
    InvalidRepository(String),
}

/// Auto-detect the default branch from GitHub
async fn detect_default_branch(owner: &str, repo: &str, github_host: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct RepoInfo {
        default_branch: Option<String>,
    }

    let output = tokio::process::Command::new("gh")
        .args(["api", &format!("repos/{}/{}", owner, repo), "--hostname", github_host])
        .output()
        .await
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let repo_info: RepoInfo = serde_json::from_slice(&output.stdout).ok()?;
    repo_info.default_branch
}

pub async fn spr() -> Result<()> {
    let cli = Cli::parse();

    if let Commands::Init = cli.command {
        return commands::init::init().await;
    }

    // Discover the Jujutsu repository and get the colocated Git repo
    let current_dir = std::env::current_dir()?;
    let repo = git2::Repository::discover(&current_dir)?;

    // Verify this is a Jujutsu repository by checking for .jj directory
    let repo_path = repo
        .workdir()
        .ok_or_else(|| Error::new("Repository must have a working directory".to_string()))?
        .to_path_buf();

    let jj_dir = repo_path.join(".jj");
    if !jj_dir.exists() {
        return Err(Error::new(
            "This command requires a Jujutsu repository. Run 'jj git init --colocate' to create one.".to_string()
        ));
    }

    let git_config = repo.config()?;

    // Try to get config from jj first, fall back to git config
    let github_repository = match cli.github_repository {
        Some(v) => Ok(v),
        None => {
            // Try jj config first
            if let Ok(output) = std::process::Command::new("jj")
                .args(["config", "get", "spr.githubRepository"])
                .output()
            {
                if output.status.success() {
                    Ok(String::from_utf8(output.stdout)?.trim().to_string())
                } else {
                    git_config.get_string("spr.githubRepository")
                }
            } else {
                git_config.get_string("spr.githubRepository")
            }
        }
    }?;

    let (github_owner, github_repo) = {
        let captures = lazy_regex::regex!(r#"^([\w\-\.]+)/([\w\-\.]+)$"#)
            .captures(&github_repository)
            .ok_or_else(|| OptionsError::InvalidRepository(github_repository.clone()))?;
        (
            captures.get(1).unwrap().as_str().to_string(),
            captures.get(2).unwrap().as_str().to_string(),
        )
    };

    let github_remote_name = get_config_value("spr.githubRemoteName", &git_config)
        .unwrap_or_else(|| "origin".to_string());

    let branch_prefix = get_config_value("spr.branchPrefix", &git_config)
        .ok_or_else(|| Error::new("spr.branchPrefix must be configured".to_string()))?;
    let require_approval = get_config_bool("spr.requireApproval", &git_config).unwrap_or(false);
    let require_test_plan = get_config_bool("spr.requireTestPlan", &git_config).unwrap_or(true);

    // Detect GitHub host from remote URL
    let github_host = repo
        .find_remote(&github_remote_name)
        .ok()
        .and_then(|remote| remote.url().map(|url| jj_spr::config::detect_github_host(url)))
        .unwrap_or_else(|| "github.com".to_string());

    // Auto-detect default branch from GitHub, fall back to config, then "main"
    let github_master_branch = detect_default_branch(&github_owner, &github_repo, &github_host)
        .await
        .or_else(|| get_config_value("spr.githubMasterBranch", &git_config))
        .unwrap_or_else(|| "main".to_string());

    let config = jj_spr::config::Config::new(
        github_owner,
        github_repo,
        github_remote_name,
        github_master_branch,
        branch_prefix,
        require_approval,
        require_test_plan,
        github_host,
    );

    let jj = jj_spr::jj::Jujutsu::new(repo)
        .context("could not initialize Jujutsu backend".to_owned())?;

    if let Commands::Format(opts) = cli.command {
        return commands::format::format(opts, &jj, &config).await;
    }

    // Validate that gh CLI is available and authenticated
    // We still check for auth token for validation purposes
    let _github_auth_token = match cli.github_auth_token {
        Some(v) => v,
        None => get_auth_token(&git_config)
            .ok_or_else(|| Error::new(format!(
                "GitHub authentication required. Run 'gh auth login --hostname {}' to authenticate.",
                config.github_host
            )))?,
    };

    let mut gh = jj_spr::github::GitHub::new(config.clone());

    match cli.command {
        Commands::Diff(opts) => commands::diff::diff(opts, &jj, &mut gh, &config).await?,
        Commands::Land(opts) => commands::land::land(opts, &jj, &mut gh, &config).await?,
        Commands::Amend(opts) => commands::amend::amend(opts, &jj, &mut gh, &config).await?,
        Commands::List => commands::list::list(&gh, &config).await?,
        Commands::Patch(opts) => commands::patch::patch(opts, &jj, &mut gh, &config).await?,
        Commands::Close(opts) => commands::close::close(opts, &jj, &mut gh, &config).await?,
        Commands::Up => commands::navigate::up(&jj, &config).await?,
        Commands::Down => commands::navigate::down(&jj, &config).await?,
        Commands::Top => commands::navigate::top(&jj, &config).await?,
        Commands::Bottom => commands::navigate::bottom(&jj, &config).await?,
        Commands::Sync(opts) => commands::sync::sync(opts, &jj, &mut gh, &config).await?,
        // The following commands are executed above and return from this
        // function before it reaches this match.
        Commands::Init | Commands::Format(_) => (),
    };

    Ok::<_, Error>(())
}

#[tokio::main]
async fn main() -> Result<()> {
    if let Err(error) = spr().await {
        for message in error.messages() {
            output("🛑", message)?;
        }
        std::process::exit(1);
    }

    Ok(())
}
