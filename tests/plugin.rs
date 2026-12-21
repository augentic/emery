//! Verifies that the agent plugin is a portable package matching the current CLI help output.

#![cfg(not(target_arch = "wasm32"))]

mod support;
#[path = "support/verbs.rs"]
mod verbs;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use emery_adapter::is_kebab;
use omnia_sdk::command::Response;
use serde_json::Value;
use support::provider::{Provider, cli};

#[derive(Debug)]
enum Mention<'a> {
    Cli(&'a str),
    Skill { name: &'a str, rest: &'a str },
}

// Validated by `command.rs`, not against a verb's help: a verbless mention has
// no verb help to check.
const GLOBAL_FLAGS: &[&str] = &["--format", "--help", "--version"];

// Global flags that take a value, skipped with it before a verb.
const VALUED_GLOBAL_FLAGS: &[&str] = &["--format"];

// Each skill's flags validate against the one verb it wraps.
const SKILL_VERBS: &[(&str, &str)] = &[("change", "change"), ("build", "build")];

const MANIFEST_SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";

// The top-level fields the Agent Plugins 1.0.0 manifest schema admits.
const MANIFEST_FIELDS: &[&str] = &[
    "$schema",
    "name",
    "version",
    "description",
    "author",
    "homepage",
    "repository",
    "license",
    "keywords",
    "extensions",
];

// The frontmatter fields the Agent Skills specification admits.
const SKILL_FIELDS: &[&str] =
    &["name", "description", "license", "compatibility", "metadata", "allowed-tools"];

async fn grammar(argv: &[&str]) -> Response {
    cli(&Provider::idle(), argv).await
}

#[tokio::test]
async fn skill_mentions() {
    let help = grammar(&["emery", "--help"]).await;
    assert_eq!(help.exit, 0, "`emery --help` must succeed");
    let help_text = String::from_utf8_lossy(&help.stdout);
    let verbs: BTreeSet<&str> = verbs::verbs(&help_text).into_iter().collect();

    for (name, _verb) in SKILL_VERBS {
        let path = plugin_dir().join("skills").join(name).join("SKILL.md");
        let doc = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
        assert_mentions(&doc, &verbs).await;
    }
}

// The change skill hands the reviewed build command over unchanged; the
// build skill builds only the proposal ID the operator approved, and after
// `proposal-stale` only one a fresh review printed.
#[test]
fn approval_handoff() {
    let skill = |name: &str| {
        let path = plugin_dir().join("skills").join(name).join("SKILL.md");
        fs::read_to_string(&path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()))
    };
    let change = skill("change");
    for said in [
        "`emery build --change <number> --proposal <id>`",
        "Relay that command unchanged, its `--config` included.",
        "only the operator approves it",
    ] {
        assert!(change.contains(said), "the change skill says `{said}`");
    }
    let build = skill("build");
    for said in [
        "as the last line of `emery show change <number>` printed them",
        "Never invent, shorten, or reuse a proposal ID from another review.",
        "build only the proposal it prints once the operator approves it",
        "never retry with an ID the operator has not approved",
    ] {
        assert!(build.contains(said), "the build skill says `{said}`");
    }
}

// Each skill's first step checks, after the binary starts, that the installed
// Emery has the command it wraps, and offers a source install when it does
// not: a release may predate the command, and a version number names no
// command.
#[test]
fn command_check() {
    let common = [
        "the installed Emery predates numbered changes",
        "offer to install from source with `cargo install --git https://github.com/augentic/emery --locked`",
        "run the check again",
    ];
    for (name, probe) in [
        ("change", &["`emery change --help`"][..]),
        ("build", &["`emery build --help`", "both `--change` and `--proposal`"][..]),
    ] {
        let path = plugin_dir().join("skills").join(name).join("SKILL.md");
        let doc = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
        let started = doc.find("`emery --version`").expect("the skill checks the binary starts");
        let second = doc.find("2. **Elicit").expect("the skill has an Elicit step");
        for said in probe.iter().chain(&common) {
            let at = doc.find(said).unwrap_or_else(|| panic!("the {name} skill says {said}"));
            assert!(
                started < at && at < second,
                "the {name} skill says {said} in its first step, after `emery --version`"
            );
        }
    }
}

