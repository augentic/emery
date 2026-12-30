//! Finds credentials in what Emery would commit or save.
//!
//! - A pending working-copy change is flagged by a known credential filename
//!   (such as a private key, `.env`, or `.npmrc`), or by a private key block
//!   or token prefix in its contents or symlink target.
//! - Any other text, such as a change request before a store keeps it, is
//!   flagged by its contents alone.

use omnia_sdk::Error;
use omnia_sdk::vcs::{Change, ChangeKind};

use crate::files;

// A kind of credential the gate finds; it displays as the phrase a finding
// names it by, never the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display)]
pub enum Credential {
    #[strum(to_string = "a file that carries a credential by name")]
    NamedFile,
    #[strum(to_string = "a PEM private key block")]
    PemPrivateKey,
    #[strum(to_string = "an AWS access key id")]
    AwsAccessKey,
    #[strum(to_string = "a GitHub token")]
    GithubToken,
    #[strum(to_string = "an npm token")]
    NpmToken,
    #[strum(to_string = "an npm `_authToken` line")]
    NpmAuthToken,
    #[strum(to_string = "a Slack token")]
    SlackToken,
    #[strum(to_string = "a Stripe live key")]
    StripeLiveKey,
    #[strum(to_string = "a Google API key")]
    GoogleApiKey,
    #[strum(to_string = "a GitLab token")]
    GitlabToken,
}

// Names every change under `at` that carries a credential, `<path>: <credential>`,
// reading only the paths the name rule passes.
pub fn findings(at: &str, changes: &[Change]) -> Result<Vec<String>, Error> {
    let mut findings = Vec::new();
    for change in changes {
        if change.kind == ChangeKind::Deleted {
            continue;
        }
        let credential = match named(&change.path) {
            Some(credential) => Some(credential),
            None => carried(&files::read(at, &change.path)?),
        };
        if let Some(credential) = credential {
            findings.push(format!("{}: {credential}", change.path));
        }
    }
    Ok(findings)
}

// The credential the file at `path` holding `bytes` carries, by its name
// or its content; `None` when it carries none.
pub fn carried_by(path: &str, bytes: &[u8]) -> Option<Credential> {
    named(path).or_else(|| carried(bytes))
}

// The gate's refusal: what `wrote` left changed carries the credentials
// listed, and none of it is committed.
pub fn refusal(wrote: &str, leaks: &[String]) -> Error {
    let listed: Vec<String> = leaks.iter().map(|leak| format!("- {leak}")).collect();
    Error::bad_request(
        "secret-detected",
        format!(
            "what {wrote} wrote carries a credential, so none of it is committed:\n{}",
            listed.join("\n")
        ),
    )
}

// Files that carry a credential by name, matched on the final path segment.
const CARRIERS: [&str; 10] = [
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    ".npmrc",
    ".netrc",
    ".git-credentials",
    ".pgpass",
    ".pypirc",
    ".env",
];

fn named(path: &str) -> Option<Credential> {
    let mut segments = path.rsplit('/');
    let name = segments.next()?;
    if CARRIERS.contains(&name) || (name == "credentials" && segments.next() == Some(".aws")) {
        return Some(Credential::NamedFile);
    }
    None
}

// The credential `bytes` carry by their content alone; `None` when they
// carry none.
pub fn carried(bytes: &[u8]) -> Option<Credential> {
    if pem_private_key(bytes) {
        return Some(Credential::PemPrivateKey);
    }
    SHAPES
        .iter()
        .chain([&AUTH_TOKEN])
        .find(|shape| shape.matches(bytes))
        .map(|shape| shape.credential)
}

const PEM_HEAD: &[u8] = b"-----BEGIN ";
const PEM_DASHES: &[u8] = b"-----";
const PEM_PRIVATE: &[u8] = b"PRIVATE KEY";

// A `-----BEGIN <label>-----` header whose label ends in `PRIVATE KEY`,
// wherever on its line it stands: a key pasted into a string literal keeps
// the header and the escaped newline after it on one line.
fn pem_private_key(bytes: &[u8]) -> bool {
    after(bytes, PEM_HEAD).any(|rest| {
        rest.windows(PEM_DASHES.len()).position(|window| window == PEM_DASHES).is_some_and(|end| {
            let label = &rest[..end];
            label.ends_with(PEM_PRIVATE) && !label.contains(&b'\n')
        })
    })
}

