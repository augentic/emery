//! Scans pending working-copy changes before commit, and text bound for GitHub, for credentials.
//!
//! Flags known credential filenames (such as private keys, `.env`, and
//! `.npmrc`) and scans remaining file contents or symlink targets for private
//! key blocks and token prefixes. Text leaving for GitHub is held to the
//! content rule alone.

use omnia_sdk::Error;
use omnia_sdk::vcs::{Change, ChangeKind};

use crate::files;

// Names every change under `at` that carries a credential, `<path>: <what>`,
// reading only the paths the name rule passes.
pub fn findings(at: &str, changes: &[Change]) -> Result<Vec<String>, Error> {
    let mut findings = Vec::new();
    for change in changes {
        if change.kind == ChangeKind::Deleted {
            continue;
        }
        let what = match named(&change.path) {
            Some(what) => Some(what),
            None => carried(&files::read(at, &change.path)?),
        };
        if let Some(what) = what {
            findings.push(format!("{}: {what}", change.path));
        }
    }
    Ok(findings)
}

// What credential the file at `path` holding `bytes` carries, by its name
// or its content; `None` when it carries none.
pub fn carried_by(path: &str, bytes: &[u8]) -> Option<&'static str> {
    named(path).or_else(|| carried(bytes))
}

// The gate's refusal: what `wrote` left changed carries the credentials
// listed, and none of it is sealed.
pub fn refusal(wrote: &str, leaks: &[String]) -> Error {
    let listed: Vec<String> = leaks.iter().map(|leak| format!("- {leak}")).collect();
    Error::bad_request(
        "secret-detected",
        format!(
            "what {wrote} wrote carries a credential, so none of it is sealed:\n{}",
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

fn named(path: &str) -> Option<&'static str> {
    let mut segments = path.rsplit('/');
    let name = segments.next()?;
    if CARRIERS.contains(&name) || (name == "credentials" && segments.next() == Some(".aws")) {
        return Some("a file that carries a credential by name");
    }
    None
}

// What credential `bytes` carry by their content alone; `None` when they
// carry none.
pub fn carried(bytes: &[u8]) -> Option<&'static str> {
    if pem_private_key(bytes) {
        return Some("a PEM private key block");
    }
    SHAPES.iter().chain([&AUTH_TOKEN]).find(|shape| shape.matches(bytes)).map(|shape| shape.what)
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
        what: "an AWS access key id",
    },
    Shape {
        prefix: b"ghp_",
        run: Run::Alnum,
        least: 36,
        what: "a GitHub token",
    },
    Shape {
        prefix: b"gho_",
        run: Run::Alnum,
        least: 36,
        what: "a GitHub token",
    },
    Shape {
        prefix: b"ghu_",
        run: Run::Alnum,
        least: 36,
        what: "a GitHub token",
    },
    Shape {
        prefix: b"ghs_",
        run: Run::Alnum,
        least: 36,
        what: "a GitHub token",
    },
    Shape {
        prefix: b"ghr_",
        run: Run::Alnum,
        least: 36,
        what: "a GitHub token",
    },
    Shape {
        prefix: b"github_pat_",
        run: Run::Token,
        least: 22,
        what: "a GitHub token",
    },
    Shape {
        prefix: b"npm_",
        run: Run::Alnum,
        least: 36,
        what: "an npm token",
    },
    Shape {
        prefix: b"xoxa-",
        run: Run::Token,
        least: 10,
        what: "a Slack token",
    },
    Shape {
        prefix: b"xoxb-",
        run: Run::Token,
        least: 10,
        what: "a Slack token",
    },
    Shape {
        prefix: b"xoxp-",
        run: Run::Token,
        least: 10,
        what: "a Slack token",
    },
    Shape {
        prefix: b"xoxr-",
        run: Run::Token,
        least: 10,
        what: "a Slack token",
    },
    Shape {
        prefix: b"xoxs-",
        run: Run::Token,
        least: 10,
        what: "a Slack token",
    },
    Shape {
        prefix: b"sk_live_",
        run: Run::Alnum,
        least: 24,
        what: "a Stripe live key",
    },
    Shape {
        prefix: b"rk_live_",
        run: Run::Alnum,
        least: 24,
        what: "a Stripe live key",
    },
    Shape {
        prefix: b"AIza",
        run: Run::Token,
        least: 35,
        what: "a Google API key",
    },
    Shape {
        prefix: b"glpat-",
        run: Run::Token,
        least: 20,
        what: "a GitLab token",
    },
];

// The `.npmrc` line that carries a registry token, in any file: the run
// excludes `$`, so `_authToken=${NPM_TOKEN}` carries nothing.
const AUTH_TOKEN: Shape = Shape {
    prefix: b"_authToken=",
    run: Run::Token,
    least: 20,
    what: "an npm `_authToken` line",
};

// One credential shape: a fixed prefix, then at least `least` bytes of `run`.
struct Shape {
    prefix: &'static [u8],
    run: Run,
    least: usize,
    what: &'static str,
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
