//! Which built-in rules are on before anybody configures anything.

#![forbid(unsafe_code)]

use cmdgate_core::{DenyRule, Origin, Policy, RULES, Regex, Subject, Tier};
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Preset {
    /// Only what cannot be turned off.
    Floor,
    #[default]
    Default,
    /// Also what is hard to take back outside of this computer.
    Strict,
}

const NAMES: [(&str, Preset); 3] = [
    ("floor", Preset::Floor),
    ("default", Preset::Default),
    ("strict", Preset::Strict),
];

impl Preset {
    pub(crate) fn name(self) -> &'static str {
        let found = NAMES.iter().find(|(_, preset)| *preset == self);
        found.map_or("default", |(name, _)| name)
    }

    /// Turns rules on or off. `allow` names those that the user does not want.
    pub(crate) fn apply(self, policy: &mut Policy, allow: &[String]) {
        if self == Self::Floor {
            for rule in RULES.iter().filter(|rule| rule.tier == Tier::Default) {
                // Such a rule can be turned off, so there is no error to look at.
                let _ = policy.allow(rule.id);
            }
        }
        if self != Self::Strict {
            return;
        }
        for extra in STRICT
            .iter()
            .filter(|extra| !allow.iter().any(|id| id == extra.id))
        {
            // A test reads all of these patterns.
            if let Ok(pattern) = Regex::new(extra.pattern) {
                policy.deny(DenyRule {
                    id: extra.id.to_owned(),
                    pattern,
                    subject: Subject::Command,
                    reason: extra.reason.to_owned(),
                    hint: extra.hint.to_owned(),
                    origin: Origin::BuiltIn,
                });
            }
        }
    }
}

impl FromStr for Preset {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        let found = NAMES.iter().find(|(known, _)| *known == name);
        let known = "it is one of floor, default, strict";
        found
            .map(|(_, preset)| *preset)
            .ok_or_else(|| known.to_owned())
    }
}

/// A rule of the strict preset. Like the default ones, each can be turned off with `allow`.
pub(crate) struct Extra {
    pub(crate) id: &'static str,
    pattern: &'static str,
    pub(crate) reason: &'static str,
    hint: &'static str,
}

const ASK: &str = "Show the person the command, so that they can run it.";

pub(crate) const STRICT: [Extra; 9] = [
    Extra {
        id: "force-push-any",
        pattern: r"^git\b.* push\b.* (-\w*f\w*|--force(-with-lease)?(=\S*)?|\+\S+)( |$)",
        reason: "It overwrites a remote branch, even if it is not a protected one",
        hint: "Push new commits on top, or ask the person.",
    },
    Extra {
        id: "skip-hooks",
        pattern: r"^git\b.* (commit|push|merge|rebase)\b.* --no-verify( |$)",
        reason: "It skips the checks of the repository",
        hint: "Fix what the hook complains about.",
    },
    Extra {
        id: "publish",
        pattern: r"^((npm|pnpm|yarn|bun|cargo|poetry|uv|flit) publish|twine upload|gem push|(docker|podman) (image )?push)\b(?!.* --dry-run)",
        reason: "It publishes a package for everyone",
        hint: "Use --dry-run, and let a person or the CI publish.",
    },
    Extra {
        id: "github-delete",
        pattern: r"^gh (repo|release|secret|variable|workflow|ssh-key) (delete|archive|disable|remove)\b",
        reason: "It deletes something on GitHub",
        hint: ASK,
    },
    Extra {
        id: "infrastructure-destroy",
        pattern: r"^(terraform|tofu|terragrunt|pulumi|cdk)\b.* (destroy|-destroy|down)\b|^(terraform|tofu|terragrunt)\b.* apply\b.* -auto-approve\b",
        reason: "It changes or deletes running infrastructure",
        hint: "Show the person the plan instead: terraform plan",
    },
    Extra {
        id: "kubernetes-delete",
        pattern: r"^(kubectl|oc)\b.* (delete|drain)\b(?!.* --dry-run)|^helm\b.* (uninstall|delete)\b",
        reason: "It deletes resources in a cluster",
        hint: "Show what would go: kubectl delete --dry-run=client",
    },
    Extra {
        id: "cloud-delete",
        pattern: r"^aws\b.* (s3 rb\b|s3 rm\b.* --recursive|(delete|terminate)-\S+)|^(gcloud|az|doctl|flyctl|fly|heroku)\b.* (delete|destroy|apps:destroy)\b",
        reason: "It deletes something in the cloud",
        hint: ASK,
    },
    Extra {
        id: "docker-prune",
        pattern: r"^(docker|podman)\b.* (prune\b|volume rm\b|compose\b.* down\b.* (-v|--volumes)\b)",
        reason: "It deletes volumes or images, maybe with data in them",
        hint: "Remove single containers by name.",
    },
    Extra {
        id: "database-reset",
        pattern: r"\b(prisma migrate reset|db:(drop|reset|migrate:reset)|supabase db reset|migrate:fresh)\b",
        reason: "It deletes the whole development database",
        hint: "Write a migration that goes forward.",
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use cmdgate_core::Action;

    #[test]
    fn strict_rules_block_what_they_say() {
        let mut policy = Policy::new(None);
        Preset::Strict.apply(&mut policy, &["publish".to_owned()]);
        assert_eq!(policy.deny_rules().len(), STRICT.len() - 1);
        Preset::Strict.apply(&mut policy, &[]);
        let rule = |line: &str| {
            let block = policy.check(Action::Shell(line), None).block;
            block.map(|block| block.rule)
        };
        for (id, line) in [
            ("force-push-any", "git push -f origin topic"),
            ("force-push-any", "git push origin topic --force-with-lease"),
            ("force-push-any", "git push origin +topic"),
            ("skip-hooks", "git commit -m x --no-verify"),
            ("publish", "cd x && npm publish --access public"),
            ("publish", "docker push x/y"),
            ("github-delete", "gh repo delete x/y --yes"),
            ("infrastructure-destroy", "terraform -chdir=x destroy"),
            ("infrastructure-destroy", "terraform apply -auto-approve"),
            ("kubernetes-delete", "kubectl -n x delete pod y"),
            ("cloud-delete", "aws s3 rm s3://x --recursive"),
            (
                "cloud-delete",
                "aws ec2 terminate-instances --instance-ids x",
            ),
            ("docker-prune", "docker system prune -af"),
            ("docker-prune", "docker compose down -v"),
            ("database-reset", "npx prisma migrate reset --force"),
            ("database-reset", "bin/rails db:drop"),
        ] {
            assert_eq!(rule(line).as_deref(), Some(id), "{line}");
        }
        for line in [
            "git push origin topic-f",
            "git commit -m 'about --force'",
            "npm publish --dry-run",
            "cargo publish --dry-run -p x",
            "terraform plan",
            "kubectl get pods",
            "kubectl delete pod x --dry-run=client",
            "aws s3 ls",
            "docker compose down",
            "docker ps",
        ] {
            assert_eq!(rule(line), None, "{line}");
        }
    }

    #[test]
    fn the_floor_stays() {
        let mut policy = Policy::new(None);
        Preset::Floor.apply(&mut policy, &[]);
        assert!(policy.check(Action::Shell("sudo ls"), None).is_allowed());
        assert!(
            !policy
                .check(Action::Shell("sudo rm -rf /"), None)
                .is_allowed()
        );
    }
}
