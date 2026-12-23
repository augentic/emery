//! Tests `survey::seams` surface discovery and seam cutting over hand-built trees.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use std::fmt::Write as _;

use emery_sdk::survey::Survey;
use emery_sdk::survey::code::{
    Assigned, Assignment, Binding, BindingKind, ExportKind, Init, MemberKind, Scalar, Scope, Use,
};
use emery_sdk::{ClaimKind, ErrorKind, Evidence, Lexicon, Trigger};
use omnia_test::host::{ScriptedModel, scratch};
use support::by_file::{ByFile, file_answers};
use support::harness::{DriverRun, mined, seams, seams_in};
use test_programs::protocol::{
    BootstrapSpec, FileSpec, InputSpec, SeamsOutcome, SeamsScenario, SeamsTree, SeamsTreeKind,
    WorkspaceInput,
};
use test_programs::stub::{
    PYTHON, TYPESCRIPT, call, callee, class_decl, export, from_module, from_package, function,
    line, member, module, span, value,
};

const NO_SURFACE: &str = "No surface was found in this source: its survey named no route, command, \
                          job, consumer, or exported API — no handler registered with a package, \
                          no function, method, or class under a package's decorator, and no \
                          function or class exported at an entry module for a caller. Read it as \
                          a library is read — for what its exports do for a caller — and claim \
                          what the code exhibits.";

// Two surfaces the facts locate, at their registration and their decorator.
const BOTH: &str = r#"{"surfaces":[
    {"name":"GET /orders","anchor":"src/routes/orders.ts#L3","stem":"orders"},
    {"name":"GET /items","anchor":"src/ctl.ts#L3-L5","stem":"items"}
]}"#;

fn pad(lines: usize) -> String {
    "// pad..\n".repeat(lines)
}

fn file(path: &str, body: impl Into<String>) -> FileSpec {
    FileSpec {
        path: path.to_owned(),
        body: body.into(),
    }
}

// A service of six modules, a manifest, two data files, and two tests. The
// registration in `src/routes/orders.ts` and the decorator in `src/ctl.ts`
// locate a surface each; `src/ctl.ts` imports what no module answers. A
// large tree pads `src/store.ts` past the inline budget.
fn service(large: bool, bootstrap: Option<BootstrapSpec>) -> SeamsScenario {
    SeamsScenario {
        adapter_id: "source:probe".to_owned(),
        input: InputSpec::Workspace(WorkspaceInput {
            name: "svc".to_owned(),
            subpath: None,
            files: vec![
                file("package.json", "{\"name\":\"svc\"}\n"),
                file("src/main.ts", pad(4)),
                file("src/routes/orders.ts", pad(6)),
                file("src/store.ts", if large { pad(10_003) } else { pad(3) }),
                file("src/ctl.ts", pad(8)),
                file(
                    "src/config.ts",
                    "const PORT = process.env.PORT;\nexport const config = { PORT };\nexport \
                     const LIMITS = {\n  pageSize: 20,\n};\n",
                ),
                file("src/data.ts", pad(2)),
                file("src/jobs/nightly.ts", pad(2)),
                file("data/small.json", "{\"a\":1}\n"),
                file("data/big.json", format!("[{}]", "1,".repeat(4_500))),
                file("tests/orders.test.ts", pad(2)),
                file("tests/loose.test.ts", pad(1)),
            ],
        }),
        tree: SeamsTree::Service { bootstrap },
    }
}

fn fixed_workspace(
    name: &str, subpath: Option<&str>, files: Vec<FileSpec>, kind: SeamsTreeKind,
) -> SeamsScenario {
    SeamsScenario {
        adapter_id: "source:probe".to_owned(),
        input: InputSpec::Workspace(WorkspaceInput {
            name: name.to_owned(),
            subpath: subpath.map(str::to_owned),
            files,
        }),
        tree: SeamsTree::Fixed { kind },
    }
}

async fn run(model: &ScriptedModel, scenario: &SeamsScenario) -> DriverRun<SeamsOutcome> {
    seams(scenario, model.clone()).await
}

fn files(survey: &Survey, index: usize) -> Vec<&str> {
    survey.seams[index].files.iter().map(String::as_str).collect()
}

