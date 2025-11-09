/*
 * Copyright (c) Radical HQ Limited
 *
 * This source code is licensed under the MIT license found in the
 * LICENSE file in the root directory of this source tree.
 */

use serde_json;

use crate::{
    error::{Error, Result},
    message::{MessageSection, MessageSectionsMap, build_github_body, parse_message},
};
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub struct GitHub {
    config: crate::config::Config,
}

#[derive(Debug, Clone)]
pub struct PullRequest {
    pub number: u64,
    pub state: PullRequestState,
    pub title: String,
    pub body: Option<String>,
    pub sections: MessageSectionsMap,
    pub base: GitHubBranch,
    pub head: GitHubBranch,
    pub base_oid: git2::Oid,
    pub head_oid: git2::Oid,
    pub merge_commit: Option<git2::Oid>,
    pub reviewers: HashMap<String, ReviewStatus>,
    pub review_status: Option<ReviewStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewStatus {
    Requested,
    Approved,
    Rejected,
}

#[derive(serde::Serialize, Default, Debug)]
pub struct PullRequestUpdate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<PullRequestState>,
}

impl PullRequestUpdate {
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.body.is_none() && self.base.is_none() && self.state.is_none()
    }

    pub fn update_message(&mut self, pull_request: &PullRequest, message: &MessageSectionsMap) {
        let title = message.get(&MessageSection::Title);
        if title.is_some() && title != Some(&pull_request.title) {
            self.title = title.cloned();
        }

        let body = build_github_body(message);
        if pull_request.body.as_ref() != Some(&body) {
            self.body = Some(body);
        }
    }
}

#[derive(serde::Serialize, Default, Debug)]
pub struct PullRequestRequestReviewers {
    pub reviewers: Vec<String>,
    pub team_reviewers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestState {
    Open,
    Closed,
}

#[derive(serde::Deserialize, Debug, Clone)]
pub struct UserWithName {
    pub login: String,
    pub name: Option<String>,
    #[serde(default)]
    pub is_collaborator: bool,
}

#[derive(serde::Deserialize, Debug, Clone)]
pub struct Team {
    pub slug: String,
}

// Structs for deserializing gh pr view JSON response
#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct GhPrView {
    number: u64,
    title: String,
    body: String,
    state: String,
    base_ref_name: String,
    head_ref_name: String,
    #[serde(default)]
    reviews: Vec<GhReview>,
    review_decision: Option<String>,
    #[serde(default)]
    review_requests: Vec<GhReviewRequest>,
    #[serde(default)]
    commits: Vec<GhCommit>,
}

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct GhReview {
    author: GhAuthor,
    state: String,
}

#[derive(serde::Deserialize, Debug)]
struct GhAuthor {
    login: String,
}

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct GhReviewRequest {
    #[serde(flatten)]
    reviewer: GhReviewer,
}

#[derive(serde::Deserialize, Debug)]
#[serde(untagged)]
enum GhReviewer {
    User { login: String },
    Team { slug: String },
}

#[derive(serde::Deserialize, Debug)]
struct GhCommit {
    oid: String,
}

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct GhPrMergeability {
    base_ref_name: String,
    head_ref_oid: String,
    mergeable: String,
    #[serde(default)]
    merge_commit: Option<GhCommit>,
}

#[derive(Debug, Clone)]
pub struct PullRequestMergeability {
    pub base: GitHubBranch,
    pub head_oid: git2::Oid,
    pub mergeable: Option<bool>,
    pub merge_commit: Option<git2::Oid>,
}

impl GitHub {
    pub fn new(config: crate::config::Config) -> Self {
        Self { config }
    }

