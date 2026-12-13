use emery_adapter::source::Backing;
use emery_engine::specify::BOUND_BYTES;
use sha2::Digest as _;
use test_programs::script::bound_data;

use super::*;

const POLICY: &str =
    "A delivery is charged the zone the published postcode table assigns to its postcode.";
// The repository a source reads its table from.
const UPSTREAM: &str = "https://example.com/acme/shop.git";
const RULE: &str = "Charge each delivery the rate of its zone.";
// A table whose spacing is part of its data: a trailing space, a tab, a
// blank line.
const TABLE: &str = "postcode,zone\nEC1A ,A\n\tN1,B\n\nSW1A,C  \n";
const RATES: &str = "zone,rate\nA,5\nB,7";
const DECISION_DRAFT: &str = r#"{"decisions": [{"title": "Charge by zone rate",
    "context": "Deliveries are priced by the zone of their postcode.",
    "decision": "Charge each delivery the rate of its zone.", "requirements": ["REQ-001"]}]}"#;

// The block the engine appends for `data`, as `locator` names it.
fn block(locator: &str, data: &str) -> String {
    let digest = hex::encode(sha2::Sha256::digest(data.as_bytes()));
    let close = if data.ends_with('\n') { "" } else { "\n" };
    format!(
        "Bound data (v1): {locator}, {} bytes, sha256 `{digest}`:\n\n```\n{data}{close}```",
        data.len()
    )
}

// A requirement claim anchored at the policy that binds `backing`.
fn bound(backing: Backing) -> Claim {
    requirement("delivery.zone", POLICY)
        .at("policy.md#L1")
        .with_backing(backing)
        .with_extra(Claim::BINDING, true)
}

// The project's `binding.toml`, binding the source `docs` at `delivery/`.
fn delivery(provider: &Provider) -> String {
    provider.write_project(
        "binding.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{}\"\npath = \"delivery\"\n{TARGET_TABLE}",
            reference("docs")
        ),
    )
}

const ZONE_A: &str = "postcode,zone\nEC1A,A\n";
const ZONE_B: &str = "postcode,zone\nEC1A,B\n";

fn ranked_tables(provider: &Provider, docs_rank: u32, reverse: bool, docs_table: &str) -> String {
    let mut entries = Vec::new();
    for (name, rank, table) in [("intent", 1, ZONE_A), ("docs", docs_rank, docs_table)] {
        entries.push(format!(
            "[[source]]\nname = \"{name}\"\nadapter = \"{}\"\nrank = {rank}\npath = \"{name}\"\n",
            reference(name)
        ));
        provider.write_project(&format!("{name}/zones.csv"), table);
    }
    if reverse {
        entries.reverse();
    }
    provider.write_project("zones.toml", format!("{}{TARGET_TABLE}", entries.join("\n")))
}

fn file_claim(claim: Claim) -> Claim {
    claim.with_backing(Backing::Path("zones.csv".to_owned())).with_extra(Claim::BINDING, true)
}