// A tree within the budget is one seam over every module. The one survey
// turn carries what the tree holds and inlines the manifest and the
// bootstrap first:
//
// - the manifest, the bootstrap, and the registration;
// - the registering decorator alone;
// - the entry modules' exports and the packages;
// - the import nothing answered.
//
// The seam takes the surfaces' closures first, its data files and tests
// among them. Its brief lists the surfaces with the ids and closures the
// code derived, then what the modules spell. The `type` claims are the
// exported classes of the modules the seams reach, each anchored and spelled
// under the dialect's class syntax. An `endpoint` claim stands for each
// surface whose registration spells a route, under the surface's own id and
// at its lines; a decorated surface the recogniser derives no route for, and
// the bootstrap's `start`, carry none. `join` puts them after the parsed
// types and drops the model's, but keeps a `contract` the model answered.
#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one survey run, read through each of its outputs")]
async fn whole_tree() {
    let scenario = service(false, Some(BootstrapSpec::Load));
    let model = ScriptedModel::answering([BOTH]);

    let survey = run(&model, &scenario).await.survey();

    // the survey turn
    let user = &model.seen()[0].messages[0];
    for fact in [
        "The manifest names the package `svc`; `main` is `src/main.ts`.",
        "The bootstrap — the entry that runs something — is `src/main.ts`: it runs or constructs \
         the application at load. It is the caller's `start` surface:",
        "Calls that hand a function or a class to something a package provides, each at its \
         lines",
        "- `src/routes/orders.ts#L3` — `app.get` led by `\"/orders\"` handed a function, through \
         `express`\n",
        "Decorators a package provides, each at its lines — where a framework is told what a \
         function, a method, or a class answers",
        "- `src/ctl.ts#L3-L5` — `@Get(\"/items\")` on `Ctl.list`, through `@nestjs/common`\n",
        "What the entry modules — the ones the manifest names, and the ones no other module \
         imports — export, each with its kind and lines, and what a barrel among them \
         re-exports at the module that declares it. In a tree with no bootstrap, or under a \
         framework that routes by file, these are where a caller enters:\n\n- `src/main.ts` \
         exports `main` (function) L4\n- `src/ctl.ts` exports `Ctl` (class) L2–L8\n",
        "Packages these modules import, with the names bound to them.",
        "- `@nestjs/common` — `Get`, `UseGuards` — in `src/ctl.ts`\n- `express` — `express` — in \
         `src/routes/orders.ts`",
        "The caller could not follow every import: `@alias/x` from `src/ctl.ts` names no module \
         of the tree. What these name is in none of the lists above.\n\n`$SOURCE_DIR`",
        "### `package.json` (1 line)",
        "### `src/main.ts` (4 lines)",
    ] {
        assert!(user.contains(fact), "{fact}\n---\n{user}");
    }
    assert!(!user.contains("@UseGuards"), "a shaping decorator is not listed: {user}");
    let manifest = user.find("### `package.json`").expect("inlined");
    let main = user.find("### `src/main.ts`").expect("inlined");
    let ctl = user.find("### `src/ctl.ts`").expect("inlined");
    let orders = user.find("### `src/routes/orders.ts`").expect("inlined");
    let config = user.find("### `src/config.ts`").expect("inlined");
    assert!(
        manifest < main && main < ctl && ctl < orders && orders < config,
        "manifest, bootstrap, locating, the rest"
    );

    // the seam
    assert_eq!(survey.seams.len(), 1);
    let seam = &survey.seams[0];
    assert_eq!(seam.stems, ["start", "orders", "items"]);
    assert_eq!(
        files(&survey, 0),
        [
            "src/main.ts",
            "src/routes/orders.ts",
            "src/config.ts",
            "src/store.ts",
            "src/ctl.ts",
            "src/data.ts",
            "data/small.json",
            "src/jobs/nightly.ts",
            "data/big.json",
            "tests/orders.test.ts",
            "tests/loose.test.ts",
        ],
        "closures first, a small data file beside its module, a large one after every module, \
         then the tests"
    );
    assert_eq!(
        &seam.anchors[..3],
        ["src/main.ts#L1-L4", "src/routes/orders.ts#L3", "src/ctl.ts#L3-L5"],
        "the surfaces' own lines lead"
    );
    for anchor in
        ["src/routes/orders.ts#L4", "src/ctl.ts#L3-L4", "src/ctl.ts#L4", "src/config.ts#L1"]
    {
        assert!(seam.anchors.contains(&anchor.to_owned()), "{anchor}: {:?}", seam.anchors);
    }
    assert!(!seam.anchors.iter().any(|anchor| anchor.starts_with("tests/")), "a test is no anchor");
    assert_eq!(
        seam.lexicon,
        Lexicon::with(["nestjs"]),
        "the scope of `@nestjs/common`; `express` is a plain word and `@alias/x` no package"
    );

    assert!(
        seam.text.starts_with(
            "The surfaces of this source, found by reading its code — where control enters it \
             from outside the process:\n\n- Surface `start` — entry `src/main.ts` — stem `start`: \
             the process bootstrap, run at load: claimed for what those the program serves \
             observe of it as a whole — a rule applied to every request, a health or status \
             answer no surface of its own registers, a setting it refuses to run without; how it \
             readies itself, reaches other systems, and shuts down is the design's, in \
             `excerpt` and `call` claims; id \
             `start`; reaches `src/routes/orders.ts`, \
             `src/config.ts`.\n- Surface `GET /orders` — entry `src/routes/orders.ts` — stem \
             `orders`: registered L3; through `express`; id `orders`; reaches `src/store.ts`.\n- \
             Surface `GET /items` — entry `src/ctl.ts` — stem `items`: named by the survey at \
             L3–L5; id `items`; reaches nothing beyond its entry.\n\nEvery `requirement` and \
             `criterion` belongs to one of these surfaces"
        ),
        "{}",
        seam.text
    );
    for section in [
        "Boundaries the code spells as values of their own, each at its line.",
        "- `src/config.ts#L3-L5` — `LIMITS = { pageSize: 20, }`",
        "- `src/config.ts#L1` — `process.env.PORT` in `const PORT = process.env.PORT;`",
        "Packages these modules import, with the names bound to them.",
        "Data files these modules name by path, each with the modules reading it, placed after \
         the first module naming it — a large one after every module:\n\n- `data/small.json` — \
         named by `src/data.ts`\n- `data/big.json` — named by `src/data.ts`",
        "Behaviours the tree's own tests state, each at its line — a case's title under its \
         suites', a scenario's under its feature's.",
        "- `tests/orders.test.ts#L1` — states lists_orders\n- `tests/loose.test.ts#L1` — states runs",
        "The caller could not follow every import: `@alias/x` from `src/ctl.ts` names no module \
         of the tree. What these name is in none of the lists above.",
    ] {
        assert!(seam.text.contains(section), "{section}\n---\n{}", seam.text);
    }
    assert!(
        !seam.text.contains("Calls these modules make"),
        "nothing left the process: {}",
        seam.text
    );
    assert!(!seam.text.contains("The modules after the closure"), "not widened: {}", seam.text);

    // the type claims
    let types: Vec<(String, String, String)> = survey
        .types
        .iter()
        .map(|claim| {
            (
                claim.extras["name"].as_str().expect("name").to_owned(),
                claim.path.clone().expect("anchored"),
                claim.extras["signature"].as_str().expect("signature").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        types,
        [
            (
                "Store".to_owned(),
                "src/store.ts#L1-L3".to_owned(),
                "export class Store {\n  find(id: string): Order { .. }\n}".to_owned()
            ),
            (
                "Ctl".to_owned(),
                "src/ctl.ts#L2-L8".to_owned(),
                "export class Ctl {\n  list() { .. }\n  other() { .. }\n}".to_owned()
            ),
        ],
        "in the files' order, spelled under the dialect's class syntax"
    );
    assert_eq!(survey.types[0].synopsis.as_deref(), Some("exported class"));

    // the endpoint claims, and the join
    let endpoints: Vec<[Option<&str>; 4]> = survey
        .endpoints
        .iter()
        .map(|claim| {
            assert_eq!(claim.kind, ClaimKind::Endpoint);
            [
                claim.id.as_deref(),
                claim.path.as_deref(),
                claim.synopsis.as_deref(),
                claim.extras["route"].as_str(),
            ]
        })
        .collect();
    assert_eq!(
        endpoints,
        [[
            Some("orders"),
            Some("src/routes/orders.ts#L3"),
            Some("GET /orders"),
            Some("GET /orders")
        ]],
        "one per routed surface, under the surface's id"
    );
    assert_eq!(
        survey.endpoints[0].trigger().expect("a trigger").expect("in the grammar"),
        Trigger::http("GET /orders").expect("in the grammar")
    );

    let evidence: Evidence = serde_json::from_str(
        r#"{"claims":[
            {"kind":"requirement","id":"orders.list","statement":"Orders are listed."},
            {"kind":"endpoint","id":"orders","route":"GET /v9/orders"},
            {"kind":"contract","id":"orders.page","content":"| Page size | 50 |","requirements":["orders.list"]},
            {"kind":"type","name":"Gone","signature":"class Gone {}"}
        ]}"#,
    )
    .expect("evidence");
    let joined = survey.join(evidence);
    let kinds: Vec<(ClaimKind, Option<&str>)> =
        joined.claims.iter().map(|claim| (claim.kind, claim.id.as_deref())).collect();
    assert_eq!(
        kinds,
        [
            (ClaimKind::Requirement, Some("orders.list")),
            (ClaimKind::Contract, Some("orders.page")),
            (ClaimKind::Type, None),
            (ClaimKind::Type, None),
            (ClaimKind::Endpoint, Some("orders")),
        ],
        "the model's type and endpoint claims give way to the code's; its contract stands"
    );
    assert_eq!(joined.claims[4].extras["route"], "GET /orders");
    assert!(joined.findings().is_empty(), "{:?}", joined.findings());
    model.assert_exhausted();
}

