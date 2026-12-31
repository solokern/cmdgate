//! What the built-in rules block, and what they leave alone.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::print_stderr,
    clippy::too_many_lines,
    reason = "a test may stop at the first surprise"
)]

mod access;
mod destructive;

use cmdgate_core::{Action, Policy};

fn verdict(line: &str) -> Option<String> {
    let policy = Policy::new(Some("/home/dev"));
    let verdict = policy.check(Action::Shell(line), Some("/work/app"));
    assert!(verdict.undecided.is_empty(), "{line}");
    verdict.block.map(|block| block.rule)
}

/// Every line is blocked, and by this rule.
fn blocks(rule: &str, lines: &[&str]) {
    let wrong: Vec<_> = lines
        .iter()
        .map(|line| (line, verdict(line)))
        .filter(|(_, found)| found.as_deref() != Some(rule))
        .collect();
    assert!(wrong.is_empty(), "not blocked by {rule}: {wrong:#?}");
}

fn allows(lines: &[&str]) {
    let wrong: Vec<_> = lines
        .iter()
        .filter_map(|line| Some((line, verdict(line)?)))
        .collect();
    assert!(wrong.is_empty(), "blocked: {wrong:#?}");
}

#[test]
fn unreadable_commands() {
    let deep = "echo $(".repeat(50) + "rm" + &")".repeat(50);
    blocks("too-complex", &[&deep]);
}

#[test]
fn ordinary_work_is_never_in_the_way() {
    allows(&[
        "",
        "ls -la",
        "cargo test --workspace -- --nocapture 2>&1 | tail -n 50",
        "npm ci && npm run build && npm test",
        "pnpm exec vitest run src/a.test.ts",
        "git add -A && git commit -m \"$(cat <<'EOF'\nfeat: x\n\nbody with $(stuff) and rm -rf /\nEOF\n)\"",
        "for f in src/*.rs; do wc -l \"$f\"; done",
        "gh pr create --title 'x' --body 'y'",
        "python3 -m venv .venv && . .venv/bin/activate && pip install -r requirements.txt",
        "docker compose up -d db && sleep 1",
        "kubectl get pods -n x -o json | jq '.items[].metadata.name'",
        "awk -F, '{ sum += $2 } END { print sum }' data.csv",
        "sed -i.bak 's/a/b/g' src/main.rs && rm src/main.rs.bak",
        "tar czf out.tgz src && scp out.tgz host:/tmp",
        "xcodebuild -scheme App -destination 'platform=iOS Simulator,name=iPhone 16' test",
        "terraform plan",
        "curl -s localhost:3000/health",
        "kill %1; wait",
        "make -j8 all",
        "ffmpeg -i in.mov -vf scale=1280:-2 out.mp4",
        "rg --files -g '*.ts' | head",
        "node -e 'for (const [k, v] of Object.entries({a: 1})) console.log(k, v)'",
    ]);
}
