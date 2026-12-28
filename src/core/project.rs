use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub fn normalize_path_str(path_str: &str) -> String {
    let mut s = path_str.to_string();
    if s.starts_with(r"\\?\") {
        s = s[4..].to_string();
    }
    s = s.replace('\\', "/");

    if cfg!(any(target_os = "windows", target_os = "macos")) {
        s.to_lowercase()
    } else {
        s
    }
}

pub fn normalize_path_internal(path: &Path) -> String {
    normalize_path_str(&path.to_string_lossy())
}

pub fn detect_project_root(current_dir: &Path) -> PathBuf {
    // Every normalized working directory is an independent history context.
    current_dir.to_path_buf()
}

fn parse_head_file(head_path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(head_path).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        Some(branch.to_string())
    } else {
        Some("detached".to_string())
    }
}

fn resolve_gitdir_from_file(dot_git_file: &Path, parent_dir: &Path) -> Option<PathBuf> {
    let content = std::fs::read_to_string(dot_git_file).ok()?;
    let first_line = content
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?;
    let raw_target = first_line.strip_prefix("gitdir:")?.trim();
    if raw_target.is_empty() {
        return None;
    }
    let target_path = Path::new(raw_target);
    if target_path.is_absolute() {
        Some(target_path.to_path_buf())
    } else {
        Some(parent_dir.join(target_path))
    }
}

/// Natively resolves the current Git branch by crawling up the directory tree
/// and stopping at the first `.git` marker (directory or linked-worktree file).
/// This avoids the OS overhead of spawning `git branch`.
pub fn resolve_git_branch(cwd: &Path) -> String {
    let mut current = cwd;
    loop {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            return parse_head_file(&dot_git.join("HEAD")).unwrap_or_else(|| "none".to_string());
        }
        if dot_git.is_file() {
            return resolve_gitdir_from_file(&dot_git, current)
                .and_then(|gitdir| parse_head_file(&gitdir.join("HEAD")))
                .unwrap_or_else(|| "none".to_string());
        }
        if let Some(parent) = current.parent() {
            current = parent;
        } else {
            break;
        }
    }
    "none".to_string()
}

pub fn hash_project_path(path: &Path) -> String {
    let mut hasher = Sha256::new();
    // Normalize BEFORE hashing to guarantee a single file identity
    let path_str = normalize_path_internal(path);
    hasher.update(path_str.as_bytes());
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_path_str() {
        let res = normalize_path_str("a\\b\\C");
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            assert_eq!(res, "a/b/c");
        } else {
            assert_eq!(res, "a/b/C");
        }
    }

    #[test]
    fn test_hash_project_path() {
        let h1 = hash_project_path(Path::new("a/b/c"));
        let h2 = hash_project_path(Path::new("a\\b\\c"));
        assert_eq!(h1, h2);
    }

    #[test]
    fn test_resolve_git_branch() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        std::fs::create_dir(&git_dir).unwrap();

        let head_path = git_dir.join("HEAD");
        std::fs::write(&head_path, "ref: refs/heads/feature/fast-git\n").unwrap();

        let sub_dir = dir.path().join("src/nested");
        std::fs::create_dir_all(&sub_dir).unwrap();

        let branch = resolve_git_branch(&sub_dir);
        assert_eq!(branch, "feature/fast-git");
    }

    #[test]
    fn test_resolve_git_branch_linked_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let main_git = dir.path().join("repo/.git");
        let worktree_meta = main_git.join("worktrees/feat-wt");
        std::fs::create_dir_all(&worktree_meta).unwrap();
        std::fs::write(worktree_meta.join("HEAD"), "ref: refs/heads/feat/wt\n").unwrap();

        // Relative gitdir pointer
        let wt_rel = dir.path().join("wt-rel");
        let wt_rel_nested = wt_rel.join("src/deep");
        std::fs::create_dir_all(&wt_rel_nested).unwrap();
        std::fs::write(
            wt_rel.join(".git"),
            "gitdir: ../repo/.git/worktrees/feat-wt\n",
        )
        .unwrap();
        assert_eq!(resolve_git_branch(&wt_rel_nested), "feat/wt");

        // Absolute gitdir pointer
        let wt_abs = dir.path().join("wt-abs");
        std::fs::create_dir_all(&wt_abs).unwrap();
        std::fs::write(
            wt_abs.join(".git"),
            format!("gitdir: {}\n", worktree_meta.display()),
        )
        .unwrap();
        assert_eq!(resolve_git_branch(&wt_abs), "feat/wt");
    }

    #[test]
    fn test_resolve_git_branch_nested_worktree_stops_at_first_marker() {
        let dir = tempfile::tempdir().unwrap();

        // Outer checkout on 'main'
        let outer_git = dir.path().join("outer/.git");
        let inner_wt_meta = outer_git.join("worktrees/inner-feat");
        std::fs::create_dir_all(&inner_wt_meta).unwrap();
        std::fs::write(outer_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(inner_wt_meta.join("HEAD"), "ref: refs/heads/feature\n").unwrap();

        // Inner linked worktree placed inside outer checkout
        let inner_wt = dir.path().join("outer/packages/inner");
        let inner_nested = inner_wt.join("src/module");
        std::fs::create_dir_all(&inner_nested).unwrap();
        std::fs::write(
            inner_wt.join(".git"),
            "gitdir: ../../.git/worktrees/inner-feat\n",
        )
        .unwrap();

        assert_eq!(resolve_git_branch(&inner_nested), "feature");
    }

    #[test]
    fn test_resolve_git_branch_broken_gitdir_does_not_leak_outer() {
        let dir = tempfile::tempdir().unwrap();

        // Outer checkout on 'main'
        let outer_git = dir.path().join("outer/.git");
        std::fs::create_dir_all(&outer_git).unwrap();
        std::fs::write(outer_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        // Inner .git file with broken gitdir pointer
        let inner = dir.path().join("outer/broken-wt/sub");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(
            dir.path().join("outer/broken-wt/.git"),
            "gitdir: ./does-not-exist\n",
        )
        .unwrap();

        assert_eq!(resolve_git_branch(&inner), "none");
    }

    #[test]
    fn test_resolve_git_branch_detached_head() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        std::fs::create_dir(&git_dir).unwrap();
        std::fs::write(
            git_dir.join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();

        assert_eq!(resolve_git_branch(dir.path()), "detached");
    }
}