// The facts say how the bootstrap runs, in the words of its `Runs`, and the
// `start` surface's note says the same; a tree with none says so and names
// no `start`.
#[tokio::test]
async fn bootstrap_runs() {
    for (runs, said, how) in [
        (
            BootstrapSpec::Script {
                name: "svc".to_owned(),
                function: "main".to_owned(),
            },
            "the console script `svc` calls its `main()`",
            "run by the console script `svc`, which calls `main()`",
        ),
        (
            BootstrapSpec::Guard,
            "it runs under its `__main__` guard",
            "run under its `__main__` guard",
        ),
    ] {
        let scenario = service(false, Some(runs));
        let model = ScriptedModel::answering([BOTH]);

        let survey = run(&model, &scenario).await.survey();

        let user = &model.seen()[0].messages[0];
        let sentence = format!("is `src/main.ts`: {said}. It is the caller's `start` surface");
        assert!(user.contains(&sentence), "{sentence}\n---\n{user}");
        assert_eq!(survey.seams[0].stems, ["start", "orders", "items"]);
        let note = format!("stem `start`: the process bootstrap, {how}: claimed for what");
        assert!(survey.seams[0].text.contains(&note), "{note}\n---\n{}", survey.seams[0].text);
        model.assert_exhausted();
    }

    let scenario = service(false, None);
    let model = ScriptedModel::answering([
        r#"{"surfaces":[],"unreached":["src/main.ts","src/routes/orders.ts","src/ctl.ts"]}"#,
    ]);

    let survey = run(&model, &scenario).await.survey();

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "No bootstrap runs at load: no module the manifest names, and no conventional entry \
             the tree holds, runs anything when loaded. The surfaces are what the tree exposes \
             without one — what its entry modules export for a caller, or what a convention of \
             the framework it uses makes reachable: a module a setting, a file path, or a \
             directory names; a handler an export names."
        ),
        "{user}"
    );
    assert_eq!(survey.seams.len(), 1);
    let seam = &survey.seams[0];
    assert_eq!(seam.stems, ["svc"], "the manifest's name is the one stem");
    assert_eq!(
        seam.text.split("\n\n").next(),
        Some(
            format!(
                "{NO_SURFACE} The modules below are the whole source, mined under the one stem \
                 `svc`: lead every `requirement` and `criterion` id with it, and name each \
                 behaviour for the export that exhibits it."
            )
            .as_str()
        )
    );
    assert_eq!(seam.anchors, [] as [String; 0], "a tree with no surface has no anchors");
    assert_eq!(
        files(&survey, 0),
        [
            "src/config.ts",
            "src/ctl.ts",
            "src/data.ts",
            "data/small.json",
            "src/jobs/nightly.ts",
            "src/main.ts",
            "src/routes/orders.ts",
            "src/store.ts",
            "data/big.json",
            "tests/orders.test.ts",
            "tests/loose.test.ts",
        ]
    );
    model.assert_exhausted();
}

// An answer leading a surface with `start`, or leaving a module the facts
// locate a surface in neither reached nor `unreached`, comes back with both
// findings for one correction round; the corrected answer is accepted.
#[tokio::test]
async fn check_round() {
    let scenario = service(false, Some(BootstrapSpec::Load));
    let model = ScriptedModel::answering([
        r#"{"surfaces":[{"name":"orders","anchor":"src/routes/orders.ts#L3","stem":"start"}]}"#,
        BOTH,
    ]);

    let survey = run(&model, &scenario).await.survey();

    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 2);
    let correction = exchanges[0].outcome.as_ref().expect_err("the first answer is refused");
    for finding in [
        "- surface `orders`: `start` is the bootstrap's stem, which the caller names itself; give \
         the surface the stem of what a caller does through it",
        "- one module the facts list a registration or declaration in is reached by no surface \
         you named and not listed under `unreached`: `src/ctl.ts`; where a caller outside the \
         process reaches what is registered there — a route, a command, a task — name that \
         surface, anchored at the registration or the decorated declaration, so the caller \
         follows its imports to the module; otherwise list it under `unreached` — a plugin, a \
         hook, a signal receiver, a helper is no surface, and none is invented to cover a module",
    ] {
        assert!(correction.contains(finding), "{finding}\n---\n{correction}");
    }
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the corrected answer is accepted");
    assert_eq!(survey.seams[0].stems, ["start", "orders", "items"]);
    model.assert_exhausted();
}

// The bootstrap reaches a module the facts locate a surface in; an answer
// naming no surface there is sent back for it all the same, while the
// bootstrap's own module, which `start` mines, is asked after by no finding.
#[tokio::test]
async fn check_under_bootstrap() {
    let scenario = service(false, Some(BootstrapSpec::Load));
    let model = ScriptedModel::answering([r#"{"surfaces":[],"unreached":["src/ctl.ts"]}"#, BOTH]);

    let survey = run(&model, &scenario).await.survey();

    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 2);
    let correction = exchanges[0].outcome.as_ref().expect_err("the first answer is refused");
    assert!(
        correction.contains(
            "- one module the facts list a registration or declaration in is reached by no \
             surface you named and not listed under `unreached`: `src/routes/orders.ts`;"
        ),
        "{correction}"
    );
    assert!(!correction.contains("`src/main.ts`"), "the bootstrap is `start`'s: {correction}");
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the corrected answer is accepted");
    assert_eq!(survey.seams[0].stems, ["start", "orders", "items"]);
    model.assert_exhausted();
}

// A tree with a bootstrap whose survey names no surface is cut as one with
// none: whole under the fallback stem within the budget, by directory past
// it, so the modules the bootstrap never reaches are mined all the same, and
// no `start` stands alone.
#[tokio::test]
async fn bootstrap_unsurfaced() {
    const NONE: &str = r#"{"surfaces":[],"unreached":["src/routes/orders.ts","src/ctl.ts"]}"#;
    let scenario = service(false, Some(BootstrapSpec::Load));
    let model = ScriptedModel::answering([NONE]);

    let survey = run(&model, &scenario).await.survey();

    assert_eq!(survey.seams.len(), 1);
    assert_eq!(survey.seams[0].stems, ["svc"], "no `start`: the manifest's name is the stem");
    assert!(survey.seams[0].text.starts_with(NO_SURFACE), "{}", survey.seams[0].text);
    assert_eq!(survey.seams[0].anchors, [] as [String; 0]);
    model.assert_exhausted();

    let scenario = service(true, Some(BootstrapSpec::Load));
    let model = ScriptedModel::answering([NONE]);

    let survey = run(&model, &scenario).await.survey();

    let stems: Vec<&[String]> = survey.seams.iter().map(|seam| seam.stems.as_slice()).collect();
    assert_eq!(stems, [["jobs"], ["routes"]], "by directory, not by `start` alone");
    for module in ["src/ctl.ts", "src/data.ts", "src/jobs/nightly.ts"] {
        assert!(
            files(&survey, 0).contains(&module),
            "{module} lies outside the bootstrap's reach and is mined: {:?}",
            files(&survey, 0)
        );
    }
    model.assert_exhausted();
}

// A registering decorator on a class locates its module as one on a method
// does: an answer that neither names a surface there nor lists the module
// is sent back for it.
#[tokio::test]
async fn check_class_decorator() {
    let scenario = fixed_workspace(
        "svc",
        None,
        vec![file("src/index.ts", pad(2)), file("src/jobs/nightly.ts", pad(6))],
        SeamsTreeKind::ClassDecorator,
    );
    let model = ScriptedModel::answering([
        r#"{"surfaces":[]}"#,
        r#"{"surfaces":[],"unreached":["src/jobs/nightly.ts"]}"#,
    ]);

    run(&model, &scenario).await.survey();

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "- `src/jobs/nightly.ts#L2-L6` — `@Processor(\"nightly\")` on class `Nightly`, \
             through `@nestjs/bull`"
        ),
        "{user}"
    );
    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 2);
    let correction = exchanges[0].outcome.as_ref().expect_err("the first answer is refused");
    assert!(
        correction.contains(
            "- one module the facts list a registration or declaration in is reached by no \
             surface you named and not listed under `unreached`: `src/jobs/nightly.ts`;"
        ),
        "{correction}"
    );
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the corrected answer is accepted");
    model.assert_exhausted();
}