#[tokio::test]
async fn binding_authority_requirement_tie() {
    let mut provider = Provider::answering([baseline_grouping(2)]);
    let config = ranked_tables(&provider, 1, false, ZONE_B);
    for name in ["intent", "docs"] {
        provider.source.evidence.insert(
            name.to_owned(),
            Ok(evidence(vec![file_claim(requirement("delivery.zone", POLICY))])),
        );
    }
    let envelope = fail_claimed(
        &provider,
        &["emery", "specify", "--config", &config],
        1,
        "proposal-unresolved",
        TARGET,
    )
    .await;
    for fragment in ["delivery.zone", "intent", "docs", "bound data"] {
        assert_message(&envelope, fragment);
    }
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn binding_authority_decision_winner() {
    for (docs_rank, reverse, table) in
        [(2, false, ZONE_B), (2, true, ZONE_B), (1, false, ZONE_A), (1, false, ZONE_B)]
    {
        let mut draft: Value = serde_json::from_str(DECISION_DRAFT).expect("a decision");
        draft["decisions"][0]["claims"] = json!([0, 1]);
        let mut provider = Provider::answering([scenarios(&["delivery.zone"]), draft.to_string()]);
        let config = ranked_tables(&provider, docs_rank, reverse, table);
        for name in ["intent", "docs"] {
            let mut claims = vec![file_claim(decision(RULE))];
            if name == "intent" {
                claims.push(requirement("delivery.zone", POLICY));
            }
            provider.source.evidence.insert(name.to_owned(), Ok(evidence(claims)));
        }
        let argv = ["emery", "specify", "--config", &config];
        if docs_rank == 1 && table != ZONE_A {
            let envelope = fail_claimed(&provider, &argv, 1, "proposal-unresolved", TARGET).await;
            for fragment in ["ADR-001", "intent", "docs", "different bound data"] {
                assert_message(&envelope, fragment);
            }
            provider.model.assert_exhausted();
            continue;
        }
        cli_ok(&provider, &argv).await;
        let design = parsed(&proposal(&provider).await.2);
        let decided = design["decisions"][0]["decision"].as_str().expect("a decision");
        assert_eq!(decided.matches("Bound data (v1):").count(), 1, "{decided}");
        assert_eq!(bound_data(decided), Some(ZONE_A));
        provider.model.assert_exhausted();
    }
}

#[tokio::test]
async fn binding_authority_requirement_agreement() {
    for (rank, table) in [(1, ZONE_A), (2, ZONE_B)] {
        let mut provider =
            Provider::answering([baseline_grouping(2), scenarios(&["delivery.zone"])]);
        let config = ranked_tables(&provider, rank, true, table);
        for name in ["intent", "docs"] {
            provider.source.evidence.insert(
                name.to_owned(),
                Ok(evidence(vec![file_claim(requirement("delivery.zone", POLICY))])),
            );
        }
        cli_ok(&provider, &["emery", "specify", "--config", &config]).await;
        let spec = parsed(&proposal(&provider).await.1);
        let statement = spec["requirements"][0]["statement"].as_str().expect("statement");
        assert_eq!(bound_data(statement), Some(ZONE_A));
        provider.model.assert_exhausted();
    }
}

#[tokio::test]
async fn binding_input_provenance() {
    let mut provider = Provider::answering([scenarios(&["delivery.zone"])]);
    let described = describing("intent", ZONE_A);
    let argv = ["emery", "specify", "--description", &described, "--config", CREATED_CONFIG];
    for table in [ZONE_A, ZONE_B] {
        provider.source.evidence.insert(
            "intent".to_owned(),
            Ok(evidence(vec![bound(Backing::Payload(table.to_owned()))])),
        );
        if table == ZONE_A {
            cli_ok(&provider, &argv).await;
            let spec = parsed(&proposal(&provider).await.1);
            assert_eq!(
                bound_data(spec["requirements"][0]["statement"].as_str().expect("a statement")),
                Some(ZONE_A)
            );
        } else {
            let failure = fail_claimed(&provider, &argv, 1, "proposal-unresolved", TARGET).await;
            assert_message(&failure, "does not match its inline value");
        }
    }
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn binding_table_range_at_limit() {
    let mut provider = Provider::answering([scenarios(&["delivery.zone"])]);
    let config = delivery(&provider);
    let data = format!("{}\r\n", "x".repeat(BOUND_BYTES - 2));
    provider.write_project("delivery/input.csv", format!("ignore\n{data}after"));
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("input.csv#L2".to_owned()))])),
    );
    let argv = ["emery", "specify", "--config", &config];
    cli_ok(&provider, &argv).await;
    let spec = parsed(&proposal(&provider).await.1);
    let statement = spec["requirements"][0]["statement"].as_str().expect("a statement");
    assert_eq!(bound_data(statement), Some(data.as_str()));
    provider.write_project("delivery/input.csv", format!("ignore\nx{data}after"));
    let failure = fail_claimed(&provider, &argv, 1, "proposal-unresolved", TARGET).await;
    assert_message(&failure, "exceeds the 16384 bytes");
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn binding_repository_identity() {
    let provider = Provider::idle();
    for address in [
        "https://example.invalid/repo?private-parameter",
        "https://user:private-password@example.invalid/repo",
        "git+ssh://git:private-password@example.invalid/repo",
    ] {
        let config = provider.write_project("repo.toml", format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{}\"\nrepository = \"{address}\"\nrevision = \"main\"\n{TARGET_TABLE}", reference("docs")));
        let failure =
            fail(&provider, &["emery", "specify", "--config", &config], 1, "bad_request").await;
        assert_message(&failure, "repository identity without credentials");
        assert!(!failure.to_string().contains("private-"), "the disputed address is never echoed");
    }
}

