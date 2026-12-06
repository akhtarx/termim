use crate::cli::args::Commands;
use crate::core::fundamentals::FundamentalsRegistry;
use crate::core::history::{
    append_to_file_locked, prune_log, read_file_locked, read_file_tail, sanitize_command,
};
use crate::core::intelligence::analyze_project;
use crate::core::project::hash_project_path;
use crate::core::risk::{assess_risk, explain_command, RiskLevel};
use crate::utils::constants::{
    MAX_FILE_SIZE_BYTES, MAX_GLOBAL_STATS_LINES, MAX_HISTORY_LINES, MAX_TRANSITION_LINES,
    PROJECTS_DIR,
};
use crate::utils::paths::termim_home_dir;
use crate::utils::update::{check_for_updates, fetch_star_count_cached};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
struct TransitionRecord {
    prev: String,
    next: String,
    exit: i32,
    branch: String,
}

/// Returns true if accessible plain-text output is requested via `--accessible`,
/// `TERMIM_ACCESSIBLE=1`, or `NO_COLOR`.
pub fn is_accessible_mode(flag: bool) -> bool {
    if flag {
        return true;
    }
    if std::env::var_os("NO_COLOR").is_some() {
        return true;
    }
    matches!(
        std::env::var("TERMIM_ACCESSIBLE").as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

pub fn handle_command(
    command: Commands,
    current_dir: PathBuf,
    root: PathBuf,
    hash: String,
    accessible_flag: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let accessible = is_accessible_mode(accessible_flag);
    match command {
        Commands::Log {
            command_str,
            prev,
            exit,
            cwd: _,
            pre_exec,
            post_exec,
        } => {
            let sanitized_cmd = sanitize_command(&command_str);
            if sanitized_cmd.is_empty() {
                return Ok(());
            }

            let do_history = pre_exec || !post_exec;
            let do_transitions = post_exec || !pre_exec;

            let projects_dir = termim_home_dir().join(PROJECTS_DIR);

            if do_history {
                // Atomic Direct-to-Disk Logging
                let _ = std::fs::create_dir_all(&projects_dir);
                let project_file = projects_dir.join(format!("{}.txt", hash));
                if let Err(e) = append_to_file_locked(&project_file, &sanitized_cmd) {
                    eprintln!("[termim] warn: could not write history: {}", e);
                }
                // Atomic prune — keeps newest MAX_HISTORY_LINES entries
                let _ = prune_log(&project_file, MAX_HISTORY_LINES);

                // Global Stats backup (atomic append + prune)
                let global_path = termim_home_dir().join("global_stats.txt");
                let _ = append_to_file_locked(&global_path, &sanitized_cmd);
                let _ = prune_log(&global_path, MAX_GLOBAL_STATS_LINES);
            }

            // Behavioral Intelligence: Record Behavioral Transition (State-Aware Learning)
            if do_transitions {
                if let Some(prev_cmd) = prev {
                    let sanitized_prev = sanitize_command(&prev_cmd);
                    if !sanitized_prev.is_empty() && sanitized_prev != sanitized_cmd {
                        let _ = std::fs::create_dir_all(&projects_dir);
                        let trans_file = projects_dir.join(format!("{}_transitions.txt", hash));
                        let exit_code = exit.unwrap_or(0);
                        let branch_str = crate::core::project::resolve_git_branch(&current_dir);
                        let record_obj = TransitionRecord {
                            prev: sanitized_prev,
                            next: sanitized_cmd,
                            exit: exit_code,
                            branch: branch_str,
                        };
                        if let Ok(record) = serde_json::to_string(&record_obj) {
                            let _ = append_to_file_locked(&trans_file, &record);
                            // Atomic prune — keeps newest MAX_TRANSITION_LINES entries
                            let _ = prune_log(&trans_file, MAX_TRANSITION_LINES);
                        }
                    }
                }
            }
        }

        Commands::Query {
            prev,
            cwd: _,
            history_only,
            suggest_only,
        } => {
            let projects_dir = termim_home_dir().join(PROJECTS_DIR);
            let hist_file = projects_dir.join(format!("{}.txt", hash));
            let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

            // v1.1.0: Context-Aware Retrieval (Failure & Branch awareness)
            let prev_exit = std::env::var("TERMIM_LAST_EXIT")
                .ok()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);

            // 1. Behavioral Prediction: Freq-Ranked Transitions (v1.4.0: Optional)
            if !history_only {
                if let Some(p) = prev.clone() {
                    let sanitized_p = sanitize_command(&p);
                    let trans_file = projects_dir.join(format!("{}_transitions.txt", hash));
                    if let Ok(content) = read_file_locked(&trans_file) {
                        let mut transitions = std::collections::HashMap::with_capacity(100);
                        let target_branch = crate::core::project::resolve_git_branch(&current_dir);

                        for line in content.lines() {
                            if let Ok(rec) = serde_json::from_str::<TransitionRecord>(line) {
                                if rec.prev == sanitized_p {
                                    let mut weight = 1;
                                    if rec.branch == target_branch {
                                        weight += 500;
                                    }
                                    if prev_exit != 0 && rec.exit == 0 {
                                        weight += 1000;
                                    }
                                    *transitions.entry(rec.next).or_insert(0) += weight;
                                }
                            } else {
                                // Fallback to legacy delimiter format
                                let parts: Vec<_> = line.split(" ::: ").collect();
                                if parts.len() >= 2 && parts[0] == sanitized_p {
                                    let mut weight = 1;
                                    if parts.len() == 4 {
                                        if parts[3] == target_branch {
                                            weight += 500;
                                        }
                                        let captured_exit = parts[2].parse::<i32>().unwrap_or(0);
                                        if prev_exit != 0 && captured_exit == 0 {
                                            weight += 1000;
                                        }
                                    }
                                    *transitions.entry(parts[1].to_string()).or_insert(0) += weight;
                                }
                            }
                        }
                        let mut ranked: Vec<_> = transitions.into_iter().collect();

                        // Apply Risk Penalties to bury dangerous commands
                        ranked.retain(|(cmd, _)| assess_risk(cmd) != RiskLevel::Dangerous);

                        for (cmd, score) in ranked.iter_mut() {
                            if assess_risk(cmd) == RiskLevel::Caution {
                                *score -= 2_000;
                            }
                        }

                        ranked.sort_by_key(|b| std::cmp::Reverse(b.1));
                        for (cmd, _) in ranked {
                            if seen.insert(cmd.clone()) {
                                println!("{}", cmd);
                            }
                        }
                    }
                }

                // v1.0.5: Fundamentals Fallback (Sub-millisecond dispatch)
                if seen.is_empty() {
                    if let Some(p) = prev {
                        let fundamentals: Vec<&'static str> =
                            FundamentalsRegistry::get_suggested_follow_ups(&p);
                        for f in fundamentals {
                            let f_str: String = f.to_string();
                            if seen.insert(f_str.clone()) {
                                println!("{}", f_str);
                            }
                        }
                    }
                }
            }

            // 2. Standard History Fallback — memory-efficient tail read
            if !suggest_only {
                if let Ok(lines) = read_file_tail(&hist_file, MAX_HISTORY_LINES) {
                    for line in lines.iter().rev() {
                        if seen.insert(line.clone()) {
                            println!("{}", line);
                        }
                    }
                }
            }

            // Global history is intentionally excluded from --history-only.
            // Shell integrations use this mode for the local cache before
            // handing control back to the shell's native global history.
            if !suggest_only && !history_only {
                let global_path = termim_home_dir().join("global_stats.txt");

                if let Ok(lines) = read_file_tail(&global_path, MAX_GLOBAL_STATS_LINES) {
                    for line in lines.iter().rev() {
                        if seen.insert(line.clone()) {
                            println!("{}", line);
                        }
                    }
                }
            }
        }

        Commands::Suggest {
            prefix,
            prev,
            cwd: _,
            limit,
        } => {
            let profile = analyze_project(&root);
            let mut counts = std::collections::HashMap::with_capacity(200);
            let projects_dir = termim_home_dir().join(PROJECTS_DIR);

            // 1. Behavioral Habits (Absolute Weight)
            if let Some(p) = prev {
                let sanitized_p = sanitize_command(&p);
                let trans_file = projects_dir.join(format!("{}_transitions.txt", hash));
                let prev_exit = std::env::var("TERMIM_LAST_EXIT")
                    .ok()
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(0);
                let target_branch = crate::core::project::resolve_git_branch(&current_dir);

                if let Ok(content) = read_file_locked(&trans_file) {
                    for line in content.lines() {
                        if let Ok(rec) = serde_json::from_str::<TransitionRecord>(line) {
                            if rec.prev == sanitized_p {
                                let mut weight = 1000;
                                if rec.branch == target_branch {
                                    weight += 500;
                                }
                                if prev_exit != 0 && rec.exit == 0 {
                                    weight += 1000;
                                }
                                *counts.entry(rec.next).or_insert(0) += weight;
                            }
                        } else {
                            // Fallback to legacy format
                            let parts: Vec<_> = line.split(" ::: ").collect();
                            if parts.len() >= 2 && parts[0] == sanitized_p {
                                let mut weight = 1000;
                                if parts.len() == 4 {
                                    if parts[3] == target_branch {
                                        weight += 500;
                                    }
                                    let captured_exit = parts[2].parse::<i32>().unwrap_or(0);
                                    if prev_exit != 0 && captured_exit == 0 {
                                        weight += 1000;
                                    }
                                }
                                *counts.entry(parts[1].to_string()).or_insert(0) += weight;
                            }
                        }
                    }
                }
            }

            // 2. Directory History (1x Weight) — tail read
            let hist_file = projects_dir.join(format!("{}.txt", hash));
            if let Ok(lines) = read_file_tail(&hist_file, MAX_HISTORY_LINES) {
                for line in lines {
                    *counts.entry(line).or_insert(0) += 1;
                }
            }

            // 3. Proactive Ecosystem Advice (50x Multiplier)
            for s in &profile.suggestions {
                *counts.entry(s.command.clone()).or_insert(0) += s.base_score * 50;
            }

            // 4. Unified Weighted Ranking & Filtering
            let prefix_str = prefix.unwrap_or_default().to_lowercase();
            let mut ranked: Vec<_> = counts.into_iter().collect();

            // Apply Risk Penalties to bury dangerous commands
            ranked.retain(|(cmd, _)| assess_risk(cmd) != RiskLevel::Dangerous);

            for (cmd, score) in ranked.iter_mut() {
                if assess_risk(cmd) == RiskLevel::Caution {
                    *score -= 2_000;
                }
            }

            ranked.sort_by_key(|b| std::cmp::Reverse(b.1));

            let final_limit = limit.unwrap_or(10);
            let filtered: Vec<_> = ranked
                .into_iter()
                .map(|(cmd, _)| cmd)
                .filter(|c| prefix_str.is_empty() || c.to_lowercase().contains(&prefix_str))
                .take(final_limit)
                .collect();

            if filtered.is_empty() {
                println!("No suggestions found for this context.");
            } else {
                if prefix_str.is_empty() {
                    println!(
                        "Proactive Advice for {} directory:",
                        if profile.ecosystems.is_empty() {
                            "this"
                        } else {
                            "this stack"
                        }
                    );
                }
                for (idx, cmd) in filtered.iter().enumerate() {
                    if accessible {
                        let risk = assess_risk(cmd);
                        println!("  {}. [{}] {}", idx + 1, risk.label(), cmd);
                    } else {
                        println!(" {}", cmd);
                    }
                }
            }
        }

        Commands::Stats { scope } => {
            let target_path = if scope.to_lowercase() == "all" || scope.to_lowercase() == "global" {
                termim_home_dir().join("global_stats.txt")
            } else if scope.to_lowercase() == "this" || scope.to_lowercase() == "local" {
                termim_home_dir()
                    .join(PROJECTS_DIR)
                    .join(format!("{}.txt", hash))
            } else {
                eprintln!("Error: Invalid scope '{}'. Use 'this' or 'all'.", scope);
                return Ok(());
            };

            if let Ok(content) = read_file_locked(&target_path) {
                let mut counts = std::collections::HashMap::new();
                let mut total = 0;
                for line in content.lines() {
                    if !line.is_empty() {
                        *counts.entry(line.to_string()).or_insert(0) += 1;
                        total += 1;
                    }
                }

                let mut ranked: Vec<_> = counts.into_iter().collect();
                ranked.sort_by_key(|b| std::cmp::Reverse(b.1));

                println!("=== Termim Usage Statistics ({}) ===", scope);
                println!("Total Commands Logged: {}", total);
                println!("-----------------------------------------------\n");
                println!("Top 10 Most Used Commands:");

                for (cmd, count) in ranked.iter().take(10) {
                    let pct = if total == 0 {
                        0.0
                    } else {
                        (*count as f64 / total as f64) * 100.0
                    };
                    if accessible {
                        println!("{:>5.1}% ({} runs): {}", pct, count, cmd);
                    } else {
                        let bar_len = (pct / 5.0) as usize;
                        let bar = "■".repeat(bar_len);
                        println!("{:>5.1}% | {:<10} | {}", pct, bar, cmd);
                    }
                }
                println!("\n-----------------------------------------------");
            } else {
                println!("No statistics recorded yet.");
            }
        }

        Commands::Explain { command_str } => {
            let sanitized = sanitize_command(&command_str);
            let target = if sanitized.is_empty() {
                command_str.trim().to_string()
            } else {
                sanitized
            };
            let explanation = explain_command(&target);
            println!("Command   : {}", target);
            println!("Risk Level: {}", explanation.level.label());
            println!("Summary   : {}", explanation.summary);
            println!("Guidance  : {}", explanation.guidance);
        }

        Commands::Doctor => {
            println!("=== Termim Diagnostic Check (v1.2.7) ===\n");
            println!("Mode: Pure CLI (Zero-Daemon / Zero-DB)");
            println!("Version: {}", env!("CARGO_PKG_VERSION"));

            let home = termim_home_dir();
            let mut all_ok = true;

            // ── Directory checks ─────────────────────────────────────────
            println!("\n[Directories]");
            let projects = home.join(PROJECTS_DIR);
            let dir_ok = projects.exists();
            println!(
                "  History dir   : {} {}",
                projects.display(),
                if dir_ok { "[OK]" } else { "[MISSING]" }
            );
            if !dir_ok {
                all_ok = false;
            }

            // ── Permission check ─────────────────────────────────────────
            let perm_ok = std::fs::create_dir_all(&projects).is_ok();
            println!(
                "  Write access  : {}",
                if perm_ok {
                    "[OK]"
                } else {
                    "[FAIL - check directory permissions]"
                }
            );
            if !perm_ok {
                all_ok = false;
            }

            // ── File health ──────────────────────────────────────────────
            println!("\n[File Health]");
            let registry = home.join("registry.txt");
            println!(
                "  Registry      : {} {}",
                registry.display(),
                if registry.exists() {
                    "[OK]"
                } else {
                    "[not created yet — run 'termim init']"
                }
            );
            let global_stats = home.join("global_stats.txt");
            if global_stats.exists() {
                let size = std::fs::metadata(&global_stats)
                    .map(|m| m.len())
                    .unwrap_or(0);
                let lines = read_file_locked(&global_stats)
                    .map(|s| s.lines().count())
                    .unwrap_or(0);
                println!(
                    "  Global stats  : {} lines, {:.1} KB {}",
                    lines,
                    size as f64 / 1024.0,
                    if size > MAX_FILE_SIZE_BYTES {
                        "[WARN: over size cap, will prune on next log]"
                    } else {
                        "[OK]"
                    }
                );
            } else {
                println!("  Global stats  : [not created yet]");
            }

            // ── Shell plugin checks ──────────────────────────────────────
            println!("\n[Shell Plugins]");
            let mut found_any_shell = false;
            for shell in &["bash.sh", "zsh.sh", "fish.fish", "powershell.ps1"] {
                let plugin_path = home.join("shell").join(shell);
                let status = if plugin_path.exists() {
                    found_any_shell = true;
                    // Sanity-read the first line to verify it's non-empty
                    let readable = std::fs::read_to_string(&plugin_path)
                        .map(|c| !c.trim().is_empty())
                        .unwrap_or(false);
                    if readable {
                        "[OK]"
                    } else {
                        "[WARN: file is empty]"
                    }
                } else {
                    "[MISSING]"
                };
                println!("  ~/.termim/shell/{:<20} {}", shell, status);
            }
            if !found_any_shell {
                all_ok = false;
            }

            // ── Latency check ────────────────────────────────────────────
            println!("\n[Self-Latency Check]");
            let t_start = std::time::Instant::now();
            let _bench_hash = hash_project_path(&current_dir);
            let elapsed = t_start.elapsed();

            let ops_per_sec = if elapsed.as_secs_f64() > 0.0 {
                (1.0 / elapsed.as_secs_f64()) as u64
            } else {
                0
            };

            // Format operations per second with commas
            let ops_str = ops_per_sec.to_string();
            let mut formatted_ops = String::new();
            for (i, c) in ops_str.chars().rev().enumerate() {
                if i > 0 && i % 3 == 0 {
                    formatted_ops.push(',');
                }
                formatted_ops.push(c);
            }
            let formatted_ops: String = formatted_ops.chars().rev().collect();

            println!(
                "  Core hash cost: {:?} (capable of {} operations in 1 second)",
                elapsed, formatted_ops
            );

            // ── Summary ──────────────────────────────────────────────────
            println!("\n[Summary]");
            if all_ok {
                println!("  ✅ All checks passed. Termim is healthy.");
            } else {
                println!("  ⚠️  One or more checks failed. Run the installer to repair.");
            }
        }

        Commands::Init => {
            println!(
                "Termim already tracks each working directory independently: {}",
                current_dir.display()
            );
        }

        Commands::Update => {
            check_for_updates();
        }

        Commands::Clear { scope, force } => {
            if !force {
                let msg = if scope.to_lowercase() == "all" || scope.to_lowercase() == "global" {
                    "(!) This will delete all history, registry, and statistics. Continue? (y/N): "
                } else {
                    "(!) This will delete the local history for the current directory. Continue? (y/N): "
                };
                print!("{}", msg);
                let mut input = String::new();
                std::io::stdout().flush()?;
                std::io::stdin().read_line(&mut input)?;
                if !input.trim().to_lowercase().starts_with('y') {
                    println!("Aborted.");
                    return Ok(());
                }
            }

            let scope_lower = scope.to_lowercase();
            if scope_lower == "all" || scope_lower == "global" {
                println!("Clearing global Termim data...");
                let home = termim_home_dir();

                let targets = vec![
                    (home.join(PROJECTS_DIR), true), // true if directory
                    (home.join("registry.txt"), false),
                    (home.join("global_stats.txt"), false),
                    (home.join("termim.log"), false),
                ];

                for (path, is_dir) in targets {
                    if path.exists() {
                        let result = if is_dir {
                            std::fs::remove_dir_all(&path)
                        } else {
                            std::fs::remove_file(&path)
                        };

                        match result {
                            Ok(_) => println!("  OK: Removed {}", path.display()),
                            Err(e) => {
                                eprintln!("  Error: Failed to remove {}: {}", path.display(), e)
                            }
                        }
                    }
                }
                println!("\n[DONE] Global Termim data cleared successfully.");
            } else if scope_lower == "this" || scope_lower == "local" {
                println!("Clearing local Termim data...");
                let projects_dir = termim_home_dir().join(PROJECTS_DIR);

                let hash = hash_project_path(&current_dir);
                let hist_file = projects_dir.join(format!("{}.txt", hash));
                let trans_file = projects_dir.join(format!("{}_transitions.txt", hash));

                for path in &[hist_file, trans_file] {
                    if path.exists() {
                        match std::fs::remove_file(path) {
                            Ok(_) => println!("  OK: Removed {}", path.display()),
                            Err(e) => {
                                eprintln!("  Error: Failed to remove {}: {}", path.display(), e)
                            }
                        }
                    }
                }
                println!("\n[DONE] Local Termim data cleared successfully.");
            } else {
                eprintln!("Error: Invalid scope '{}'. Use 'this' or 'all'.", scope);
            }
        }

        Commands::Uninstall { force } => {
            if !force {
                print!("(!) WARNING: This will PERMANENTLY delete all history and remove Termim from your system. Continue? (y/N): ");
                let mut input = String::new();
                std::io::stdout().flush()?;
                std::io::stdin().read_line(&mut input)?;
                if !input.trim().to_lowercase().starts_with('y') {
                    println!("Aborted.");
                    return Ok(());
                }
            }

            println!("Uninstalling Termim...");
            let home = termim_home_dir();

            // 1. Delete data and scripts
            if home.exists() {
                println!("  OK: Removing data directory at {}", home.display());
                let _ = std::fs::remove_dir_all(&home);
            }

            // 2. Remove from PATH (Windows Specific)
            #[cfg(windows)]
            {
                use winreg::enums::*;
                use winreg::RegKey;
                let hkcu = RegKey::predef(HKEY_CURRENT_USER);
                if let Ok(env) = hkcu.open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE) {
                    if let Ok(current_path) = env.get_value::<String, _>("Path") {
                        let bin_str = home.join("bin").to_string_lossy().to_string();
                        let filtered_paths: Vec<_> = current_path
                            .split(';')
                            .filter(|p| !p.contains(&bin_str))
                            .collect();
                        let _ = env.set_value("Path", &filtered_paths.join(";"));
                        println!("  OK: Removed from User PATH");
                    }
                }
                // 2.5. Automatically remove integration from PowerShell $PROFILE
                let mut profile_paths = Vec::new();

                // Query Windows PowerShell profile paths dynamically
                if let Ok(output) = std::process::Command::new("powershell")
                    .args(["-NoProfile", "-Command", "echo $($PROFILE.AllUsersAllHosts); echo $($PROFILE.AllUsersCurrentHost); echo $($PROFILE.CurrentUserAllHosts); echo $($PROFILE.CurrentUserCurrentHost)"])
                    .output()
                {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    for line in stdout.lines() {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            profile_paths.push(std::path::PathBuf::from(trimmed));
                        }
                    }
                }

                // Also query PowerShell Core profile paths dynamically if it exists
                if let Ok(output) = std::process::Command::new("pwsh")
                    .args(["-NoProfile", "-Command", "echo $($PROFILE.AllUsersAllHosts); echo $($PROFILE.AllUsersCurrentHost); echo $($PROFILE.CurrentUserAllHosts); echo $($PROFILE.CurrentUserCurrentHost)"])
                    .output()
                {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    for line in stdout.lines() {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            profile_paths.push(std::path::PathBuf::from(trimmed));
                        }
                    }
                }

                profile_paths.sort_unstable();
                profile_paths.dedup();

                for p in profile_paths {
                    if p.exists() {
                        if let Ok(content) = std::fs::read_to_string(&p) {
                            let mut new_content = String::new();
                            let mut in_block = false;
                            for line in content.lines() {
                                if line.contains("# >>> termim initialize >>>") {
                                    in_block = true;
                                    continue;
                                }
                                if line.contains("# <<< termim initialize <<<") {
                                    in_block = false;
                                    continue;
                                }
                                if !in_block && !line.contains(".termim\\shell") {
                                    new_content.push_str(line);
                                    new_content.push('\n');
                                }
                            }
                            let _ = std::fs::write(&p, new_content.trim());
                        }
                    }
                }
            }

            // 2.7. Automatically remove integration from Bash, Zsh, and Fish profile files
            let home_dir = termim_home_dir();
            let rc_files = vec![
                home_dir.join(".bashrc"),
                home_dir.join(".zshrc"),
                home_dir.join(".config").join("fish").join("config.fish"),
            ];
            for rc_file in rc_files {
                if rc_file.exists() {
                    if let Ok(content) = std::fs::read_to_string(&rc_file) {
                        let mut new_content = String::new();
                        let mut in_block = false;
                        for line in content.lines() {
                            if line.contains("# >>> termim initialize >>>") {
                                in_block = true;
                                continue;
                            }
                            if line.contains("# <<< termim initialize <<<") {
                                in_block = false;
                                continue;
                            }
                            if !in_block && !line.contains(".termim/shell") {
                                new_content.push_str(line);
                                new_content.push('\n');
                            }
                        }
                        let _ = std::fs::write(&rc_file, new_content.trim());
                    }
                }
            }

            // 3. Self-Deletion logic
            let exe_path = std::env::current_exe()?;

            println!("\n[CLEANUP] Please manually verify or remove the Termim integration line from your shell profile if still present:");
            println!("  - PowerShell : Open your $PROFILE in a text editor and remove the line containing '.termim\\shell\\powershell.ps1'");
            println!(
                "  - Bash/Zsh/Fish : edit ~/.bashrc, ~/.zshrc, or ~/.config/fish/config.fish\n"
            );

            println!("Termim has been uninstalled. Goodbye!");

            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                // On Windows, the binary is locked. We use a separate process to delete it after we exit.
                let cmd = format!(
                    "timeout /t 1 /nobreak > NUL & del /f /q \"{}\"",
                    exe_path.display()
                );
                std::process::Command::new("cmd")
                    .raw_arg(format!("/C {}", cmd))
                    .spawn()?;
            }
            #[cfg(not(windows))]
            {
                let _ = std::fs::remove_file(exe_path);
            }

            std::process::exit(0);
        }
    }
    Ok(())
}