const SHAPES: [Shape; 17] = [
    Shape {
        prefix: b"AKIA",
        run: Run::Upper,
        least: 16,
        credential: Credential::AwsAccessKey,
    },
    Shape {
        prefix: b"ghp_",
        run: Run::Alnum,
        least: 36,
        credential: Credential::GithubToken,
    },
    Shape {
        prefix: b"gho_",
        run: Run::Alnum,
        least: 36,
        credential: Credential::GithubToken,
    },
    Shape {
        prefix: b"ghu_",
        run: Run::Alnum,
        least: 36,
        credential: Credential::GithubToken,
    },
    Shape {
        prefix: b"ghs_",
        run: Run::Alnum,
        least: 36,
        credential: Credential::GithubToken,
    },
    Shape {
        prefix: b"ghr_",
        run: Run::Alnum,
        least: 36,
        credential: Credential::GithubToken,
    },
    Shape {
        prefix: b"github_pat_",
        run: Run::Token,
        least: 22,
        credential: Credential::GithubToken,
    },
    Shape {
        prefix: b"npm_",
        run: Run::Alnum,
        least: 36,
        credential: Credential::NpmToken,
    },
    Shape {
        prefix: b"xoxa-",
        run: Run::Token,
        least: 10,
        credential: Credential::SlackToken,
    },
    Shape {
        prefix: b"xoxb-",
        run: Run::Token,
        least: 10,
        credential: Credential::SlackToken,
    },
    Shape {
        prefix: b"xoxp-",
        run: Run::Token,
        least: 10,
        credential: Credential::SlackToken,
    },
    Shape {
        prefix: b"xoxr-",
        run: Run::Token,
        least: 10,
        credential: Credential::SlackToken,
    },
    Shape {
        prefix: b"xoxs-",
        run: Run::Token,
        least: 10,
        credential: Credential::SlackToken,
    },
    Shape {
        prefix: b"sk_live_",
        run: Run::Alnum,
        least: 24,
        credential: Credential::StripeLiveKey,
    },
    Shape {
        prefix: b"rk_live_",
        run: Run::Alnum,
        least: 24,
        credential: Credential::StripeLiveKey,
    },
    Shape {
        prefix: b"AIza",
        run: Run::Token,
        least: 35,
        credential: Credential::GoogleApiKey,
    },
    Shape {
        prefix: b"glpat-",
        run: Run::Token,
        least: 20,
        credential: Credential::GitlabToken,
    },
];

// The `.npmrc` line that carries a registry token, in any file: the run
// excludes `$`, so `_authToken=${NPM_TOKEN}` carries nothing.
const AUTH_TOKEN: Shape = Shape {
    prefix: b"_authToken=",
    run: Run::Token,
    least: 20,
    credential: Credential::NpmAuthToken,
};

// One credential shape: a fixed prefix, then at least `least` bytes of `run`.
struct Shape {
    prefix: &'static [u8],
    run: Run,
    least: usize,
    credential: Credential,
}

impl Shape {
    fn matches(&self, bytes: &[u8]) -> bool {
        after(bytes, self.prefix).any(|rest| {
            rest.iter().take_while(|&&byte| self.run.admits(byte)).count() >= self.least
        })
    }
}

// The bytes a token's run may hold after its prefix.
#[derive(Clone, Copy)]
enum Run {
    // `[A-Z0-9]`
    Upper,
    // `[A-Za-z0-9]`
    Alnum,
    // `[A-Za-z0-9_-]`
    Token,
}

impl Run {
    const fn admits(self, byte: u8) -> bool {
        match self {
            Self::Upper => byte.is_ascii_uppercase() || byte.is_ascii_digit(),
            Self::Alnum => byte.is_ascii_alphanumeric(),
            Self::Token => byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-',
        }
    }
}

fn after<'a>(bytes: &'a [u8], prefix: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
    (0..bytes.len()).filter_map(move |start| bytes[start..].strip_prefix(prefix))
}