#[tokio::test]
async fn binding_repository_http_login() {
    let mut provider = Provider::answering([scenarios(&["delivery.zone"])]);
    let identity = "https://dev.azure.com/org/product/_git/shop";
    let config = provider.write_project("repo.toml", format!(
        "[[source]]\nname = \"docs\"\nadapter = \"{}\"\nrepository = \"https://transport-login@dev.azure.com/org/product/_git/shop\"\nrevision = \"main\"\n{TARGET_TABLE}", reference("docs")));
    provider.files.holds("./.emery/vcs/sources/docs", "zones.csv", ZONE_A);
    provider.files.commit("./.emery/vcs/sources/docs", "main-commit");
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned()))])),
    );
    let response =
        cli_ok(&provider, &["emery", "--format", "json", "specify", "--config", &config]).await;
    let output = parsed(&response.stdout);
    assert_eq!(output["repositories"][0]["repository"], identity);
    let calls = provider.vcs.calls();
    assert!(calls.iter().any(|call| call.starts_with(&format!("clone {identity} "))));
    let spec = parsed(&proposal(&provider).await.1);
    let statement = spec["requirements"][0]["statement"].as_str().expect("a requirement");
    assert!(statement.contains(&format!("at commit `main-commit` of `{identity}`")));
    assert!(!format!("{calls:?}{output}{spec}").contains("transport-login"));
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn repository_ssh_aliases() {
    for scheme in ["ssh", "git+ssh", "ssh+git"] {
        let provider = Provider::answering([GREETING_DRAFT]);
        let address = format!("{scheme}://git@example.invalid/repo");
        let config = provider.write_project("repo.toml", format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{}\"\nrepository = \"{address}\"\nrevision = \"main\"\n{TARGET_TABLE}", reference("docs")));
        let response = cli_ok(&provider, &["emery", "specify", "--config", &config]).await;
        assert!(String::from_utf8_lossy(&response.stdout).contains(&address));
        provider.model.assert_exhausted();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn binding_table_linked_source_root() {
    let mut provider = Provider::idle();
    let config = delivery(&provider);
    provider.write_project("orders.rs/zones.csv", ZONE_B);
    provider.files.lists(".", "", &[("delivery", emery_engine::EntryKind::Link)]);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![file_claim(requirement("delivery.zone", POLICY))])),
    );
    let failure = fail_claimed(
        &provider,
        &["emery", "specify", "--config", &config],
        1,
        "proposal-unresolved",
        TARGET,
    )
    .await;
    assert_message(&failure, "link");
}

// A requirement and a decision each bind data in a local source: the
// requirement a file beside its policy, the decision a second file. Each record
// holds its data byte for byte after its own text, named by where the
// engine read it, and neither document gains a field. A later run binding
// data over the limit leaves nothing ready, though a proposal was staged.
// A standing record whose prose opens a paragraph with `Bound file:` binds
// nothing, so an unrelated change stages and keeps it verbatim. A block
// that carries the versioned marker but is not one the engine writes
// leaves the proposal unresolved, naming the record.
#[tokio::test]
async fn binding_record_prose() {
    let prose = "An authorized operator can download their visible orders as CSV.\n\n\
                 Bound file: the file name the download offers.";
    for (statement, refusal) in [
        (prose.to_owned(), None),
        (
            format!("{prose}\n\nBound file (v1): `orders.csv` somewhere."),
            Some(
                "REQ-001: its bound-data block is malformed: its header is not one the engine writes",
            ),
        ),
    ] {
        let mut spec = parsed(PAIR_SPEC);
        spec["requirements"][0]["statement"] = statement.as_str().into();
        let mut bytes = serde_json::to_vec_pretty(&spec).expect("JSON");
        bytes.push(b'\n');
        let mut provider = holding(&[], &bytes, PAIR_DESIGN);
        provider.source.evidence.insert(
            "intent".to_owned(),
            Ok(evidence(vec![retire("orders.export-permission", "Retire the export permission.")])),
        );
        let run = over_pair(&["intent"]);
        match refusal {
            None => {
                cli_ok(&provider, &argv(&run)).await;
                let (_, staged, _) = proposal(&provider).await;
                assert_eq!(parsed(&staged)["requirements"][0]["statement"], statement.as_str());
            }
            Some(fragment) => {
                let envelope =
                    fail_claimed(&provider, &argv(&run), 1, "proposal-unresolved", TARGET).await;
                assert_message(&envelope, fragment);
            }
        }
        provider.model.assert_exhausted();
    }
}

