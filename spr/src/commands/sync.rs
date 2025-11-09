/*
 * Copyright (c) Radical HQ Limited
 *
 * This source code is licensed under the MIT license found in the
 * LICENSE file in the root directory of this source tree.
 */

use crate::{
    error::{Error, Result},
    output::output,
};

#[derive(Debug, clap::Parser)]
pub struct SyncOptions {}

pub async fn sync(
    _opts: SyncOptions,
    jj: &crate::jj::Jujutsu,
    _gh: &mut crate::github::GitHub,
    config: &crate::config::Config,
) -> Result<()> {
    output("🔄", "Syncing stack with trunk...")?;

    // Fetch latest trunk from remote
    output("📥", "Fetching latest trunk...")?;
    let fetch_result = tokio::process::Command::new("git")
        .args([
            "fetch",
            "--no-write-fetch-head",
            &config.remote_name,
            config.master_ref.on_github(),
        ])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute git fetch: {}", e)))?;

    if !fetch_result.status.success() {
        let stderr = String::from_utf8_lossy(&fetch_result.stderr);
        return Err(Error::new(format!("git fetch failed: {}", stderr)));
    }

    // Find commits that are in the stack but not yet on trunk
    // Using revset: (trunk()..@) - this gives us commits that are descendants of trunk but not on trunk
    let stack_commits_output = jj
        .run_captured_with_args([
            "log",
            "-r",
            "trunk()..@",
            "-T",
            "commit_id",
            "--no-graph",
        ])
        .map_err(|e| Error::new(format!("Failed to get stack commits: {}", e)))?;

    let stack_commits: Vec<&str> = stack_commits_output
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();

    if stack_commits.is_empty() {
        output("✅", "Stack is already synced with trunk - no commits to rebase")?;
        return Ok(());
    }

    output(
        "📊",
        &format!("Found {} commits in stack to rebase", stack_commits.len()),
    )?;

    // Find the root commits in the stack - these are commits in trunk()..@ that don't have parents in trunk()..@
    // We exclude empty commits because they represent already-merged work
    // We'll rebase from these roots, which will bring all their descendants along
    let roots_output = jj
        .run_captured_with_args([
            "log",
            "-r",
            "roots(trunk()..@) & ~empty()",
            "-T",
            "commit_id",
            "--no-graph",
        ])
        .map_err(|e| Error::new(format!("Failed to get stack roots: {}", e)))?;

    let roots: Vec<&str> = roots_output
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();

    if roots.is_empty() {
        output("✅", "All commits in stack are already on trunk - nothing to rebase")?;
        return Ok(());
    }

    // Rebase the stack onto trunk
    // We use -s (source) to rebase all descendants of the root commits
    output("🔧", "Rebasing stack onto latest trunk...")?;

    for root in &roots {
        let rebase_result = tokio::process::Command::new("jj")
            .args(["rebase", "-s", root, "-d", "trunk()"])
            .output()
            .await
            .map_err(|e| Error::new(format!("Failed to execute jj rebase: {}", e)))?;

        if !rebase_result.status.success() {
            let stderr = String::from_utf8_lossy(&rebase_result.stderr);
            return Err(Error::new(format!("jj rebase failed: {}", stderr)));
        }
    }

    // If there were multiple roots, we need to rebase them again but as a batch
    // This is a no-op but ensures the working copy is updated correctly
    let rebase_result = tokio::process::Command::new("jj")
        .args(["rebase", "-r", "@", "-d", "@"])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute final jj rebase: {}", e)))?;

    if !rebase_result.status.success() {
        let stderr = String::from_utf8_lossy(&rebase_result.stderr);
        return Err(Error::new(format!("jj rebase failed: {}", stderr)));
    }

    output("✅", "Stack rebased successfully!")?;
    output(
        "💡",
        "Run 'jj spr diff --all' to update all PRs in the stack",
    )?;

    Ok(())
}