// An entry's exports are listed by what they declare: a class declaring data
// alone is left out under the name it is exported as, where that differs
// from the binding's.
#[tokio::test]
async fn exports_declared() {
    let scenario = fixed_workspace(
        "svc",
        None,
        vec![file("src/index.ts", pad(5))],
        SeamsTreeKind::ExportsDeclared,
    );
    let model = ScriptedModel::answering([r#"{"surfaces":[]}"#]);

    run(&model, &scenario).await.survey();

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains("- `src/index.ts` exports `run` (function) L1, `Entity` (class) L5\n"),
        "{user}"
    );
    assert!(!user.contains("OrderDto"), "a data class is not an export to call: {user}");
    model.assert_exhausted();
}

// A tree past the budget is one seam per stem over what its surfaces reach;
// the seam whose modules import what no module answers places the importer's
// own directory after its closure — nothing beneath it — and says so, and
// each test follows the seams whose files it imports.
#[tokio::test]
async fn by_stem_widened() {
    let scenario = service(true, Some(BootstrapSpec::Load));
    let model = ScriptedModel::answering([BOTH]);

    let survey = run(&model, &scenario).await.survey();

    assert_eq!(survey.seams.len(), 3);
    let stems: Vec<&[String]> = survey.seams.iter().map(|seam| seam.stems.as_slice()).collect();
    assert_eq!(stems, [["start"], ["orders"], ["items"]]);
    assert_eq!(
        files(&survey, 0),
        [
            "src/main.ts",
            "src/routes/orders.ts",
            "src/config.ts",
            "tests/orders.test.ts",
            "tests/loose.test.ts"
        ],
        "the bootstrap's closure stops at the other surfaces' entries"
    );
    assert_eq!(
        files(&survey, 1),
        ["src/routes/orders.ts", "src/store.ts", "tests/orders.test.ts", "tests/loose.test.ts"]
    );
    assert_eq!(
        files(&survey, 2),
        [
            "src/ctl.ts",
            "src/config.ts",
            "src/data.ts",
            "data/small.json",
            "src/main.ts",
            "src/store.ts",
            "data/big.json",
            "tests/loose.test.ts",
        ],
        "widened to the rest of `src` in path order, and followed by the test importing none"
    );
    assert!(
        survey.seams[1].text.starts_with(
            "This call mines the surface under the stem `orders` alone:\n\n- Surface `GET \
             /orders` — entry `src/routes/orders.ts` — stem `orders`: registered L3; through \
             `express`; id `orders`; reaches `src/store.ts`.\n\nThe files below are what it \
             reaches from its entry, the entry first."
        ),
        "{}",
        survey.seams[1].text
    );
    assert!(
        !survey.seams[1].text.contains("could not follow"),
        "every import of the orders seam was followed: {}",
        survey.seams[1].text
    );
    assert!(
        survey.seams[2].text.contains(
            "The caller could not follow every import: `@alias/x` from `src/ctl.ts` names no \
             module of the tree. What these name is in none of the lists above. The modules after \
             the closure are the rest of `src`, placed so what these name is still within reach; \
             read them for that alone."
        ),
        "{}",
        survey.seams[2].text
    );
    assert_eq!(&survey.seams[2].anchors[0], "src/ctl.ts#L3-L5");
    assert!(
        !survey.seams[1].anchors.iter().any(|anchor| anchor.starts_with("src/ctl.ts")),
        "a seam's anchors are its own files': {:?}",
        survey.seams[1].anchors
    );
    let lexicons: Vec<&Lexicon> = survey.seams.iter().map(|seam| &seam.lexicon).collect();
    assert_eq!(
        lexicons,
        [&Lexicon::default(), &Lexicon::default(), &Lexicon::with(["nestjs"])],
        "a seam's lexicon is its own modules' packages'"
    );
    let types: Vec<&str> =
        survey.types.iter().map(|claim| claim.extras["name"].as_str().expect("name")).collect();
    assert_eq!(types, ["Store", "Ctl"]);
    model.assert_exhausted();
}

// A seam widened past a load by a computed name places the directory the
// load spells, and the loader's own where it spells none, each named in the
// brief beside the load; one widened from a module at the root places the
// root's own modules and says so.
#[tokio::test]
async fn by_stem_loaded() {
    let scenario = fixed_workspace(
        "svc",
        None,
        [
            ("main.ts", 10_003),
            ("index.ts", 2),
            ("src/api/x.ts", 2),
            ("src/jobs/loader.ts", 3),
            ("src/jobs/other.ts", 2),
            ("src/plugins/p.ts", 2),
        ]
        .into_iter()
        .map(|(path, lines)| file(path, pad(lines)))
        .collect(),
        SeamsTreeKind::ByStemLoaded,
    );
    let model = ScriptedModel::answering([r#"{"surfaces":[
        {"name":"run","anchor":"main.ts#L1","stem":"main"},
        {"name":"load","anchor":"src/jobs/loader.ts#L2","stem":"jobs"}
    ]}"#]);

    let survey = run(&model, &scenario).await.survey();

    assert_eq!(survey.seams.len(), 2);
    assert_eq!(files(&survey, 0), ["main.ts", "index.ts"], "the root's own modules");
    assert!(
        survey.seams[0].text.contains(
            "The caller could not follow every import: `./gone` from `main.ts` names no module of \
             the tree. What these name is in none of the lists above. The modules after the \
             closure are the rest of the root, placed so what these name is still within reach; \
             read them for that alone."
        ),
        "{}",
        survey.seams[0].text
    );
    assert_eq!(
        files(&survey, 1),
        ["src/jobs/loader.ts", "src/jobs/other.ts", "src/plugins/p.ts"],
        "the spelled directory and the loader's own, in path order"
    );
    assert!(
        survey.seams[1].text.contains(
            "The caller could not follow every import: `src/jobs/loader.ts` loads a module of \
             `src/plugins` by a computed name at L2; `src/jobs/loader.ts` loads a module by a \
             computed name at L3. What these name is in none of the lists above. The modules \
             after the closure are the rest of `src/jobs` and `src/plugins`, placed so what \
             these name is still within reach; read them for that alone."
        ),
        "{}",
        survey.seams[1].text
    );
    model.assert_exhausted();
}

// A tree past the budget with no surface is cut by top-level directory under
// each directory's name, the root's own modules joining the first.
#[tokio::test]
async fn by_directory() {
    let scenario = service(true, None);
    let model = ScriptedModel::answering([
        r#"{"surfaces":[],"unreached":["src/main.ts","src/routes/orders.ts","src/ctl.ts"]}"#,
    ]);

    let survey = run(&model, &scenario).await.survey();

    assert_eq!(survey.seams.len(), 2);
    assert_eq!(survey.seams[0].stems, ["jobs"]);
    assert_eq!(survey.seams[1].stems, ["routes"]);
    assert_eq!(
        files(&survey, 0),
        [
            "src/config.ts",
            "src/ctl.ts",
            "src/data.ts",
            "data/small.json",
            "src/main.ts",
            "src/store.ts",
            "src/jobs/nightly.ts",
            "data/big.json",
            "tests/loose.test.ts",
        ],
        "the root's own modules lead the first directory's"
    );
    assert_eq!(
        files(&survey, 1),
        ["src/routes/orders.ts", "tests/orders.test.ts", "tests/loose.test.ts"]
    );
    assert_eq!(
        survey.seams[0].text.split("\n\n").next(),
        Some(
            format!(
                "{NO_SURFACE} It is past the budget of one call and cut by directory: this call \
                 mines the 6 modules under `src/jobs/`, with the root's own modules alone, under \
                 the stem `jobs` — lead every `requirement` and `criterion` id with it. What \
                 another directory's modules do is another call's to claim, even where these \
                 import them."
            )
            .as_str()
        )
    );
    assert!(
        survey.seams[1].text.contains(
            "this call mines the module under `src/routes/` alone, under the stem `routes`"
        ),
        "{}",
        survey.seams[1].text
    );
    model.assert_exhausted();
}

// Under a dialect with barrels, a lone top-level package is cut beneath, as
// `src/` is, however many barrels declare it, and the stem falls back to the
// root directory's name where the manifest names none.
#[tokio::test]
async fn by_directory_package() {
    let scenario = fixed_workspace(
        "shop",
        Some("shop"),
        vec![
            file("manage.py", pad(2)),
            file("shop/__init__.py", pad(1)),
            file("shop/__init__.pyi", pad(1)),
            file("shop/api/views.py", pad(10_000).replace("//", "#")),
            file("shop/api/serializers.py", pad(2)),
            file("shop/jobs/run.py", pad(2)),
        ],
        SeamsTreeKind::ByDirectoryPackage,
    );
    let model = ScriptedModel::answering([r#"{"surfaces":[]}"#]);

    let survey = run(&model, &scenario).await.survey();

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains("The tree has no `pyproject.toml` or `setup.cfg` the parser could read."),
        "{user}"
    );
    assert_eq!(survey.seams.len(), 2);
    assert_eq!(survey.seams[0].stems, ["api"]);
    assert_eq!(
        files(&survey, 0),
        [
            "manage.py",
            "shop/__init__.py",
            "shop/__init__.pyi",
            "shop/api/serializers.py",
            "shop/api/views.py"
        ]
    );
    assert_eq!(survey.seams[1].stems, ["jobs"]);
    assert_eq!(files(&survey, 1), ["shop/jobs/run.py"]);
    assert!(
        survey.seams[0]
            .text
            .contains("under `shop/api/`, with the root's own modules alone, under the stem `api`"),
        "{}",
        survey.seams[0].text
    );
    model.assert_exhausted();
}

// A workspace of one module is within the budget however long the module,
// and an inline value is refused before any turn.
#[tokio::test]
async fn one_module_fits() {
    let project = scratch();
    project.write("main.ts", pad(10_000));
    let scenario = fixed_workspace("one", None, Vec::new(), SeamsTreeKind::OneModule);
    let model = ScriptedModel::answering([
        r#"{"surfaces":[{"name":"run","anchor":"main.ts#L1","stem":"run"}]}"#,
    ]);

    let survey = seams_in(&project, &scenario, model.clone()).await.survey();
    assert_eq!(survey.seams.len(), 1, "one module is one seam past the budget");
    assert_eq!(survey.seams[0].stems, ["run"]);
    assert_eq!(files(&survey, 0), ["main.ts"]);
    assert_eq!(survey.seams[0].anchors[0], "main.ts#L1");
    model.assert_exhausted();

    let inline_scenario = SeamsScenario {
        input: InputSpec::Value {
            name: "one".to_owned(),
            text: "export function run() {}".to_owned(),
        },
        ..scenario
    };
    let model = ScriptedModel::answering([] as [&str; 0]);
    let error = seams_in(&project, &inline_scenario, model.clone()).await.error();
    assert_eq!(error.code(), "server_error", "{error}");
    model.assert_exhausted();
}

// An exported class is an `enum` where the dialect's bases say so, and is
// spelled under the dialect's class syntax.
#[test]
fn types_by_dialect() {
    let mut m = module("shop/money.py", 4);
    m.0.classes = vec![class_decl(
        "Currency",
        "class Currency(Enum):",
        span(1, 4),
        vec![member("USD", MemberKind::Field, "USD = \"usd\"", line(2))],
    )];
    let mut empty = module("shop/empty.py", 1);
    empty.0.classes = vec![class_decl("Marker", "class Marker:", line(1), Vec::new())];

    let claims = emery_sdk::survey::types(&PYTHON, [&*m, &*empty], false);
    let rendered: Vec<(Option<String>, Option<String>, String)> = claims
        .iter()
        .map(|claim| {
            (
                claim.path.clone(),
                claim.synopsis.clone(),
                claim.extras["signature"].as_str().expect("signature").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        rendered,
        [
            (
                None,
                Some("exported enum".to_owned()),
                "class Currency(Enum):\n    USD = \"usd\"".to_owned()
            ),
            (None, Some("exported class".to_owned()), "class Marker:\n    ...".to_owned()),
        ],
        "unanchored for an inline value; a body with no member holds `...`"
    );
}

// A table of numbered rows between `head` and `tail`, the first past
// `TABLE_BYTES`.
fn long_table(head: &str, tail: &str) -> String {
    let mut rows = String::new();
    for n in 0.. {
        if head.len() + rows.len() + tail.len() > emery_sdk::survey::TABLE_BYTES {
            break;
        }
        let _ = writeln!(rows, "        {n},");
    }
    format!("{head}{rows}{tail}")
}

// A field with a table is spelled with it, its later lines re-indented under
// the syntax and its blank lines dropped; one past `TABLE_BYTES` is spelled
// by its signature alone, however few lines it runs to.
#[test]
fn types_with_tables() {
    let mut m = module("src/config.ts", 12);
    let mut zones =
        member("ZONES", MemberKind::Field, "static ZONES: { [key: string]: number }", span(2, 6));
    zones.table = Some(
        "static ZONES: { [key: string]: number } = {\n        EU: 3,\n\n        US: 1,\n    }"
            .to_owned(),
    );
    let mut long = member("LONG", MemberKind::Field, "static LONG: number[]", span(7, 11));
    long.table = Some(long_table("static LONG: number[] = [\n", "    ]"));
    m.0.classes = vec![class_decl(
        "Config",
        "export class Config",
        span(1, 12),
        vec![zones, long, member("name", MemberKind::Field, "name: string", line(12))],
    )];

    let claims = emery_sdk::survey::types(&TYPESCRIPT, [&*m], false);

    assert_eq!(
        claims[0].extras["signature"].as_str().expect("signature"),
        "export class Config {\n  static ZONES: { [key: string]: number } = {\n      EU: 3,\n      \
         US: 1,\n  };\n  static LONG: number[];\n  name: string;\n}"
    );
}

// An exported module-level value with a table is a `type` claim of its own,
// the declaration whole less its blank lines, a table of hundreds of rows
// among them; one the module does not export, one bound in a function, and
// one past `TABLE_BYTES` are none.
#[test]
fn types_constant_tables() {
    let mut m = module("src/rates.ts", 20);
    let mut rates = value("RATES", None, None, None, Init::Literal, span(1, 5));
    let mut hidden = value("DRAFT", None, None, None, Init::Literal, span(6, 8));
    let mut long = value("LONG", None, None, None, Init::Literal, span(9, 12));
    let mut local = value("LOCAL", None, None, None, Init::Literal, span(13, 15));
    let mut zones = value("ZONES", None, None, None, Init::Literal, span(16, 20));
    local.scope = Scope::Function(1);
    let zone_rows = (0..321).fold(String::new(), |mut rows, n| {
        let _ = writeln!(rows, "  {{ name: \"zone-{n}\", from: {n}0, to: {n}9 }},");
        rows
    });
    for (binding, table) in [
        (&mut rates, "const RATES = {\n  EU: 3,\n\n  US: 1,\n}".to_owned()),
        (&mut hidden, "const DRAFT = [1, 2]".to_owned()),
        (&mut long, long_table("const LONG = [\n", "]")),
        (&mut local, "const LOCAL = { a: 1 }".to_owned()),
        (&mut zones, format!("export const ZONES: readonly Zone[] = [\n{zone_rows}]")),
    ] {
        let BindingKind::Value { table: slot, .. } = &mut binding.kind else { unreachable!() };
        *slot = Some(table);
    }
    m.0.bindings = vec![rates, hidden, long, local, zones];
    m.0.exports = vec![
        export("RATES", ExportKind::Value, span(1, 5)),
        export("LONG", ExportKind::Value, span(9, 12)),
        export("LOCAL", ExportKind::Value, span(13, 15)),
        export("ZONES", ExportKind::Value, span(16, 20)),
    ];

    let claims = emery_sdk::survey::types(&TYPESCRIPT, [&*m], true);
    let rendered: Vec<(Option<String>, Option<String>, String)> = claims
        .iter()
        .map(|claim| {
            (
                claim.path.clone(),
                claim.synopsis.clone(),
                claim.extras["signature"].as_str().expect("signature").to_owned(),
            )
        })
        .collect();

    assert_eq!(
        rendered,
        [
            (
                Some("src/rates.ts#L1-L5".to_owned()),
                Some("exported table".to_owned()),
                "const RATES = {\n  EU: 3,\n  US: 1,\n}".to_owned()
            ),
            (
                Some("src/rates.ts#L16-L20".to_owned()),
                Some("exported table".to_owned()),
                format!("export const ZONES: readonly Zone[] = [\n{zone_rows}]")
            ),
        ]
    );
    assert_eq!(claims[0].extras["name"], "RATES");
    assert_eq!(claims[1].extras["name"], "ZONES");
    assert_eq!(rendered[1].2.lines().count(), 323, "every row of the table stands");
}

// An assignment onto a member of a constructed name, in the frame that binds it.
fn assignment(object: &str, member: &str, value: Assigned, frame: u32, at: u32) -> Assignment {
    Assignment {
        object: object.to_owned(),
        member: member.to_owned(),
        value,
        frames: vec![frame],
        lines: line(at),
    }
}

// A binding constructed in `frame` by the call at `call`: `const <name> = new <class>()`.
fn constructed(name: &str, class: &[&str], frame: u32, call: usize, at: u32) -> Binding {
    let mut binding = value(name, Some(class), Some(call), None, Init::Construction, line(at));
    binding.scope = Scope::Function(frame);
    binding
}

// A class a package provides, constructed and assigned members on, is a
// `type` claim spelling the class as assigned: each member annotated from
// its first value — the literal's kind under the dialect, the class a
// construction or a constructed binding names, `unknown` for the rest —
// anchored from the first assignment to the last, two frames constructing
// one class joined into one claim; a class the tree declares, a name no
// construction binds, and a member assigned through a path of two names are
// none of it.
#[test]
fn types_assigned() {
    let mut m = module("src/converter.ts", 30);
    m.0.imports = vec![
        from_package("VehicleEvent", "connector-common"),
        from_package("LocationData", "connector-common"),
        from_package("EventData", "connector-common"),
        from_module("TrainUpdate", "src/train-update.ts"),
    ];
    let constructing = |class: &str, at: u32| {
        let mut call = call(callee(class, &[]), Vec::new(), Use::Bound, line(at));
        call.constructs = true;
        call.frames = vec![1];
        call
    };
    m.0.calls = vec![
        constructing("VehicleEvent", 10),
        constructing("LocationData", 14),
        constructing("TrainUpdate", 20),
        constructing("VehicleEvent", 25),
    ];
    m.0.bindings = vec![
        function("convert", span(9, 23)),
        constructed("event", &["VehicleEvent"], 1, 0, 10),
        constructed("location", &["LocationData"], 1, 1, 14),
        constructed("update", &["TrainUpdate"], 1, 2, 20),
        function("replay", span(24, 30)),
        constructed("event", &["VehicleEvent"], 2, 3, 25),
    ];
    m.0.assignments = vec![
        assignment("event", "eventType", Assigned::Literal(Scalar::String), 1, 11),
        assignment("event", "receivedAt", Assigned::Other, 1, 12),
        assignment(
            "event",
            "eventData",
            Assigned::Construction(vec!["EventData".to_owned()]),
            1,
            13,
        ),
        assignment("location", "gpsAccuracy", Assigned::Literal(Scalar::Integer), 1, 15),
        assignment(
            "location",
            "latitude",
            Assigned::Read(vec!["station".to_owned(), "stop_lat".to_owned()]),
            1,
            16,
        ),
        assignment("location", "speed", Assigned::Literal(Scalar::Float), 1, 17),
        assignment("location", "gpsAccuracy", Assigned::Literal(Scalar::Float), 1, 18),
        assignment("event", "locationData", Assigned::Read(vec!["location".to_owned()]), 1, 19),
        assignment("update", "label", Assigned::Literal(Scalar::String), 1, 21),
        assignment("config", "debug", Assigned::Literal(Scalar::Boolean), 1, 22),
        assignment("event", "replayed", Assigned::Literal(Scalar::Boolean), 2, 26),
    ];

    let claims = emery_sdk::survey::types(&TYPESCRIPT, [&*m], true);
    let rendered: Vec<(Option<String>, Option<String>, String)> = claims
        .iter()
        .map(|claim| {
            (
                claim.path.clone(),
                claim.synopsis.clone(),
                claim.extras["signature"].as_str().expect("signature").to_owned(),
            )
        })
        .collect();

    assert_eq!(
        rendered,
        [
            (
                Some("src/converter.ts#L11-L26".to_owned()),
                Some("imported class, as assigned".to_owned()),
                "class VehicleEvent {\n  eventType: string;\n  receivedAt: unknown;\n  eventData: \
                 EventData;\n  locationData: LocationData;\n  replayed: boolean;\n}"
                    .to_owned()
            ),
            (
                Some("src/converter.ts#L15-L18".to_owned()),
                Some("imported class, as assigned".to_owned()),
                "class LocationData {\n  gpsAccuracy: number;\n  latitude: unknown;\n  speed: \
                 number;\n}"
                    .to_owned()
            ),
        ]
    );
    assert_eq!(claims[0].extras["name"], "VehicleEvent");
    assert_eq!(claims[1].extras["name"], "LocationData");

    let mut python = module("shop/convert.py", 5);
    python.0.imports = vec![from_package("Event", "connector")];
    python.0.calls = vec![constructing("Event", 2)];
    python.0.bindings =
        vec![function("convert", span(1, 5)), constructed("event", &["Event"], 1, 0, 2)];
    python.0.assignments =
        vec![assignment("event", "speed", Assigned::Literal(Scalar::Integer), 1, 3)];
    let claims = emery_sdk::survey::types(&PYTHON, [&*python], false);
    assert_eq!(
        claims[0].extras["signature"].as_str().expect("signature"),
        "class Event:\n    speed: int",
        "spelled under the dialect's class syntax and annotations"
    );
    assert_eq!(claims[0].path, None);
}

// One surface, named by the survey at the module's first line.
const HANDLING_SURVEY: &str =
    r#"{"surfaces":[{"name":"api","anchor":"app/api.py#L1","stem":"api"}]}"#;

// A call into the tree whose result is bound to a name is a step the method
// takes, as one for its effect alone or awaited is: into an imported
// function, on a local a tree class constructed, on a member of `self`. The
// construction that made the local only wires, a call on an untyped
// parameter leads nowhere the tree knows, a call passed on is a value in
// hand, and a module-level binding takes no step. A call through a package
// is anchored and listed whatever becomes of its value — the one on a cursor
// a `with` bound among them — and a bare call bound is kept off the list.
#[tokio::test]
async fn bound_steps() {
    let scenario = fixed_workspace(
        "svc",
        None,
        vec![file("app/api.py", "line\n".repeat(16)), file("app/services.py", "line\n".repeat(6))],
        SeamsTreeKind::Handling,
    );
    let model = ScriptedModel::answering([HANDLING_SURVEY]);

    let survey = run(&model, &scenario).await.survey();

    assert_eq!(survey.seams.len(), 1);
    let seam = &survey.seams[0];
    let at = |line: u32| seam.anchors.contains(&format!("app/api.py#L{line}"));
    assert!(at(6), "a call into an imported function, bound: {:?}", seam.anchors);
    assert!(at(8), "a call on a local a tree class constructed, bound: {:?}", seam.anchors);
    assert!(at(9), "a call on a member of `self`, bound: {:?}", seam.anchors);
    assert!(!at(7), "the construction that made the local only wires: {:?}", seam.anchors);
    assert!(!at(10), "a call on an untyped parameter leads nowhere: {:?}", seam.anchors);
    assert!(!at(11), "a call passed on is a value in hand: {:?}", seam.anchors);
    assert!(!at(16), "a module-level binding takes no step: {:?}", seam.anchors);
    for through in [12, 13, 14, 15] {
        assert!(at(through), "every call through a package is anchored: {:?}", seam.anchors);
    }
    for listed in [
        "- `requests:get` in `app/api.py` at L12",
        "- `psycopg2:connect` in `app/api.py` at L13",
        "- `psycopg2:cur.execute` in `app/api.py` at L15",
    ] {
        assert!(seam.text.contains(listed), "{listed}\n---\n{}", seam.text);
    }
    assert!(
        !seam.text.contains("`psycopg2:conn.cursor`"),
        "a bare call bound is kept off the list: {}",
        seam.text
    );
    model.assert_exhausted();
}

// The readiness service: a bootstrap mounting a router at `/health`, whose
// `GET /ready` handler is registered inline at L8-L14 beside a helper at
// L3-L6. The bootstrap's inline registrations share their boundary at L9.
fn ready(inline: bool, large: bool) -> SeamsScenario {
    SeamsScenario {
        adapter_id: "source:probe".to_owned(),
        input: InputSpec::Workspace(WorkspaceInput {
            name: "svc".to_owned(),
            subpath: None,
            files: vec![
                file("package.json", "{\"name\":\"svc\"}\n"),
                file("src/server.ts", pad(10)),
                file("src/routes/health.ts", pad(16)),
            ],
        }),
        tree: SeamsTree::Ready { inline, large },
    }
}

// The survey names `GET /ready` at its registration's first line alone.
const READY: &str = r#"{"surfaces":[
    {"name":"GET /ready","anchor":"src/routes/health.ts#L8","stem":"health"}
]}"#;

fn claims(claims: &[(&str, &str)]) -> String {
    let listed: Vec<String> = claims
        .iter()
        .map(|(id, path)| {
            format!(
                r#"{{"kind":"requirement","id":"{id}","path":"{path}","statement":"The service answers."}}"#
            )
        })
        .collect();
    format!(r#"{{"claims":[{}]}}"#, listed.join(","))
}

fn joined(evidence: &Evidence) -> Vec<(ClaimKind, Option<&str>, Option<&str>)> {
    evidence
        .claims
        .iter()
        .map(|claim| (claim.kind, claim.id.as_deref(), claim.path.as_deref()))
        .collect()
}

// A `start` requirement citing lines nested in a mounted route's handler is
// that route's to state, though the survey anchored the route at its first
// line alone: the finding names the registration whole, and no anchor to
// move to. The corrected answer keeps the route's own claim and what start
// states beside the handler: a citation partly outside it, one adjacent to
// it, and one in the helper it calls. The code's endpoint joins once.
#[tokio::test]
async fn handler_cited() {
    let rejected = claims(&[("start.ready", "src/routes/health.ts#L10-L12")]);
    let corrected = claims(&[
        ("health.ready", "src/routes/health.ts#L10-L12"),
        ("start.ready-window", "src/routes/health.ts#L6-L9"),
        ("start.router", "src/routes/health.ts#L15-L16"),
        ("start.probe-timeout", "src/routes/health.ts#L3-L6"),
        ("start.body-limit", "src/server.ts#L3"),
    ]);
    let model = ScriptedModel::answering([READY, &rejected, &corrected]);

    let evidence = mined(&ready(false, false), model.clone()).await.evidence();

    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 3, "the survey, one rejection, one acceptance");
    let correction = exchanges[1].outcome.as_ref().expect_err("the startup claim is refused");
    assert!(
        correction.contains(
            "- claim 0: path `src/routes/health.ts#L10-L12` lies wholly within the registration \
             of `health` at `src/routes/health.ts#L8-L14`, whose own claims state what it does; \
             anchor `start.ready` where its own behaviour is decided, or leave it out"
        ),
        "{correction}"
    );
    assert!(!correction.contains("it names"), "no other anchor is offered: {correction}");
    assert_eq!(exchanges[2].outcome, Ok(String::new()));
    assert_eq!(
        joined(&evidence),
        [
            (ClaimKind::Requirement, Some("health.ready"), Some("src/routes/health.ts#L10-L12")),
            (
                ClaimKind::Requirement,
                Some("start.ready-window"),
                Some("src/routes/health.ts#L6-L9")
            ),
            (ClaimKind::Requirement, Some("start.router"), Some("src/routes/health.ts#L15-L16")),
            (
                ClaimKind::Requirement,
                Some("start.probe-timeout"),
                Some("src/routes/health.ts#L3-L6")
            ),
            (ClaimKind::Requirement, Some("start.body-limit"), Some("src/server.ts#L3")),
            (ClaimKind::Endpoint, Some("health"), Some("src/routes/health.ts#L8-L14")),
        ]
    );
    model.assert_exhausted();
}

// A route the bootstrap registers inline is that route's too, though its
// lines lie in the bootstrap's own module; the rest of that module stays
// start's.
#[tokio::test]
async fn handler_cited_inline() {
    const BOTH_READY: &str = r#"{"surfaces":[
        {"name":"GET /ready","anchor":"src/routes/health.ts#L8","stem":"health"},
        {"name":"GET /live","anchor":"src/server.ts#L6","stem":"live"}
    ]}"#;
    let rejected = claims(&[("start.live", "src/server.ts#L7")]);
    let corrected =
        claims(&[("live.answer", "src/server.ts#L7"), ("start.body-limit", "src/server.ts#L3")]);
    let model = ScriptedModel::answering([BOTH_READY, &rejected, &corrected]);

    let evidence = mined(&ready(true, false), model.clone()).await.evidence();

    let exchanges = model.exchanges();
    let correction = exchanges[1].outcome.as_ref().expect_err("the startup claim is refused");
    assert!(
        correction.contains(
            "- claim 0: path `src/server.ts#L7` lies wholly within the registration of `live` at \
             `src/server.ts#L6-L9`"
        ),
        "{correction}"
    );
    assert_eq!(
        joined(&evidence),
        [
            (ClaimKind::Requirement, Some("live.answer"), Some("src/server.ts#L7")),
            (ClaimKind::Requirement, Some("start.body-limit"), Some("src/server.ts#L3")),
            (ClaimKind::Endpoint, Some("health"), Some("src/routes/health.ts#L8-L14")),
            (ClaimKind::Endpoint, Some("live"), Some("src/server.ts#L6-L9")),
        ]
    );
    model.assert_exhausted();
}