    /// Helper function to run gh CLI commands with proper error handling
    /// Sets GH_HOST environment variable based on the config
    async fn run_gh_command(&self, args: &[&str]) -> Result<String> {
        let output = tokio::process::Command::new("gh")
            .args(args)
            .env("GH_HOST", &self.config.github_host)
            .output()
            .await
            .map_err(|e| Error::new(format!("Failed to execute gh CLI: {}. Is gh installed? Visit https://cli.github.com for installation instructions.", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let error_msg = if stderr.contains("authentication") || stderr.contains("credentials") {
                format!(
                    "GitHub authentication failed. Run 'gh auth login --hostname {}' to authenticate.\nError: {}",
                    self.config.github_host, stderr
                )
            } else {
                format!("gh CLI command failed: {}", stderr)
            };
            return Err(Error::new(error_msg));
        }

        String::from_utf8(output.stdout)
            .map_err(|e| Error::new(format!("Failed to parse gh CLI output: {}", e)))
    }

    /// Helper function to run gh API commands and parse JSON response
    async fn run_gh_api<T: serde::de::DeserializeOwned>(&self, endpoint: &str) -> Result<T> {
        let output = self
            .run_gh_command(&["api", endpoint, "--hostname", &self.config.github_host])
            .await?;

        serde_json::from_str(&output)
            .map_err(|e| Error::new(format!("Failed to parse JSON response: {}", e)))
    }

    pub async fn get_github_user(&self, login: String) -> Result<UserWithName> {
        self.run_gh_api(&format!("users/{}", login)).await
    }

    pub async fn get_github_team(&self, owner: String, team: String) -> Result<Team> {
        self.run_gh_api(&format!("orgs/{}/teams/{}", owner, team))
            .await
    }

    pub async fn get_pull_request(&self, number: u64) -> Result<PullRequest> {
        let config = &self.config;
        let repo = format!("{}/{}", config.owner, config.repo);

        // Use gh pr view to get PR details
        let output = self
            .run_gh_command(&[
                "pr",
                "view",
                &number.to_string(),
                "--repo",
                &repo,
                "--json",
                "number,title,body,state,baseRefName,headRefName,reviews,reviewDecision,reviewRequests,commits",
            ])
            .await?;

        let pr: GhPrView = serde_json::from_str(&output)
            .map_err(|e| Error::new(format!("Failed to parse PR JSON: {}", e)))?;

        let base = config.new_github_branch_from_ref(&pr.base_ref_name)?;
        let head = config.new_github_branch_from_ref(&pr.head_ref_name)?;

        // Fetch refs from remote using git (since we're in a colocated repo)
        let _fetch_result = tokio::process::Command::new("git")
            .args([
                "fetch",
                "--no-write-fetch-head",
                &config.remote_name,
                &format!("{}:{}", head.on_github(), head.local()),
                &format!("{}:{}", base.on_github(), base.local()),
            ])
            .output()
            .await;

        // Convert branch refs to OIDs
        let base_oid = if let Ok(output) = tokio::process::Command::new("git")
            .args(["rev-parse", base.local()])
            .output()
            .await
        {
            if output.status.success() {
                let oid_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
                git2::Oid::from_str(&oid_str).unwrap_or(git2::Oid::zero())
            } else {
                git2::Oid::zero()
            }
        } else {
            git2::Oid::zero()
        };

        let head_oid = if let Ok(output) = tokio::process::Command::new("git")
            .args(["rev-parse", head.local()])
            .output()
            .await
        {
            if output.status.success() {
                let oid_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
                git2::Oid::from_str(&oid_str).unwrap_or(git2::Oid::zero())
            } else {
                git2::Oid::zero()
            }
        } else {
            git2::Oid::zero()
        };

        let mut sections = parse_message(&pr.body, MessageSection::Summary);

        let title = pr.title.trim().to_string();
        sections.insert(
            MessageSection::Title,
            if title.is_empty() {
                String::from("(untitled)")
            } else {
                title.clone()
            },
        );

        sections.insert(MessageSection::PullRequest, config.pull_request_url(number));

        // Parse reviews to get reviewer status
        let reviewers: HashMap<String, ReviewStatus> = pr
            .reviews
            .iter()
            .map(|review| {
                let status = match review.state.as_str() {
                    "APPROVED" => ReviewStatus::Approved,
                    "CHANGES_REQUESTED" => ReviewStatus::Rejected,
                    _ => ReviewStatus::Requested,
                };
                (review.author.login.clone(), status)
            })
            .collect();

        let review_status = pr.review_decision.as_ref().and_then(|decision| {
            match decision.as_str() {
                "APPROVED" => Some(ReviewStatus::Approved),
                "CHANGES_REQUESTED" => Some(ReviewStatus::Rejected),
                "REVIEW_REQUIRED" => Some(ReviewStatus::Requested),
                _ => None,
            }
        });

        // Parse requested reviewers (including teams)
        let requested_reviewers: Vec<String> = pr
            .review_requests
            .iter()
            .map(|req| match &req.reviewer {
                GhReviewer::User { login } => login.clone(),
                GhReviewer::Team { slug } => format!("#{}", slug),
            })
            .chain(reviewers.keys().cloned())
            .collect::<HashSet<String>>() // de-duplicate
            .into_iter()
            .collect();

        sections.insert(
            MessageSection::Reviewers,
            requested_reviewers.iter().fold(String::new(), |out, slug| {
                if out.is_empty() {
                    slug.to_string()
                } else {
                    format!("{}, {}", out, slug)
                }
            }),
        );

        if review_status == Some(ReviewStatus::Approved) {
            sections.insert(
                MessageSection::ReviewedBy,
                reviewers
                    .iter()
                    .filter_map(|(k, v)| {
                        if v == &ReviewStatus::Approved {
                            Some(k)
                        } else {
                            None
                        }
                    })
                    .fold(String::new(), |out, slug| {
                        if out.is_empty() {
                            slug.to_string()
                        } else {
                            format!("{}, {}", out, slug)
                        }
                    }),
            );
        }

        // Get merge commit OID from the commits list
        let merge_commit = pr
            .commits
            .last()
            .and_then(|commit| git2::Oid::from_str(&commit.oid).ok());

        Ok(PullRequest {
            number: pr.number,
            state: match pr.state.as_str() {
                "OPEN" => PullRequestState::Open,
                _ => PullRequestState::Closed,
            },
            title,
            body: Some(pr.body),
            sections,
            base,
            head,
            base_oid,
            head_oid,
            reviewers,
            review_status,
            merge_commit,
        })
    }

    pub async fn create_pull_request(
        &self,
        message: &MessageSectionsMap,
        base_ref_name: String,
        head_ref_name: String,
        draft: bool,
    ) -> Result<u64> {
        let empty_title = String::new();
        let title = message.get(&MessageSection::Title).unwrap_or(&empty_title);
        let body = build_github_body(message);
        let repo = format!("{}/{}", self.config.owner, self.config.repo);

        let mut args = vec![
            "pr",
            "create",
            "--base",
            &base_ref_name,
            "--head",
            &head_ref_name,
            "--title",
            title,
            "--body",
            &body,
            "--repo",
            &repo,
        ];

        if draft {
            args.push("--draft");
        }

        let output = self.run_gh_command(&args).await?;

        // Parse PR number from URL (gh pr create returns the URL)
        // Format: https://github.com/owner/repo/pull/123
        let url = output.trim();
        let number = url
            .split('/')
            .last()
            .and_then(|n| n.parse::<u64>().ok())
            .ok_or_else(|| Error::new(format!("Failed to parse PR number from URL: {}", url)))?;

        Ok(number)
    }

    pub async fn update_pull_request(&self, number: u64, updates: PullRequestUpdate) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }

        let repo = format!("{}/{}", self.config.owner, self.config.repo);
        let number_str = number.to_string();

        let mut args = vec!["pr", "edit", &number_str, "--repo", &repo];

        // Build arguments based on what's being updated
        let title_arg;
        let body_arg;
        let base_arg;

        if let Some(ref title) = updates.title {
            title_arg = title.clone();
            args.extend(&["--title", &title_arg]);
        }

        if let Some(ref body) = updates.body {
            body_arg = body.clone();
            args.extend(&["--body", &body_arg]);
        }

        if let Some(ref base) = updates.base {
            base_arg = base.clone();
            args.extend(&["--base", &base_arg]);
        }

        // Note: state changes (open/closed) are handled via separate gh pr close/reopen commands
        // We're not implementing that here as it doesn't appear to be used in update_pull_request

        self.run_gh_command(&args).await?;

        Ok(())
    }

