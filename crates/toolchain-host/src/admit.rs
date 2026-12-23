//! What a call must hold before the sandbox is asked: a timeout in range, a
//! grant of a worker grant's shape whose egress the caller's grants cover,
//! and the one build or verification lend.
//!
//! These restate the checks a model completion makes of its worker grant,
//! which `omnia-wasi-model` keeps private.

use std::time::Duration;

use omnia::{Grants, Reach, ReachedMount};
use omnia_core::{host_pattern, plain_subpath};

use crate::runner::{Error, Grant};
use crate::{LEND, MAX_TIMEOUT_MS};

pub fn timeout(ms: u32) -> Result<Duration, Error> {
    if ms == 0 || ms > MAX_TIMEOUT_MS {
        return Err(Error::Invalid(format!(
            "timeout {ms} ms is out of range: at least 1, at most {MAX_TIMEOUT_MS}"
        )));
    }
    Ok(Duration::from_millis(u64::from(ms)))
}

// The sandbox grant `grant` states, once each entry keeps its shape and the
// caller's own grants cover each egress entry.
pub fn grant(grant: Grant, grants: &Grants) -> Result<omnia_sandbox::Grant, Error> {
    for entry in &grant.egress {
        host_pattern(entry)
            .map_err(|what| Error::Invalid(format!("grant egress `{entry}` {what}")))?;
        if !grants.covers_host(entry) {
            return Err(Error::Denied(format!(
                "grant egress `{entry}` reaches hosts the adapter's grants do not"
            )));
        }
    }
    for entry in &grant.read {
        read_root(entry)
            .map_err(|what| Error::Invalid(format!("grant read root `{entry}` {what}")))?;
    }
    for (name, _) in &grant.env {
        if !is_env_name(name) {
            return Err(Error::Invalid(format!(
                "grant env `{name}` is not an environment variable name"
            )));
        }
    }
    Ok(omnia_sandbox::Grant {
        egress: grant.egress,
        read: grant.read,
        env: grant.env,
    })
}

// The call's one lent preopen, which must be the build or verification lend.
pub fn lend(reach: &Reach) -> Result<&ReachedMount, Error> {
    let mut lent = reach.entries().iter().filter(|mount| mount.is_lent());
    match (lent.next(), lent.next()) {
        (Some(mount), None) if mount.name == LEND => Ok(mount),
        (Some(mount), None) => Err(Error::Denied(format!(
            "the call is lent `{}`, not a build or verification's `{LEND}`",
            mount.name
        ))),
        (None, _) => Err(Error::Denied("the call is lent no working copy".to_owned())),
        (Some(_), Some(_)) => {
            Err(Error::Denied("the call is lent more than one directory".to_owned()))
        }
    }
}

// `~/` then a plain subpath: anything looser names the home itself or,
// once joined, leaves it.
fn read_root(entry: &str) -> Result<(), &'static str> {
    let Some(rest) = entry.strip_prefix("~/") else {
        return Err("must be spelled `~/<path>`");
    };
    if rest.split('/').all(|segment| segment.is_empty() || segment == ".") {
        return Err("names the home itself");
    }
    if rest.split('/').any(|segment| segment == "..") {
        return Err("holds `..`");
    }
    if !plain_subpath(rest) {
        return Err("is not a plain `/`-separated path");
    }
    Ok(())
}

fn is_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egress(hosts: &[&str]) -> Grant {
        Grant {
            egress: hosts.iter().map(|&host| host.to_owned()).collect(),
            read: Vec::new(),
            env: Vec::new(),
        }
    }

    // The shipped grants reach every host, so only a narrower deployment
    // meets an egress entry they do not cover.
    #[test]
    fn uncovered_egress() {
        let grants = Grants::none().hosts(["*.crates.io"]);

        let admitted = grant(egress(&["index.crates.io"]), &grants);
        assert!(
            matches!(admitted, Ok(ref admitted) if admitted.egress == ["index.crates.io"]),
            "{admitted:?}"
        );
        let refused = grant(egress(&["registry.npmjs.org"]), &grants);
        assert!(
            matches!(&refused, Err(Error::Denied(why)) if why.contains("registry.npmjs.org")),
            "{refused:?}"
        );
    }

    // The SDK refuses these before it calls, so only a guest calling the
    // interface itself reaches them.
    #[test]
    fn malformed_grant() {
        let grants = Grants::all();
        let cases = [
            egress(&["https://example.com"]),
            Grant {
                read: vec!["~/../etc".to_owned()],
                ..egress(&[])
            },
            Grant {
                read: vec!["/etc".to_owned()],
                ..egress(&[])
            },
            Grant {
                read: vec!["~/".to_owned()],
                ..egress(&[])
            },
            Grant {
                env: vec![("NOT-A-NAME".to_owned(), String::new())],
                ..egress(&[])
            },
        ];
        for case in cases {
            let refused = grant(case.clone(), &grants);
            assert!(matches!(refused, Err(Error::Invalid(_))), "{case:?}: {refused:?}");
        }
    }
}