// Cut by stem, the startup seam reaches the mounted module and is held the
// same way; the route's own seam is not.
#[tokio::test]
async fn handler_cited_by_stem() {
    let rejected = claims(&[
        ("start.ready", "src/routes/health.ts#L10-L12"),
        ("start.status", "src/routes/health.ts#L11"),
    ]);
    let corrected = claims(&[("start.probe-timeout", "src/routes/health.ts#L3-L6")]);
    let route = claims(&[("health.ready", "src/routes/health.ts#L10-L12")]);
    let model = ByFile::default()
        .file("src/big.ts", file_answers([READY]))
        .file("start", file_answers([rejected.as_str(), corrected.as_str()]))
        .file("health", file_answers([route.as_str()]));

    let evidence = mined(&ready(false, true), model.clone()).await.evidence();

    let correction = model.model("start").exchanges()[0]
        .outcome
        .clone()
        .expect_err("the startup claim is refused");
    assert!(
        correction.contains(
            "lies wholly within the registration of `health` at `src/routes/health.ts#L8-L14`"
        ),
        "{correction}"
    );
    assert!(correction.contains("`src/routes/health.ts#L11` lies wholly within"), "{correction}");
    assert!(!correction.contains("it names"), "no other anchor is offered: {correction}");
    assert_eq!(model.model("health").exchanges().len(), 1, "the route's claim stands");
    assert_eq!(
        joined(&evidence),
        [
            (
                ClaimKind::Requirement,
                Some("start.probe-timeout"),
                Some("src/routes/health.ts#L3-L6")
            ),
            (ClaimKind::Requirement, Some("health.ready"), Some("src/routes/health.ts#L10-L12")),
            (ClaimKind::Endpoint, Some("health"), Some("src/routes/health.ts#L8-L14")),
        ]
    );
    model.assert_exhausted();
}