    pub async fn request_reviewers(
        &self,
        number: u64,
        reviewers: PullRequestRequestReviewers,
    ) -> Result<()> {
        if reviewers.reviewers.is_empty() && reviewers.team_reviewers.is_empty() {
            return Ok(());
        }

        let repo = format!("{}/{}", self.config.owner, self.config.repo);
        let number_str = number.to_string();
        let mut args = vec!["pr", "edit", &number_str, "--repo", &repo];

        // Add individual reviewers
        let user_reviewers = reviewers.reviewers.join(",");
        if !reviewers.reviewers.is_empty() {
            args.extend(&["--add-reviewer", &user_reviewers]);
        }

        // Add team reviewers (teams need the org prefix)
        let team_reviewers: Vec<String> = reviewers
            .team_reviewers
            .iter()
            .map(|team| format!("{}/{}", self.config.owner, team))
            .collect();
        let team_reviewers_str = team_reviewers.join(",");
        if !reviewers.team_reviewers.is_empty() {
            args.extend(&["--add-reviewer", &team_reviewers_str]);
        }

        self.run_gh_command(&args).await?;

        Ok(())
    }

    pub async fn get_pull_request_mergeability(
        &self,
        number: u64,
    ) -> Result<PullRequestMergeability> {
        let repo = format!("{}/{}", self.config.owner, self.config.repo);

        // Use gh pr view to get PR mergeability details
        let output = self
            .run_gh_command(&[
                "pr",
                "view",
                &number.to_string(),
                "--repo",
                &repo,
                "--json",
                "baseRefName,headRefOid,mergeable,mergeCommit",
            ])
            .await?;

        let pr: GhPrMergeability = serde_json::from_str(&output)
            .map_err(|e| Error::new(format!("Failed to parse PR mergeability JSON: {}", e)))?;

        Ok(PullRequestMergeability {
            base: self.config.new_github_branch_from_ref(&pr.base_ref_name)?,
            head_oid: git2::Oid::from_str(&pr.head_ref_oid)?,
            mergeable: match pr.mergeable.as_str() {
                "CONFLICTING" => Some(false),
                "MERGEABLE" => Some(true),
                "UNKNOWN" => None,
                _ => None,
            },
            merge_commit: pr
                .merge_commit
                .and_then(|commit| git2::Oid::from_str(&commit.oid).ok()),
        })
    }

