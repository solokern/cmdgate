//! Which options take a value that is used and not shown: `--env-file .env`, `--cacert ca.pem`.
//!
//! Each is listed for the programs that know it. In any other program the same word could be a
//! switch or mean nothing, and then the file after it is one that the program reads.

#![forbid(unsafe_code)]

use super::Step;

type Row = (&'static [&'static str], &'static [&'static str]);

/// Programs, and those of their options that always take a value. One that ends in `=` only has a
/// value if that is part of the same word.
const USED: [Row; 34] = [
    (
        &[
            "act",
            "bun",
            "docker",
            "docker-compose",
            "flask",
            "nerdctl",
            "node",
            "nodejs",
            "nodemon",
            "npm",
            "pnpm",
            "podman",
            "podman-compose",
            "python",
            "supabase",
            "ts-node",
            "tsx",
            "uv",
            "uvicorn",
            "wrangler",
            "yarn",
        ],
        &["--env-file"],
    ),
    // `deno run --env-file main.ts` reads `.env` and runs `main.ts`.
    (&["deno"], &["--env-file="]),
    (&["node", "nodejs"], &["--env-file-if-exists"]),
    (&["dotenv", "dotenv-cli"], &["-e"]),
    (&["env-cmd"], &["-f", "--file"]),
    (&["foreman", "heroku", "honcho"], &["-e", "--env"]),
    (
        &["docker", "nerdctl", "podman"],
        &["--secret", "--tlscacert", "--tlscert", "--tlskey"],
    ),
    (&["act"], &["--secret-file", "--var-file"]),
    (
        &[
            "curl",
            "etcdctl",
            "http",
            "https",
            "openvpn",
            "redis-cli",
            "xh",
        ],
        &["--cacert", "--cert", "--cert-key", "--key"],
    ),
    (
        &["curl"],
        &[
            "-E",
            "-o",
            "--capath",
            "--crlfile",
            "--netrc-file",
            "--output",
            "--proxy-cacert",
            "--proxy-cert",
            "--proxy-key",
            "--pubkey",
        ],
    ),
    (
        &["wget"],
        &[
            "-o",
            "--ca-certificate",
            "--certificate",
            "--output-file",
            "--private-key",
        ],
    ),
    (&["autossh", "scp", "sftp", "sshfs"], &["-F", "-i", "-o"]),
    (
        &["ansible", "ansible-playbook"],
        &[
            "-i",
            "--inventory",
            "--key-file",
            "--private-key",
            "--vault-password-file",
        ],
    ),
    (
        &["rsync"],
        &["--exclude", "--exclude-from", "--password-file"],
    ),
    (
        &["bsdtar", "gtar", "tar"],
        &["-X", "--exclude", "--exclude-from"],
    ),
    (
        &["diff", "egrep", "fgrep", "gdiff", "ggrep", "grep"],
        &["--exclude", "--exclude-from"],
    ),
    (&["egrep", "fgrep", "ggrep", "grep"], &["--exclude-dir"]),
    (&["rg"], &["--ignore-file"]),
    (&["ag", "nodemon"], &["--ignore"]),
    (
        &["aws", "borg", "rclone", "restic", "zip"],
        &["--ca-bundle", "--exclude"],
    ),
    (&["zip"], &["-x"]),
    (
        &["eksctl", "flux", "helm", "k9s", "kubectl", "oc", "stern"],
        &["--kubeconfig"],
    ),
    (
        &["helm", "kubectl", "oc"],
        &[
            "--ca-file",
            "--cert-file",
            "--certificate-authority",
            "--client-certificate",
            "--client-key",
            "--key-file",
        ],
    ),
    (
        &["cloudflared", "gcloud"],
        &["--cred-file", "--key-file", "--origincert"],
    ),
    (
        &["openssl"],
        &[
            "-CA",
            "-CAfile",
            "-CAkey",
            "-cert",
            "-certfile",
            "-inkey",
            "-key",
            "-keyout",
            "-out",
            "-signkey",
        ],
    ),
    (
        &["mariadb", "mysql", "mysqldump"],
        &["--ssl-ca", "--ssl-cert", "--ssl-key"],
    ),
    (
        &["gunicorn", "hypercorn", "jupyter", "uvicorn"],
        &["--certfile", "--keyfile", "--ssl-certfile", "--ssl-keyfile"],
    ),
    // What signs, encrypts or only writes.
    (&["age", "rage"], &["-i", "-o", "--identity", "--output"]),
    (&["gpg", "gpg2", "sops", "sort"], &["-o", "--output"]),
    (&["cosign", "notarytool"], &["--key"]),
    (&["apksigner"], &["--cert", "--key", "--ks"]),
    (
        &["jarsigner", "keytool"],
        &["-destkeystore", "-keystore", "-srckeystore"],
    ),
    (
        &["codesign", "productbuild", "productsign"],
        &["--keychain"],
    ),
    (&["op"], &["-o", "--out-file"]),
];

/// What an option does with its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Value {
    /// Nobody knows such an option, or it has no value. The next word stands for itself.
    None,
    /// The option is harmless and has its value in the same word.
    Inside,
    /// The option is harmless and its value is the next word.
    Next,
}

/// Judges one word that starts with a dash. `verb` is the subcommand of `git`.
pub(super) fn value(step: Step<'_>, verb: &str, word: &str) -> Value {
    // `python3.12`
    let program = step
        .program
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let (name, is_inside) = match word.split_once('=') {
        Some((name, _)) => (name, true),
        None => (word, false),
    };
    let is_known = if step.program == "git" {
        matches!(verb, "commit" | "merge" | "tag") && matches!(name, "-m" | "--message")
    } else if program == "python" && !step.command.code.is_empty() {
        // `python3 -c '...' --env-file .env` hands the file to code that can do anything with it.
        false
    } else {
        let rows = USED.iter();
        let of_program =
            rows.filter(|(names, _)| names.contains(&step.program) || names.contains(&program));
        let mut options = of_program.flat_map(|(_, options)| *options);
        options.any(|option| match option.strip_suffix('=') {
            Some(option) => is_inside && option == name,
            None => *option == name,
        })
    };
    match (is_known, is_inside) {
        (false, _) => Value::None,
        (true, true) => Value::Inside,
        (true, false) => Value::Next,
    }
}
