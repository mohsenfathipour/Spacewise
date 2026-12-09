//! Docker suggestions via the docker CLI. Docker.raw itself is never touched;
//! Docker Desktop gives freed space back to macOS on its own after a prune.

use crate::model::{ActionKind, Category, Risk, Suggestion};
use crate::util::{find_bin, run};
use std::time::Duration;

pub fn docker_bin() -> Option<String> {
    find_bin(&[
        "/usr/local/bin/docker",
        "/opt/homebrew/bin/docker",
        "/Applications/Docker.app/Contents/Resources/bin/docker",
    ])
}

/// "11.7GB (59%)" / "843.1MB" / "0B" → bytes (Docker uses decimal units).
pub fn parse_size(s: &str) -> u64 {
    let s = s.split_whitespace().next().unwrap_or("").trim();
    let idx = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (num, unit) = s.split_at(idx);
    let n: f64 = num.parse().unwrap_or(0.0);
    let mul = match unit.to_ascii_uppercase().as_str() {
        "B" => 1.0,
        "KB" | "K" => 1e3,
        "MB" | "M" => 1e6,
        "GB" | "G" => 1e9,
        "TB" | "T" => 1e12,
        _ => 0.0,
    };
    (n * mul) as u64
}

/// The whitelisted commands a suggestion id may run.
pub fn command_for(id: &str) -> Option<Vec<&'static str>> {
    Some(match id {
        "docker:images" => vec!["image", "prune", "-a", "-f"],
        "docker:build-cache" => vec!["builder", "prune", "-f"],
        "docker:containers" => vec!["container", "prune", "-f"],
        _ => return None,
    })
}

pub fn suggestions() -> Vec<Suggestion> {
    let Some(bin) = docker_bin() else { return vec![] };
    let Ok(out) = run(&bin, &["system", "df", "--format", "{{json .}}"], Duration::from_secs(20)) else {
        return vec![];
    };
    let mut v = Vec::new();
    for line in out.lines() {
        let Ok(j) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let typ = j["Type"].as_str().unwrap_or("");
        let reclaim = parse_size(j["Reclaimable"].as_str().unwrap_or("0B"));
        if reclaim < 50_000_000 {
            continue;
        }
        let total = j["TotalCount"].as_str().map(str::to_string).unwrap_or_else(|| j["TotalCount"].to_string());
        let active = j["Active"].as_str().map(str::to_string).unwrap_or_else(|| j["Active"].to_string());
        let (id, title, detail, risk) = match typ {
            "Images" => ("docker:images", "Unused Docker images",
                format!("{total} images, {active} used by a container. Removes every image no container uses (`docker image prune -a`). They are pulled again when needed."),
                Risk::Review),
            "Build Cache" => ("docker:build-cache", "Docker build cache",
                "Layers cached by `docker build`. Next builds start cold (`docker builder prune`).".to_string(),
                Risk::Safe),
            "Containers" => ("docker:containers", "Stopped Docker containers",
                format!("{total} containers, {active} running. Removes stopped ones and anything written inside them (`docker container prune`)."),
                Risk::Careful),
            _ => continue, // volumes hold data: never suggested
        };
        v.push(Suggestion {
            id: id.into(), category: Category::Docker, title: title.into(), detail, path: None,
            bytes: reclaim, risk, action: ActionKind::Command, permanent_ok: false, modified: None,
        });
    }
    v
}