// A claim that binds data states more than the standing requirement the
// grouping classes it with, so the record is drafted from the claim and
// carries its data.
#[tokio::test]
async fn binding_in_standing_class() {
    let followed = "Export permission follows the published table.";
    let grouping = r#"{"groups": [{"claims": [1], "classes": [[1]]}, {"claims": [2], "classes": [[2]]},
        {"claims": [0, 3], "classes": [[0, 3]]}]}"#;
    let draft = scenarios(&["orders.export-table"]);
    let mut provider = holding(&[grouping, &draft], PAIR_SPEC, PAIR_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            requirement("orders.export-table", followed)
                .at("note.md#L1")
                .with_backing(Backing::Payload(ZONE_A.to_owned()))
                .with_extra(Claim::BINDING, true),
        ])),
    );
    let described = describing("intent", ZONE_A);
    let argv = ["emery", "specify", "--description", &described, "--config", PROJECT_CONFIG];
    let resp = cli_ok(&provider, &argv).await;
    assert_changes(&resp.stdout, "1 change: change REQ-003");
    let spec = parsed(&proposal(&provider).await.1);
    let statement = spec["requirements"][2]["statement"].as_str().expect("a statement");
    assert!(statement.starts_with(followed), "{statement}");
    assert_eq!(bound_data(statement), Some(ZONE_A));
    provider.model.assert_exhausted();
}

// The statement a scenario may not restate is the requirement's own, not
// the statement with its bound data appended.
#[tokio::test]
async fn binding_scenario_restatement() {
    let restated = json!({"requirements": [{"subject": "delivery.zone", "scenarios": [
        {"when": "a delivery is priced", "then": POLICY}]}]})
    .to_string();
    let mut provider = Provider::answering([&restated, &restated, &restated, &restated]);
    provider.write_project("delivery/zones.csv", ZONE_A);
    let config = delivery(&provider);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned()))])),
    );
    let resp = cli(&provider, &["emery", "specify", "--config", &config]).await;
    assert_ne!(resp.exit, 0);
    let stderr = String::from_utf8_lossy(&resp.stderr);
    assert!(stderr.contains("scenario `then` restates the requirement"), "{stderr}");
    assert!(staged(&provider.storage, TARGET).await.is_none(), "nothing is staged");
}

