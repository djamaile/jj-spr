/*
 * Copyright (c) Radical HQ Limited
 *
 * This source code is licensed under the MIT license found in the
 * LICENSE file in the root directory of this source tree.
 */

use crate::error::Error;
use crate::error::Result;
use serde::Deserialize;
use serde_json;

#[derive(Deserialize, Debug)]
struct PrListItem {
    number: u64,
    title: String,
    url: String,
    #[serde(rename = "headRefName")]
    head_ref_name: String,
}

pub async fn list(_gh: &crate::github::GitHub, config: &crate::config::Config) -> Result<()> {
    let repo = format!("{}/{}", config.owner, config.repo);

    // Use gh pr list with JSON output
    let output = tokio::process::Command::new("gh")
        .args([
            "pr",
            "list",
            "--state",
            "open",
            "--author",
            "@me",
            "--json",
            "number,title,url,headRefName",
            "--repo",
            &repo,
        ])
        .env("GH_HOST", &config.github_host)
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute gh CLI: {}. Is gh installed?", e)))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::new(format!("gh pr list failed: {}", stderr)));
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| Error::new(format!("Failed to parse gh CLI output: {}", e)))?;

    let prs: Vec<PrListItem> = serde_json::from_str(&stdout)
        .map_err(|e| Error::new(format!("Failed to parse JSON: {}", e)))?;

    print_pr_info(prs)
}

fn print_pr_info(prs: Vec<PrListItem>) -> Result<()> {
    let term = console::Term::stdout();
    for pr in prs {
        term.write_line(&format!(
            "#{} {} {}",
            pr.number,
            console::style(&pr.title).bold(),
            console::style(&pr.url).dim(),
        ))
        .map_err(|e| Error::new(format!("Failed to write output: {}", e)))?;
    }
    Ok(())
}