// Two registrations share L9. Either stem may cite it, but startup may not.
#[tokio::test]
async fn shared_registration_line() {
    const SHARED: &str = r#"{"surfaces":[
        {"name":"GET /ready","anchor":"src/routes/health.ts#L8","stem":"health"},
        {"name":"GET /live","anchor":"src/server.ts#L6","stem":"live"},
        {"name":"GET /ping","anchor":"src/server.ts#L9","stem":"ping"}
    ]}"#;
    let model = ByFile::default()
        .file("src/big.ts", file_answers([SHARED]))
        .file(
            "start",
            file_answers([
                claims(&[("start.ping", "src/server.ts#L9")]),
                claims(&[("start.listen", "src/server.ts#L3")]),
            ]),
        )
        .file("health", file_answers([claims(&[("health.ready", "src/routes/health.ts#L10")])]))
        .file("live", file_answers([claims(&[("live.answer", "src/server.ts#L9")])]))
        .file("ping", file_answers([claims(&[("ping.answer", "src/server.ts#L9")])]));

    let evidence = mined(&ready(true, true), model.clone()).await.evidence();
    let exchanges = model.model("start").exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("neither owner is startup");
    assert!(correction.contains("`live` at `src/server.ts#L6-L9`"), "{correction}");
    assert!(correction.contains("`ping` at `src/server.ts#L9-L10`"), "{correction}");
    assert_eq!(
        joined(&evidence),
        [
            (ClaimKind::Requirement, Some("start.listen"), Some("src/server.ts#L3")),
            (ClaimKind::Requirement, Some("health.ready"), Some("src/routes/health.ts#L10")),
            (ClaimKind::Requirement, Some("live.answer"), Some("src/server.ts#L9")),
            (ClaimKind::Requirement, Some("ping.answer"), Some("src/server.ts#L9")),
            (ClaimKind::Endpoint, Some("health"), Some("src/routes/health.ts#L8-L14")),
            (ClaimKind::Endpoint, Some("live"), Some("src/server.ts#L6-L9")),
            (ClaimKind::Endpoint, Some("ping"), Some("src/server.ts#L9-L10")),
        ]
    );
    model.assert_exhausted();
}