#[tokio::test]
async fn binding_table_inline() {
    let mut provider =
        Provider::answering([scenarios(&["delivery.zone"]).as_str(), DECISION_DRAFT]);
    provider.write_project("delivery/zones.csv", TABLE);
    provider.write_project("delivery/rates.csv", RATES);
    let config = delivery(&provider);
    let rate = Claim::new(ClaimKind::Decision)
        .at("policy.md#L1")
        .with_extra("decision", RULE)
        .with_backing(Backing::Path("rates.csv".to_owned()))
        .with_extra(Claim::BINDING, true);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned())), rate])),
    );

    cli_ok(&provider, &["emery", "specify", "--config", &config]).await;

    let (_, spec, design) = proposal(&provider).await;
    let (spec, design) = (parsed(&spec), parsed(&design));
    let statement = spec["requirements"][0]["statement"].as_str().expect("a statement");
    assert_eq!(
        statement,
        format!(
            "{POLICY}\n\n{}",
            block("`delivery/zones.csv` of the project, as source `docs` read it", TABLE)
        )
    );
    assert_eq!(bound_data(statement), Some(TABLE), "the rows are recovered exactly");
    let decided = design["decisions"][0]["decision"].as_str().expect("a decision");
    assert_eq!(
        decided,
        format!(
            "{RULE}\n\n{}",
            block("`delivery/rates.csv` of the project, as source `docs` read it", RATES)
        )
    );
    assert_eq!(bound_data(decided), Some(RATES), "no final newline in the source");
    let mut keys: Vec<&String> =
        spec["requirements"][0].as_object().expect("a requirement").keys().collect();
    keys.sort();
    assert_eq!(keys, ["id", "scenarios", "statement", "subject"], "no provenance field");
    let mut keys: Vec<&String> =
        design["decisions"][0].as_object().expect("a decision").keys().collect();
    keys.sort();
    assert_eq!(keys, ["context", "decision", "id", "requirements", "title"], "no provenance field");
    let turn = &provider.model.seen()[1].messages[0];
    assert!(
        turn.contains("binds data, which the engine appends after the decision"),
        "the decision turn is told the engine states the data: {turn}"
    );
    provider.model.assert_exhausted();

    // one byte over the limit, and the proposal staged before is no longer ready
    provider.write_project("delivery/zones.csv", "x".repeat(BOUND_BYTES + 1));
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned()))])),
    );
    let envelope = fail_claimed(
        &provider,
        &["emery", "specify", "--config", &config],
        1,
        "proposal-unresolved",
        TARGET,
    )
    .await;
    assert_message(
        &envelope,
        &format!(
            "`delivery.zone` (a new requirement) binds data its readers cannot be given: \
             `delivery/zones.csv` of the project, as source `docs` read it is {} bytes, over the \
             {BOUND_BYTES} bytes a record states, and nothing immutable names it",
            BOUND_BYTES + 1
        ),
    );
    provider.model.assert_exhausted();
}

// Bound data no record can state refuses the run, naming the gap: a file the
// source does not hold, a file named by an inline source, and a repository
// source's table over the limit, which extraction read but no existing grant
// lends to a build. A losing claim's missing data refuses nothing.
#[tokio::test]
async fn binding_table_unavailable() {
    // a file the source does not hold
    let mut provider = Provider::idle();
    let config = delivery(&provider);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned()))])),
    );
    let envelope =
        refused(&provider, &["emery", "specify", "--config", &config], 1, "proposal-unresolved")
            .await;
    assert_message(&envelope, "`delivery/zones.csv` does not stand in source `docs`");
    assert!(staged(&provider.storage, TARGET).await.is_none(), "nothing is staged");

    // a file named by inline text
    let mut provider = Provider::idle();
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned()))])),
    );
    let described = describing("intent", "Charge deliveries by the published zone table.");
    let argv = ["emery", "specify", "--description", &described, "--config", CREATED_CONFIG];
    let envelope = refused(&provider, &argv, 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "it names `zones.csv`, but source `intent` is inline text with no tree to read it from",
    );

    // a repository source's table over the limit, which a new target's
    // first commit does not hold, so no scenario is drafted for it
    let mut provider = Provider::idle();
    provider.files.holds(
        "./.emery/vcs/sources/upstream",
        "delivery/zones.csv",
        &"x".repeat(BOUND_BYTES + 1),
    );
    provider.files.commit("./.emery/vcs/sources/upstream", "main-commit");
    provider.files.holds("./.emery/vcs/sources/upstream", "delivery/zones.csv", ZONE_B);
    let config = provider.write_project(
        "upstream.toml",
        format!(
            "[[source]]\nname = \"upstream\"\nadapter = \"emery:documentation@1.2.0\"\n\
             repository = \"{UPSTREAM}\"\nrevision = \"main\"\npath = \"delivery\"\n{TARGET_TABLE}"
        ),
    );
    provider.source.evidence.insert(
        "upstream".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned()))])),
    );
    let envelope =
        refused(&provider, &["emery", "specify", "--config", &config], 1, "proposal-unresolved")
            .await;
    assert_message(
        &envelope,
        "`delivery.zone` (a new requirement) binds data its readers cannot be given: the \
         target base cannot supply `delivery/zones.csv` in the target tree, 16385 bytes",
    );
    assert_message(&envelope, "`delivery/zones.csv` is absent");
    assert!(staged(&provider.storage, TARGET).await.is_none(), "nothing is staged");

    // a losing claim's missing data binds nothing
    let grouping = r#"{"groups": [{"claims": [0, 1], "classes": [[0], [1]]}]}"#;
    let mut provider = Provider::answering([grouping, scenarios(&["delivery.zone"]).as_str()]);
    let config = provider.write_project(
        "two.toml",
        format!(
            "[[source]]\nname = \"intent\"\nadapter = \"{}\"\n\n[[source]]\nname = \"docs\"\n\
             adapter = \"{}\"\npath = \"delivery\"\n{TARGET_TABLE}",
            reference("intent"),
            reference("docs")
        ),
    );
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![requirement("delivery.zone", "A delivery is charged a flat rate.")])),
    );
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![bound(Backing::Path("zones.csv".to_owned()))])),
    );
    cli_ok(&provider, &["emery", "specify", "--config", &config]).await;
    let spec = parsed(&proposal(&provider).await.1);
    assert_eq!(spec["requirements"][0]["statement"], "A delivery is charged a flat rate.");
    provider.model.assert_exhausted();
}

