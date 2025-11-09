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

/// Navigate up the stack (away from trunk, towards tip)
pub async fn up(
    _jj: &crate::jj::Jujutsu,
    _config: &crate::config::Config,
) -> Result<()> {
    // First, find children of the current commit
    // We'll use jj log to find immediate children of @
    let log_result = tokio::process::Command::new("jj")
        .args(["log", "-r", "@+", "-T", "commit_id", "--no-graph"])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute jj: {}", e)))?;

    if !log_result.status.success() {
        let stderr = String::from_utf8_lossy(&log_result.stderr);
        return Err(Error::new(format!("Failed to find children: {}", stderr)));
    }

    let children_output = String::from_utf8_lossy(&log_result.stdout);
    let children: Vec<&str> = children_output
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();

    if children.is_empty() {
        return Err(Error::new(
            "Already at the top of the stack (no children)".to_string(),
        ));
    }

    // If there's only one child, navigate to it
    // If there are multiple children, navigate to the first one (could be enhanced to prompt user)
    let target = children[0];

    if children.len() > 1 {
        output(
            "⚠️",
            "Multiple children found. Navigating to first one. Use 'jj edit' directly to choose a specific child.",
        )?;
    }

    let result = tokio::process::Command::new("jj")
        .args(["edit", target])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute jj: {}", e)))?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(Error::new(format!("Failed to navigate up: {}", stderr)));
    }

    let stdout = String::from_utf8_lossy(&result.stdout);
    output("⬆️", &format!("Moved up the stack\n{}", stdout.trim()))?;

    Ok(())
}

/// Navigate down the stack (towards trunk)
pub async fn down(
    _jj: &crate::jj::Jujutsu,
    _config: &crate::config::Config,
) -> Result<()> {
    // Use jj to navigate to the parent commit
    // The parent of @ is @-
    let result = tokio::process::Command::new("jj")
        .args(["edit", "@-"])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute jj: {}", e)))?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        // Check if we're already at the bottom of the stack
        if stderr.contains("No such revision") || stderr.contains("doesn't have a parent") {
            return Err(Error::new(
                "Already at the bottom of the stack (trunk)".to_string(),
            ));
        }
        return Err(Error::new(format!("Failed to navigate down: {}", stderr)));
    }

    let stdout = String::from_utf8_lossy(&result.stdout);
    output("⬇️", &format!("Moved down the stack\n{}", stdout.trim()))?;

    Ok(())
}

/// Navigate to the top of the stack (furthest from trunk)
pub async fn top(
    _jj: &crate::jj::Jujutsu,
    _config: &crate::config::Config,
) -> Result<()> {
    // Find the top of the stack using heads of all descendants
    // heads(@::) gives us the topmost commits in the descendant tree
    let log_result = tokio::process::Command::new("jj")
        .args(["log", "-r", "heads(@::)", "-T", "commit_id", "--no-graph"])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute jj: {}", e)))?;

    if !log_result.status.success() {
        let stderr = String::from_utf8_lossy(&log_result.stderr);
        return Err(Error::new(format!("Failed to find top of stack: {}", stderr)));
    }

    let top_output = String::from_utf8_lossy(&log_result.stdout);
    let tops: Vec<&str> = top_output
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();

    if tops.is_empty() {
        return Err(Error::new(
            "Could not find top of stack".to_string(),
        ));
    }

    let target = tops[0];

    if tops.len() > 1 {
        output(
            "⚠️",
            "Multiple branch heads found. Navigating to first one. Use 'jj edit' directly to choose a specific head.",
        )?;
    }

    let result = tokio::process::Command::new("jj")
        .args(["edit", target])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute jj: {}", e)))?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(Error::new(format!("Failed to navigate to top: {}", stderr)));
    }

    let stdout = String::from_utf8_lossy(&result.stdout);
    output("⏫", &format!("Moved to top of stack\n{}", stdout.trim()))?;

    Ok(())
}

/// Navigate to the bottom of the stack (closest to trunk)
pub async fn bottom(
    _jj: &crate::jj::Jujutsu,
    _config: &crate::config::Config,
) -> Result<()> {
    // Find the bottom of the stack - the first mutable commit above trunk
    // roots(trunk()..) gives us the bottom-most commits after trunk
    let log_result = tokio::process::Command::new("jj")
        .args(["log", "-r", "roots(trunk()..@)", "-T", "commit_id", "--no-graph"])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute jj: {}", e)))?;

    if !log_result.status.success() {
        let stderr = String::from_utf8_lossy(&log_result.stderr);
        return Err(Error::new(format!("Failed to find bottom of stack: {}", stderr)));
    }

    let bottom_output = String::from_utf8_lossy(&log_result.stdout);
    let bottoms: Vec<&str> = bottom_output
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();

    if bottoms.is_empty() {
        return Err(Error::new(
            "Could not find bottom of stack".to_string(),
        ));
    }

    let target = bottoms[0];

    if bottoms.len() > 1 {
        output(
            "⚠️",
            "Multiple stack roots found. Navigating to first one.",
        )?;
    }

    let result = tokio::process::Command::new("jj")
        .args(["edit", target])
        .output()
        .await
        .map_err(|e| Error::new(format!("Failed to execute jj: {}", e)))?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(Error::new(format!("Failed to navigate to bottom: {}", stderr)));
    }

    let stdout = String::from_utf8_lossy(&result.stdout);
    output("⏬", &format!("Moved to bottom of stack\n{}", stdout.trim()))?;

    Ok(())
}