// The decorator in ctl.ts carries no trigger, so it reserves no lines.
#[tokio::test]
async fn surveyed_claims() {
    let model = ScriptedModel::answering([
        BOTH,
        &claims(&[("items.list", "src/routes/orders.ts#L3")]),
        r#"{"claims":[
        {"kind":"requirement","id":"orders.list","path":"src/routes/orders.ts#L3","statement":"The service lists orders."},
        {"kind":"requirement","id":"start.guard","path":"src/ctl.ts#L4","statement":"The service checks access."},
        {"kind":"endpoint","id":"orders","route":"GET /invented"},
        {"kind":"type","name":"Gone","signature":"class Gone {}"}
    ]}"#,
    ]);
    let evidence =
        mined(&service(false, Some(BootstrapSpec::Load)), model.clone()).await.evidence();
    let exchanges = model.exchanges();
    let correction = exchanges[1].outcome.as_ref().expect_err("items is not the owner");
    assert!(correction.contains("`orders` at `src/routes/orders.ts#L3`"), "{correction}");
    assert_eq!(
        joined(&evidence),
        [
            (ClaimKind::Requirement, Some("orders.list"), Some("src/routes/orders.ts#L3")),
            (ClaimKind::Requirement, Some("start.guard"), Some("src/ctl.ts#L4")),
            (ClaimKind::Type, None, Some("src/store.ts#L1-L3")),
            (ClaimKind::Type, None, Some("src/ctl.ts#L2-L8")),
            (ClaimKind::Endpoint, Some("orders"), Some("src/routes/orders.ts#L3")),
        ]
    );
    assert_eq!(evidence.claims[4].extras["route"], "GET /orders");
    model.assert_exhausted();
}