// What a code source observes of how data is stored is evidence, never an
// obligation: a storage layout carried by `excerpt` and `type` claims reaches
// neither document, and a requirement's backing without `binding` stays out
// of its record. An `excerpt` that claims to bind data fails the claim gate.
#[tokio::test]
async fn observed_layout_is_not_binding() {
    const LAYOUT: &str = "zones live in the table delivery_zone (postcode text, zone text)";
    let mut provider = Provider::answering([scenarios(&["delivery.zone"])]);
    let excerpt = Claim::new(ClaimKind::Excerpt)
        .at("src/zones.ts#L1-L4")
        .with_backing(Backing::Payload(LAYOUT.to_owned()));
    let layout = Claim::type_decl(
        "DeliveryZone",
        "interface DeliveryZone { postcode: string; zone: string }",
    );
    let observed =
        requirement("delivery.zone", POLICY).with_backing(Backing::Payload(TABLE.to_owned()));
    provider
        .source
        .evidence
        .insert("code".to_owned(), Ok(evidence(vec![observed, excerpt, layout])));

    cli_ok(&provider, &["emery", "specify", &reference("code"), "--config", CREATED_CONFIG]).await;

    let (_, spec, design) = proposal(&provider).await;
    let (spec_text, design_text) =
        (String::from_utf8_lossy(&spec), String::from_utf8_lossy(&design));
    assert_eq!(parsed(&spec)["requirements"][0]["statement"], POLICY);
    for observed in ["delivery_zone", "DeliveryZone", "Bound data", "EC1A"] {
        assert!(!spec_text.contains(observed), "`{observed}` is in the specification: {spec_text}");
        assert!(!design_text.contains(observed), "`{observed}` is in the design: {design_text}");
    }
    assert_eq!(design_text, EMPTY_DESIGN);
    provider.model.assert_exhausted();

    let mut provider = Provider::idle();
    let excerpt = Claim::new(ClaimKind::Excerpt)
        .with_backing(Backing::Payload(LAYOUT.to_owned()))
        .with_extra(Claim::BINDING, true);
    provider.source.evidence.insert(
        "code".to_owned(),
        Ok(evidence(vec![requirement("delivery.zone", POLICY), excerpt])),
    );
    let envelope = fail_claimed(
        &provider,
        &["emery", "specify", &reference("code"), "--config", CREATED_CONFIG],
        3,
        "server_error",
        TARGET,
    )
    .await;
    assert_message(
        &envelope,
        "- claim 1: `excerpt` `<unnamed>` carries extra `binding`; only a `requirement` or a \
         `decision` binds data",
    );
}