#[test]
fn manifest() {
    let path = plugin_dir().join("plugin.json");
    let text =
        fs::read_to_string(&path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
    let manifest: Value = serde_json::from_str(&text).expect("plugin.json is JSON");
    let fields = manifest.as_object().expect("plugin.json is an object");

    for field in fields.keys() {
        assert!(
            MANIFEST_FIELDS.contains(&field.as_str()),
            "plugin.json carries `{field}`, which the Agent Plugins schema refuses"
        );
    }
    assert_eq!(manifest["$schema"], MANIFEST_SCHEMA);
    assert_eq!(manifest["name"], "emery");
    assert!(manifest["version"].is_string(), "plugin.json names no version");
}

#[test]
fn every_skill() {
    let skills = fs::read_dir(plugin_dir().join("skills")).expect("skills dir");
    let mut names = Vec::new();
    for entry in skills {
        let entry = entry.expect("skill entry");
        let dir = entry.file_name().to_string_lossy().into_owned();
        if dir.starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        let path = entry.path().join("SKILL.md");
        let doc = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("skill directory `{dir}` holds no SKILL.md: {err}"));

        let frontmatter = frontmatter(&doc)
            .unwrap_or_else(|| panic!("{} opens with no `---` frontmatter", path.display()));
        for (field, _value) in &frontmatter {
            assert!(
                SKILL_FIELDS.contains(field),
                "skill `{dir}` carries `{field}`, which the Agent Skills specification refuses"
            );
        }
        let field = |key: &str| {
            frontmatter.iter().find_map(|(field, value)| (*field == key).then_some(*value))
        };
        assert_eq!(
            field("name"),
            Some(dir.as_str()),
            "skill `{dir}` is named after another directory"
        );
        assert!(
            field("description").is_some_and(|value| !value.is_empty()),
            "skill `{dir}` carries no description"
        );
        assert!(
            SKILL_VERBS.iter().any(|(skill, _verb)| *skill == dir),
            "skill `{dir}` has no CLI verb mapping in this test — add it"
        );
        names.push(dir);
    }
    names.sort_unstable();
    let mut mapped: Vec<&str> = SKILL_VERBS.iter().map(|(skill, _verb)| *skill).collect();
    mapped.sort_unstable();
    assert_eq!(names, mapped, "every mapped skill ships, and every shipped skill is mapped");
}

fn plugin_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/emery")
}

// The top-level `key: value` lines between the opening and closing `---`.
fn frontmatter(doc: &str) -> Option<Vec<(&str, &str)>> {
    let rest = doc.strip_prefix("---\n")?;
    let (block, _body) = rest.split_once("\n---\n")?;
    Some(
        block
            .lines()
            .filter(|line| !line.starts_with([' ', '\t']))
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.trim(), value.trim()))
            .collect(),
    )
}

async fn assert_mentions(doc: &str, verbs: &BTreeSet<&str>) {
    let mentions = mentions(doc);
    assert!(
        mentions.iter().any(|mention| matches!(mention, Mention::Cli(_))),
        "a skill mentions no `emery` command at all — the extractor regressed"
    );

    for mention in mentions {
        match mention {
            Mention::Cli(text) => {
                let mut segments = text.split('|');
                let first = segments.next().expect("split yields at least one segment");
                let (verb, rest) = walk_verb(first.split_whitespace().skip(1), verbs);
                if verb.is_none() {
                    assert!(
                        rest.is_none_or(|token| !is_kebab(token)),
                        "skill names `emery {}`, which is not a verb (in `{text}`)",
                        rest.unwrap_or_default(),
                    );
                }
                assert_flags(verb.unwrap_or(""), first).await;
                for segment in segments {
                    let (alt, _rest) = walk_verb(segment.split_whitespace(), verbs);
                    assert!(
                        alt.is_some(),
                        "skill alternative `{segment}` does not resolve to a verb (in `{text}`)",
                    );
                }
            }
            Mention::Skill { name, rest } => {
                let skill = plugin_dir().join("skills").join(name).join("SKILL.md");
                assert!(skill.is_file(), "a skill names `/emery:{name}`, but {skill:?} is missing");
                let verb = SKILL_VERBS
                    .iter()
                    .find_map(|(skill, verb)| (*skill == name).then_some(*verb))
                    .unwrap_or_else(|| {
                        panic!("skill `{name}` has no CLI verb mapping in this test — add it")
                    });
                assert_flags(verb, rest).await;
            }
        }
    }
}