#[tokio::test]
async fn no_endpoints() {
    let mut scenario = fixed_workspace(
        "svc",
        None,
        vec![file("src/index.ts", pad(5))],
        SeamsTreeKind::ExportsDeclared,
    );
    let model = ScriptedModel::answering([
        r#"{"surfaces":[{"name":"run","anchor":"src/index.ts#L1","stem":"run"}]}"#,
        &claims(&[("run.task", "src/index.ts#L1")]),
    ]);
    let evidence = mined(&scenario, model.clone()).await.evidence();
    assert_eq!(
        joined(&evidence),
        [
            (ClaimKind::Requirement, Some("run.task"), Some("src/index.ts#L1")),
            (ClaimKind::Type, None, Some("src/index.ts#L2-L3")),
            (ClaimKind::Type, None, Some("src/index.ts#L4-L5")),
        ]
    );
    model.assert_exhausted();

    scenario.input = InputSpec::Value {
        name: "svc".to_owned(),
        text: "export function run() {}\nexport class Dto extends TypedDict {\n}\nexport class Plain {\n}".to_owned(),
    };
    let model = ScriptedModel::answering([
        r#"{"claims":[{"kind":"requirement","id":"run.task","statement":"The service runs a task."}]}"#,
    ]);
    let evidence = mined(&scenario, model.clone()).await.evidence();
    assert_eq!(
        joined(&evidence),
        [
            (ClaimKind::Requirement, Some("run.task"), None),
            (ClaimKind::Type, None, None),
            (ClaimKind::Type, None, None),
        ]
    );
    model.assert_exhausted();
}

// An answer still citing the route's lines when the rounds run out refuses
// the source, its finding last.
#[tokio::test]
async fn handler_cited_spent() {
    let rejected = claims(&[("start.ready", "src/routes/health.ts#L10-L12")]);
    let model = ScriptedModel::answering([READY, &rejected]);

    let error = mined(&ready(false, false), model.clone()).await.error();

    assert_eq!(error.kind(), ErrorKind::BadRequest, "{error}");
    assert_eq!(error.code(), "exhausted");
    assert!(
        error.description().contains("lies wholly within the registration of `health`"),
        "{error}"
    );
    model.assert_exhausted();
}