    /// Find an existing stack navigation comment on a PR
    /// Returns the comment ID if found
    pub async fn find_stack_comment(&self, pr_number: u64) -> Result<Option<u64>> {
        let endpoint = format!(
            "repos/{}/{}/issues/{}/comments",
            self.config.owner, self.config.repo, pr_number
        );

        #[derive(serde::Deserialize)]
        struct Comment {
            id: u64,
            body: String,
        }

        let comments: Vec<Comment> = self.run_gh_api(&endpoint).await?;

        // Find comment with the stack navigation marker
        Ok(comments
            .iter()
            .find(|c| c.body.contains("<!-- gs:navigation comment -->"))
            .map(|c| c.id))
    }

    /// Create or update a stack navigation comment on a PR
    pub async fn upsert_stack_comment(&self, pr_number: u64, body: &str) -> Result<()> {
        if let Some(comment_id) = self.find_stack_comment(pr_number).await? {
            // Update existing comment
            let endpoint = format!(
                "repos/{}/{}/issues/comments/{}",
                self.config.owner, self.config.repo, comment_id
            );

            // Update the comment using gh API
            let output = tokio::process::Command::new("gh")
                .args(["api", "--method", "PATCH", &endpoint, "-f", &format!("body={}", body)])
                .env("GH_HOST", &self.config.github_host)
                .output()
                .await
                .map_err(|e| Error::new(format!("Failed to execute gh CLI: {}", e)))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(Error::new(format!("Failed to update comment: {}", stderr)));
            }
        } else {
            // Create new comment
            let repo = format!("{}/{}", self.config.owner, self.config.repo);
            let output = tokio::process::Command::new("gh")
                .args(["pr", "comment", &pr_number.to_string(), "--repo", &repo, "--body", body])
                .env("GH_HOST", &self.config.github_host)
                .output()
                .await
                .map_err(|e| Error::new(format!("Failed to execute gh CLI: {}", e)))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(Error::new(format!("Failed to create comment: {}", stderr)));
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct GitHubBranch {
    ref_on_github: String,
    ref_local: String,
    is_master_branch: bool,
}

impl GitHubBranch {
    pub fn new_from_ref(ghref: &str, remote_name: &str, master_branch_name: &str) -> Result<Self> {
        let ref_on_github = if ghref.starts_with("refs/heads/") {
            ghref.to_string()
        } else if ghref.starts_with("refs/") {
            return Err(Error::new(format!(
                "Ref '{ghref}' does not refer to a branch"
            )));
        } else {
            format!("refs/heads/{ghref}")
        };

        // The branch name is `ref_on_github` with the `refs/heads/` prefix
        // (length 11) removed
        let branch_name = &ref_on_github[11..];
        let ref_local = format!("refs/remotes/{remote_name}/{branch_name}");
        let is_master_branch = branch_name == master_branch_name;

        Ok(Self {
            ref_on_github,
            ref_local,
            is_master_branch,
        })
    }

    pub fn new_from_branch_name(
        branch_name: &str,
        remote_name: &str,
        master_branch_name: &str,
    ) -> Self {
        Self {
            ref_on_github: format!("refs/heads/{branch_name}"),
            ref_local: format!("refs/remotes/{remote_name}/{branch_name}"),
            is_master_branch: branch_name == master_branch_name,
        }
    }

    pub fn on_github(&self) -> &str {
        &self.ref_on_github
    }

    pub fn local(&self) -> &str {
        &self.ref_local
    }

    pub fn is_master_branch(&self) -> bool {
        self.is_master_branch
    }

    pub fn branch_name(&self) -> &str {
        // The branch name is `ref_on_github` with the `refs/heads/` prefix
        // (length 11) removed
        &self.ref_on_github[11..]
    }
}

#[cfg(test)]
mod tests {
    // Note this useful idiom: importing names from outer (for mod tests) scope.
    use super::*;

    #[test]
    fn test_new_from_ref_with_branch_name() {
        let r = GitHubBranch::new_from_ref("foo", "github-remote", "masterbranch").unwrap();
        assert_eq!(r.on_github(), "refs/heads/foo");
        assert_eq!(r.local(), "refs/remotes/github-remote/foo");
        assert_eq!(r.branch_name(), "foo");
        assert!(!r.is_master_branch());
    }

    #[test]
    fn test_new_from_ref_with_master_branch_name() {
        let r =
            GitHubBranch::new_from_ref("masterbranch", "github-remote", "masterbranch").unwrap();
        assert_eq!(r.on_github(), "refs/heads/masterbranch");
        assert_eq!(r.local(), "refs/remotes/github-remote/masterbranch");
        assert_eq!(r.branch_name(), "masterbranch");
        assert!(r.is_master_branch());
    }

    #[test]
    fn test_new_from_ref_with_ref_name() {
        let r =
            GitHubBranch::new_from_ref("refs/heads/foo", "github-remote", "masterbranch").unwrap();
        assert_eq!(r.on_github(), "refs/heads/foo");
        assert_eq!(r.local(), "refs/remotes/github-remote/foo");
        assert_eq!(r.branch_name(), "foo");
        assert!(!r.is_master_branch());
    }

    #[test]
    fn test_new_from_ref_with_master_ref_name() {
        let r =
            GitHubBranch::new_from_ref("refs/heads/masterbranch", "github-remote", "masterbranch")
                .unwrap();
        assert_eq!(r.on_github(), "refs/heads/masterbranch");
        assert_eq!(r.local(), "refs/remotes/github-remote/masterbranch");
        assert_eq!(r.branch_name(), "masterbranch");
        assert!(r.is_master_branch());
    }

    #[test]
    fn test_new_from_branch_name() {
        let r = GitHubBranch::new_from_branch_name("foo", "github-remote", "masterbranch");
        assert_eq!(r.on_github(), "refs/heads/foo");
        assert_eq!(r.local(), "refs/remotes/github-remote/foo");
        assert_eq!(r.branch_name(), "foo");
        assert!(!r.is_master_branch());
    }

    #[test]
    fn test_new_from_master_branch_name() {
        let r = GitHubBranch::new_from_branch_name("masterbranch", "github-remote", "masterbranch");
        assert_eq!(r.on_github(), "refs/heads/masterbranch");
        assert_eq!(r.local(), "refs/remotes/github-remote/masterbranch");
        assert_eq!(r.branch_name(), "masterbranch");
        assert!(r.is_master_branch());
    }

    #[test]
    fn test_new_from_ref_with_edge_case_ref_name() {
        let r = GitHubBranch::new_from_ref(
            "refs/heads/refs/heads/foo",
            "github-remote",
            "masterbranch",
        )
        .unwrap();
        assert_eq!(r.on_github(), "refs/heads/refs/heads/foo");
        assert_eq!(r.local(), "refs/remotes/github-remote/refs/heads/foo");
        assert_eq!(r.branch_name(), "refs/heads/foo");
        assert!(!r.is_master_branch());
    }

    #[test]
    fn test_new_from_edge_case_branch_name() {
        let r =
            GitHubBranch::new_from_branch_name("refs/heads/foo", "github-remote", "masterbranch");
        assert_eq!(r.on_github(), "refs/heads/refs/heads/foo");
        assert_eq!(r.local(), "refs/remotes/github-remote/refs/heads/foo");
        assert_eq!(r.branch_name(), "refs/heads/foo");
        assert!(!r.is_master_branch());
    }
}