// A standalone `emery` is a CLI mention; `/emery:<skill>` a skill; a dotted or
// slashed path, or `emery-adapters`, neither.
fn mentions_in(text: &str) -> Vec<Mention<'_>> {
    let bytes = text.as_bytes();
    let mut mentions = Vec::new();
    let mut i = 0;
    while let Some(found) = text[i..].find("emery") {
        let start = i + found;
        let end = start + "emery".len();
        let before = start.checked_sub(1).map(|b| bytes[b] as char);
        let after = bytes.get(end).map(|b| *b as char);
        i = end;
        if before == Some('/') && after == Some(':') {
            let rest = &text[end + 1..];
            let name_end =
                rest.find(|ch: char| !(ch.is_ascii_lowercase() || ch == '-')).unwrap_or(rest.len());
            let name = &rest[..name_end];
            let tail = &rest[name_end..];
            if !name.is_empty() {
                mentions.push(Mention::Skill { name, rest: tail });
            }
            continue;
        }
        let boundary_before =
            before.is_none_or(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '/' | '-')));
        let boundary_after = after.is_none_or(char::is_whitespace);
        if boundary_before && boundary_after {
            mentions.push(Mention::Cli(&text[start..]));
        }
    }
    mentions
}

fn mentions(doc: &str) -> Vec<Mention<'_>> {
    let mut in_fence = false;
    let mut mentions = Vec::new();
    for line in doc.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            mentions.extend(mentions_in(line));
            continue;
        }
        mentions.extend(
            line.split('`')
                .enumerate()
                .filter(|(index, _)| index % 2 == 1)
                .flat_map(|(_, part)| mentions_in(part)),
        );
    }
    mentions
}

fn walk_verb<'a>(
    tokens: impl IntoIterator<Item = &'a str>, verbs: &BTreeSet<&str>,
) -> (Option<&'a str>, Option<&'a str>) {
    let mut rest = None;
    let mut verb = None;
    let mut tokens = tokens.into_iter();
    while let Some(token) = tokens.next() {
        if verb.is_none() && GLOBAL_FLAGS.contains(&token) {
            if VALUED_GLOBAL_FLAGS.contains(&token) {
                tokens.next();
            }
            continue;
        }
        if !is_kebab(token) {
            rest = Some(token);
            break;
        }
        if verb.is_none() && verbs.contains(token) {
            verb = Some(token);
            continue;
        }
        rest = Some(token);
        break;
    }
    (verb, rest)
}

fn flags_of(text: &str) -> impl Iterator<Item = &str> {
    text.split_whitespace()
        .map(|token| {
            token.trim_matches(|ch: char| {
                matches!(ch, '[' | ']' | '(' | ')' | '"' | '\'' | ',' | ';' | '.')
            })
        })
        .filter(|token| token.starts_with("--"))
        .map(|token| {
            token
                .split_once('=')
                .map_or(token, |(flag, _value)| flag)
                .trim_end_matches(|ch: char| !(ch.is_ascii_alphanumeric()))
        })
}

async fn assert_flags(verb: &str, text: &str) {
    let mut help: Option<String> = None;
    for flag in flags_of(text) {
        if GLOBAL_FLAGS.contains(&flag) {
            continue;
        }
        assert!(
            !verb.is_empty(),
            "flag `{flag}` mentioned with no verb to validate against (in `{text}`)"
        );
        if help.is_none() {
            let response = grammar(&["emery", verb, "--help"]).await;
            assert_eq!(response.exit, 0, "`emery {verb} --help` must succeed");
            help = Some(String::from_utf8_lossy(&response.stdout).into_owned());
        }
        let help = help.as_deref().expect("help rendered above");
        assert!(
            help.contains(flag),
            "skill names `{flag}` on `emery {verb}`, but the grammar has no such flag"
        );
    }
}
