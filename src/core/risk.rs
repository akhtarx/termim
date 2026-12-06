#[derive(Debug, PartialEq, Eq)]
pub enum RiskLevel {
    Safe,
    Caution,
    Dangerous,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CommandExplanation {
    pub level: RiskLevel,
    pub summary: &'static str,
    pub guidance: &'static str,
}

impl RiskLevel {
    /// Returns a screen-reader-friendly uppercase label for the risk level.
    pub fn label(&self) -> &'static str {
        match self {
            RiskLevel::Safe => "SAFE",
            RiskLevel::Caution => "CAUTION",
            RiskLevel::Dangerous => "DANGEROUS",
        }
    }
}

/// Evaluates a command string and returns plain-language safety guidance
/// for learners, beginners, and assistive-technology users.
pub fn explain_command(command: &str) -> CommandExplanation {
    let cmd = command.trim();
    let lower = cmd.to_lowercase();
    let level = assess_risk(cmd);

    if level == RiskLevel::Dangerous {
        if lower.contains("rm -rf")
            || lower.contains("rm -r -f")
            || lower.contains("rm -f -r")
            || lower.contains("sudo rm ")
        {
            return CommandExplanation {
                level,
                summary: "Permanently deletes files and folders without moving them to the Trash.",
                guidance: "Double-check the target path first with 'ls' before running recursive deletion.",
            };
        }
        if lower.contains("git reset --hard") || lower.contains("git clean -f") {
            return CommandExplanation {
                level,
                summary: "Discards uncommitted local code changes or untracked files permanently.",
                guidance:
                    "Run 'git status' or 'git stash' first if you might need your changes later.",
            };
        }
        if lower.contains("drop database")
            || lower.contains("drop table")
            || lower.contains("migrate:fresh")
            || lower.contains("db:reset")
            || lower.contains("db:drop")
        {
            return CommandExplanation {
                level,
                summary: "Destroys database tables or entire databases along with stored records.",
                guidance:
                    "Verify you are connected to a local/test database and have a recent backup.",
            };
        }
        return CommandExplanation {
            level,
            summary: "Performs an irreversible destructive infrastructure or resource deletion.",
            guidance: "Preview changes with a dry-run or plan command before confirming.",
        };
    }

    if level == RiskLevel::Caution {
        if lower.starts_with("git push") {
            return CommandExplanation {
                level,
                summary: "Uploads local commits to a shared remote repository.",
                guidance:
                    "Avoid '--force' on shared branches; check 'git status' and branch name first.",
            };
        }
        if lower.starts_with("npm publish")
            || lower.starts_with("cargo publish")
            || lower.starts_with("gem push")
        {
            return CommandExplanation {
                level,
                summary: "Publishes a package publicly to a package registry.",
                guidance:
                    "Verify version number and ensure no secrets are included before publishing.",
            };
        }
        return CommandExplanation {
            level,
            summary: "Modifies running containers or shared network state.",
            guidance: "Confirm you are targeting the intended environment before proceeding.",
        };
    }

    if lower.starts_with("git status") {
        return CommandExplanation {
            level,
            summary: "Read-only check showing modified, staged, and untracked files in Git.",
            guidance: "Safe to run anytime; makes no changes to your files.",
        };
    }
    if lower.starts_with("ls") || lower.starts_with("dir") || lower.starts_with("pwd") {
        return CommandExplanation {
            level,
            summary: "Lists files or displays your current working directory.",
            guidance: "Read-only inspection command; completely safe.",
        };
    }

    CommandExplanation {
        level,
        summary: "Standard local command with no detected destructive patterns.",
        guidance: "Review arguments if unsure; Termim keeps history isolated to this directory.",
    }
}

/// Evaluates a command string for destructive or dangerous patterns.
pub fn assess_risk(command: &str) -> RiskLevel {
    let cmd = command.trim();

    let lower_cmd = cmd.to_lowercase();
    let has = |s: &str| lower_cmd.contains(s);

    // 1. Dangerous Commands (Destructive, unrecoverable, or massive mutation)
    if has("rm -rf") || has("rm -r -f") || has("rm -f -r") || has("sudo rm ") {
        return RiskLevel::Dangerous;
    }
    if has("terraform destroy") || has("terraform apply -auto-approve") {
        return RiskLevel::Dangerous;
    }
    if has("kubectl delete") || has("helm uninstall") {
        return RiskLevel::Dangerous;
    }
    if has("git reset --hard") || has("git clean -fd") || has("git clean -f") {
        return RiskLevel::Dangerous;
    }
    if has("drop database") || has("drop table") {
        return RiskLevel::Dangerous;
    }
    if has("migrate:fresh") || has("db:reset") || has("db:drop") {
        return RiskLevel::Dangerous;
    }

    // 2. Caution Commands (Network mutation, production impacting, or credentials)
    if cmd.starts_with("git push") || cmd.starts_with("git push -f") {
        return RiskLevel::Caution;
    }
    if cmd.starts_with("npm publish")
        || cmd.starts_with("cargo publish")
        || cmd.starts_with("gem push")
    {
        return RiskLevel::Caution;
    }
    if cmd.starts_with("docker-compose down") || cmd.starts_with("docker compose down") {
        return RiskLevel::Caution;
    }

    // 3. Safe Commands (Read-only, local development, pure functions)
    RiskLevel::Safe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_risk_assessment() {
        assert_eq!(assess_risk("ls -la"), RiskLevel::Safe);
        assert_eq!(assess_risk("git status"), RiskLevel::Safe);
        assert_eq!(assess_risk("cargo check"), RiskLevel::Safe);

        assert_eq!(assess_risk("git push origin main"), RiskLevel::Caution);
        assert_eq!(assess_risk("npm publish"), RiskLevel::Caution);

        assert_eq!(assess_risk("rm -rf node_modules"), RiskLevel::Dangerous);
        assert_eq!(assess_risk("sudo rm -rf /"), RiskLevel::Dangerous);
        assert_eq!(assess_risk("rm -r -f foo"), RiskLevel::Dangerous);
        assert_eq!(
            assess_risk("terraform destroy -auto-approve"),
            RiskLevel::Dangerous
        );
        assert_eq!(assess_risk("DROP DATABASE prod;"), RiskLevel::Dangerous);
        assert_eq!(assess_risk("git reset --hard HEAD~1"), RiskLevel::Dangerous);
    }

    #[test]
    fn test_explain_command_guidance() {
        let safe_exp = explain_command("git status");
        assert_eq!(safe_exp.level, RiskLevel::Safe);
        assert_eq!(safe_exp.level.label(), "SAFE");
        assert!(safe_exp.summary.contains("Read-only"));

        let caution_exp = explain_command("git push origin main");
        assert_eq!(caution_exp.level, RiskLevel::Caution);
        assert_eq!(caution_exp.level.label(), "CAUTION");

        let danger_exp = explain_command("rm -rf ./build");
        assert_eq!(danger_exp.level, RiskLevel::Dangerous);
        assert_eq!(danger_exp.level.label(), "DANGEROUS");
        assert!(danger_exp.guidance.contains("ls"));
    }
}
