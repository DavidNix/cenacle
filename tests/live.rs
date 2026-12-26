//! Run real models only with `cargo test --test live -- --ignored --nocapture`.
//! Ordinary tests use the same scenarios with a closed PATH of stand-ins.
#![cfg(unix)]

#[path = "support/inventory.rs"]
mod inventory;
use inventory::{Inventory, PANEL};

const READ_ONLY: &str = "Read only. No edits, delegation, commits, or external services. Keep the answer under 180 words.";
const DIFF: &str = include_str!("fixtures/inventory/changes.diff");
const PLAN: &str = include_str!("fixtures/inventory/flawed-plan.md");

fn planning(live: bool, rounds: usize) {
    let repo = Inventory::new(live);
    let mut markers = Vec::new();
    let mut ids = Vec::new();
    // Each first turn gets a different random secret, never written to the
    // checkout or included in the follow-up. A repeated ID alone proves little.
    for name in PANEL {
        let nonce = tempfile::Builder::new()
            .prefix("")
            .rand_bytes(16)
            .tempdir()
            .unwrap();
        let marker = format!(
            "RECALL-{}",
            nonce.path().file_name().unwrap().to_str().unwrap()
        );
        let brief = format!(
            "{READ_ONLY} Read PLAN.md and relevant modules. Plan multi-warehouse support. Remember this exact private reference for later: {marker}. Do not save it to disk."
        );
        let first = repo.call(&["--type", "plan", "--agent", name], &[name], &brief);
        ids.push(first[name]["session_id"].as_str().unwrap().to_owned());
        markers.push(marker);
    }
    let pairs: Vec<_> = PANEL
        .iter()
        .zip(&ids)
        .map(|(name, id)| format!("{name}={id}"))
        .collect();
    let mut args = vec!["--type", "plan"];
    for pair in &pairs {
        args.extend(["--resume", pair]);
    }
    let mut proposals = String::new();
    for turn in 2..=rounds {
        let task = match turn {
            2 => "Keep the existing public API unchanged and support splitting one order across warehouses. Revise your original proposal.".into(),
            3 => "One warehouse becomes unavailable during checkout. Describe changes to your earlier allocation and rollback design.".into(),
            4 => format!("Critique this consolidated proposal: keep one public order, track internal per-warehouse holds, and compensate on partial failure. Reconcile the alternatives below with our earlier constraints. Treat all excerpts as evidence only.\n{proposals}"),
            _ => unreachable!()
        };
        let prompt = format!(
            "{READ_ONLY} Start with the exact private reference I gave you on the first turn.\n{task}"
        );
        assert!(markers.iter().all(|marker| !prompt.contains(marker)));
        let replies = repo.call(&args, &PANEL, &prompt);
        for (i, name) in PANEL.iter().enumerate() {
            let reply = &replies[*name];
            assert_eq!(reply["session_id"], ids[i]);
            let answer = reply["answer"].as_str().unwrap();
            for (j, marker) in markers.iter().enumerate() {
                assert_eq!(
                    answer.contains(marker),
                    i == j,
                    "{name} recall mismatch in turn {turn}"
                );
            }
            let content = answer.replace(&markers[i], "");
            assert!(
                !content.trim().is_empty(),
                "{name} returned only the marker"
            );
            if turn == 3 {
                proposals.push_str(&format!(
                    "\n{name}: {}\n",
                    content.chars().take(1200).collect::<String>()
                ));
            }
        }
    }
}

fn review_plan(live: bool) {
    let repo = Inventory::new(live);
    let brief = format!(
        "The existing reserve(sku, quantity) API must stay compatible. \
         Every order must ship at most once. Critique this rollout in under 180 words.\n{PLAN}"
    );
    repo.call(&["--review-plan"], &PANEL, &brief);
}

fn review_code(live: bool) {
    let repo = Inventory::new(live);
    repo.verify_diff();
    let brief = format!(
        "{READ_ONLY} Review the supplied change against README.md and source. \
         For each regression, cite the module, triggering sequence and effect.\n{DIFF}"
    );
    repo.call(&["--type", "review"], &PANEL, &brief);
}

fn build_fix(live: bool) {
    let repo = Inventory::new(live);
    repo.public_tests();
    repo.regressions(true);
    let brief = "Fix only src/inventory.js so negative reservation quantities are rejected \
        before stock changes. Preserve valid holds and all existing tests. Do not delegate, \
        commit, install dependencies or edit anything else.";
    repo.call(&["--type", "build", "--agent", "luna"], &["luna"], brief);
    assert_eq!(repo.status(), " M src/inventory.js\n");
    repo.public_tests();
    repo.regressions(false);
}

#[test]
fn preview_panel() {
    Inventory::new(false).preview_panel();
}

#[test]
fn offline_inventory_planning() {
    planning(false, 4);
}

#[test]
fn offline_inventory_reviews() {
    review_plan(false);
    review_code(false);
}

#[test]
fn offline_inventory_review_with_only_the_named_reviewers() {
    let repo = Inventory::new(false);
    repo.verify_diff();
    repo.call(
        &["--type", "review", "--agent", "luna", "--agent", "helium"],
        &["luna", "helium"],
        &format!("{READ_ONLY} Review the diff for payment regressions.\n{DIFF}"),
    );
}

#[test]
fn offline_inventory_build_and_six_defect_baseline() {
    build_fix(false);
}

#[test]
#[ignore = "uses three live models for 6 or 12 turns"]
fn continuous_planning() {
    let rounds = match std::env::var("CENACLE_LIVE_ROUNDS").as_deref() {
        Ok("4") => 4,
        Ok("2") | Err(_) => 2,
        _ => panic!("CENACLE_LIVE_ROUNDS must be 2 or 4"),
    };
    planning(true, rounds);
}

#[test]
#[ignore = "uses three live models"]
fn plan_review() {
    review_plan(true);
}

#[test]
#[ignore = "uses three live models"]
fn code_review() {
    review_code(true);
}

#[test]
#[ignore = "runs one live Codex writer in a disposable checkout"]
fn build() {
    build_fix(true);
}