pub fn show_banner(root: &std::path::Path, accessible_flag: bool) {
    let accessible = is_accessible_mode(accessible_flag);
    let profile = analyze_project(root);
    let eco_str = if profile.ecosystems.is_empty() {
        "Generic Project".to_string()
    } else {
        profile
            .ecosystems
            .iter()
            .map(|(e, conf)| format!("{:?} ({:.0}% conf)", e, conf * 100.0))
            .collect::<Vec<_>>()
            .join(", ")
    };

    if accessible {
        println!("Termim v1.2.7 - Accessible & Context-Aware Terminal History");
        println!("GitHub: https://github.com/akhtarx/termim");
        println!();
        println!("Current Context:");
        println!("  Project   : {}", root.display());
        println!("  Ecosystems: {}", eco_str);
        println!();
        println!("Quick Commands:");
        println!("  termim init      : Register a directory for zero-pollution history");
        println!("  termim query     : Show ranked history for this directory");
        println!("  termim suggest   : Show intelligent command suggestions");
        println!("  termim explain   : Plain-language safety & purpose check for a command");
        println!("  termim stats     : Usage stats (add 'all' for global stats)");
        println!("  termim doctor    : Health check & diagnostics");
        println!("  termim clear     : Reset local data (add 'all' to clear everything)");
        println!("  termim update    : Check for latest version");
        println!("  termim uninstall : Completely remove Termim from your system");
        return;
    }

    let stars_str = if let Some(stars) = fetch_star_count_cached() {
        format!("★ {} Stars | ", stars)
    } else {
        String::new()
    };

    println!(
        r#"
  _______                  _
 |__   __|                (_)
    | | ___ _ __ _ __ ___  _ _ __ ___
    | |/ _ \ '__| '_ ` _ \| | '_ ` _ \
    | |  __/ |  | | | | | | | | | | | |
    |_|\___|_|  |_| |_| |_|_|_| |_| |_|

  Project-aware terminal history + intelligence v1.2.7
  ----------------------------------------------------
  GitHub: https://github.com/akhtarx/termim
  {}If you find Termim useful, please star the repo!

  Current Context:
  • Project: {}
  • Ecosystems: {}

  Quick Commands:
  • termim init    : Register a directory for zero-pollution history
  • termim query   : Show ranked history for this directory
  • termim suggest : Show intelligent command suggestions
  • termim explain : Plain-language safety & purpose check for a command
  • termim stats   : Usage stats (add 'all' for global stats)
  • termim doctor  : Health check & diagnostics
  • termim clear   : Reset local data (add 'all' to clear everything)
  • termim update  : Check for latest version
  • termim uninstall : COMPLETELY remove Termim from your system
"#,
        stars_str,
        root.display(),
        eco_str
    );
}
