---
title: "Sync, Backup & Obsidian"
order: 4
---
Your Personal Knowledge Graph lives in SQLite (`~/.rocky/rocky.db`) and exports clean JSON and Markdown snapshots so you never lose your history.

---

## Git backup & cross-machine sync

Rocky can version-control your exported PKG (`pkg.json` and Markdown notes) as a git repository:

```bash
# 1. Enable sync in ~/.config/rocky/config.toml
[sync]
enabled = true
auto_commit = true
remote = "origin"
branch = "main"

# 2. Initialize and push to a private repo
rocky sync --init git@github.com:you/my-rocky-pkg.git
rocky sync --push
rocky sync --status
```

### Manual export & restore

```bash
rocky export                   # writes ~/.rocky/pkg/pkg.json (v2 format: nodes, edges, reviews, lessons, IQ history)
rocky restore path/to/pkg.json # restores from a backup
```

---

## Obsidian integration

Every topic in your PKG can also be written as a Markdown note with YAML frontmatter into `[export].pkg_dir`. Point `pkg_dir` directly at a folder inside your Obsidian vault:

```toml
[export]
pkg_dir = "~/Documents/Obsidian/MyVault/rocky"
```

Notes are organized by domain and include frontmatter (`domain`, `stability`, `difficulty`, `review_count`, `repos`), making them queryable with Obsidian's **Dataview** plugin:

```text
TABLE domain, round(stability, 1) AS stability, review_count AS reviews
FROM "rocky"
SORT stability ASC
LIMIT 15
```
