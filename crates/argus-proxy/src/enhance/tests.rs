use super::*;

#[test]
fn filler_and_greetings_go_and_code_stays() {
    assert_eq!(
        clean("okay thank you! can you fix the login bug please"),
        "Fix the login bug"
    );
    assert_eq!(
        clean("hi, so please explain `please_retry()` thanks!!"),
        "Explain `please_retry()`"
    );
    assert_eq!(
        clean("great!!! now add tests for parser.rs, isn't it?"),
        "Add tests for parser.rs"
    );
    let code = "fix this:\n```\nprint(\"thank you\")\n```";
    assert_eq!(clean(code), "Fix this:\n```\nprint(\"thank you\")\n```");
    // A word that only starts like a polite one is kept.
    assert_eq!(clean("okayish results from nowhere"), "Okayish results from nowhere");
    assert_eq!(clean("hello"), "");
    // An identifier keeps its case; "right!" and a closing "okay" go.
    assert_eq!(
        clean("create_order must validate the payload"),
        "create_order must validate the payload"
    );
    assert_eq!(
        clean("the routes changed right! commit it okay"),
        "The routes changed commit it"
    );
    // Insults go too.
    assert_eq!(
        clean("this stupid test is still failing wtf"),
        "This test is still failing"
    );
}

#[test]
fn the_kind_is_told_from_the_words() {
    assert_eq!(classify("the checkout test is failing with a panic"), Kind::Debug);
    assert_eq!(classify("write unit tests and coverage for the parser"), Kind::Test);
    assert_eq!(classify("refactor and simplify the router module"), Kind::Refactor);
    assert_eq!(classify("draw a sequence diagram of the login flow"), Kind::Diagram);
    assert_eq!(classify("deploy the service to kubernetes with helm"), Kind::Kubernetes);
    assert_eq!(classify("terraform the new aws pipeline infra"), Kind::Cloud);
    assert_eq!(classify("review my pull request for problems"), Kind::Review);
    assert_eq!(classify("how does the session cache work here"), Kind::Explain);
    assert_eq!(classify("compare redis and memcached, pros and cons"), Kind::Research);
    assert_eq!(classify("lunch tomorrow at noon somewhere"), Kind::General);
    // The verb a request starts with counts double.
    assert_eq!(
        classify("review the changes in the payment module for bugs and security"),
        Kind::Review
    );
    assert_eq!(classify("explain why the login test fails"), Kind::Explain);
    assert_eq!(
        classify("record the delivery of the email in the audit log"),
        Kind::General
    );
}

#[test]
fn git_requests_get_the_template_of_their_operation() {
    assert_eq!(
        classify("the feature branch into commit and push to remote that branch"),
        Kind::Git
    );
    assert_eq!(classify("commit the fix and push"), Kind::Git);
    assert_eq!(classify("open a pull request for this branch and push it"), Kind::Git);
    assert_eq!(
        classify("create a new branch from main for the login work"),
        Kind::GitBranch
    );
    assert_eq!(classify("checkout the release branch locally"), Kind::GitBranch);
    assert_eq!(
        classify("write a good commit message for the staged changes"),
        Kind::GitCommit
    );
    assert_eq!(
        classify("pull the latest changes from remote into my branch"),
        Kind::GitSync
    );
    assert_eq!(
        classify("read the comments on my PR with gh and fix them"),
        Kind::GitReview
    );
    assert_eq!(
        classify("address the review comments on the pull request with gh"),
        Kind::GitReview
    );
    assert_eq!(
        classify("write a comment on the PR with gh saying the fix is in"),
        Kind::GitComment
    );
    let t = Templates::default();
    let e = enhance("the feature branch into commit and push to remote that branch", &t).unwrap();
    assert_eq!(e.kind, Kind::Git);
    assert!(
        e.text
            .starts_with("You are a senior engineer who handles version control"),
        "{}",
        e.text
    );
    assert!(
        e.text
            .contains("## Request\nThe feature branch into commit and push to remote that branch\n\n## Method\n"),
        "{}",
        e.text
    );
}

#[test]
fn a_correction_of_the_agent_gets_the_correction_template_without_the_anger() {
    let t = Templates::default();
    let e = enhance(
        "WTF you keep doing the same mistake again, I told you not to touch the router!!",
        &t,
    )
    .unwrap();
    assert_eq!(e.kind, Kind::Correction);
    assert!(
        e.text
            .starts_with("You are a careful senior engineer taking over a task"),
        "{}",
        e.text
    );
    assert!(!e.text.to_lowercase().contains("wtf"), "{}", e.text);
    assert!(
        e.text
            .contains("## Rules I stated (keep them)\n- Do not touch the router\n"),
        "{}",
        e.text
    );
    assert!(!e.text.contains("Keep doing"), "{}", e.text);
    // A bug report that merely says "again" is not a correction.
    let bug = enhance("the import job fails again on large files", &t).unwrap();
    assert_eq!(bug.kind, Kind::Debug);
}

#[test]
fn rules_stated_in_passing_are_listed_and_a_long_request_is_restated_first() {
    let text = "now I need openapi right! contracts that is connect with my shop-fe project
and legacy apis gone right! therefore shop-fe also generate the openapi require
configure it! and don't touch shop-fe just openapi configure it and also
same branch named things create in shop-k8s-manifest and shop-fe repositories okay
and same branch checkout in locally and commit it that changes
shop-k8s-manifes require to touch right because the locally ingress f5 routes also changed right now shop-gateway-svc everytime reach and pass through this shop-gateway-svc right!";
    let e = enhance(text, &Templates::default()).unwrap();
    assert!(!e.text.contains("right!") && !e.text.contains(" okay"), "{}", e.text);
    assert!(
        e.text
            .contains("## Rules I stated (keep them)\n- Don't touch shop-fe just openapi configure it"),
        "{}",
        e.text
    );
    assert!(
        e.text
            .contains("## Before you start\nRestate this request as a numbered list"),
        "{}",
        e.text
    );
    // Same bytes every time.
    assert_eq!(enhance(text, &Templates::default()), Some(e));
}

#[test]
fn a_request_is_placed_into_its_kind_s_template() {
    let t = Templates::default();
    let e = enhance("okay can you fix the failing checkout test please, thanks!", &t).unwrap();
    assert_eq!(e.kind, Kind::Debug);
    assert!(
        e.text
            .starts_with("You are a senior software engineer who debugs systematically"),
        "{}",
        e.text
    );
    assert!(
        e.text.contains("## Problem\nFix the failing checkout test"),
        "{}",
        e.text
    );
    assert!(!e.text.contains(PLACEHOLDER) && !e.text.to_lowercase().contains("thanks"));
    // The same request gives the same bytes.
    assert_eq!(
        enhance("okay can you fix the failing checkout test please, thanks!", &t),
        Some(e.clone())
    );
    // An enhanced message sent again is left alone.
    assert_eq!(enhance(&e.text, &t), None);
}

#[test]
fn replies_slash_commands_and_pasted_material_are_sent_as_typed() {
    let t = Templates::default();
    assert_eq!(enhance("yes", &t), None);
    assert_eq!(
        enhance("okay push it", &t),
        Some(Enhanced {
            kind: Kind::General,
            label: "general".to_string(),
            text: "Push it".to_string(),
            short: false,
        })
    );
    assert_eq!(enhance("/review", &t), None);
    assert_eq!(enhance("thanks!", &t), None);
    let pasted = "error line\n".repeat(1000);
    assert_eq!(enhance(&pasted, &t), None);
}

#[test]
fn a_kind_s_full_template_goes_once_per_conversation_then_the_short_form() {
    let t = Templates::default();
    let first = enhance_in("fix the crash when saving a file", &t, &BTreeSet::new()).unwrap();
    assert!(
        !first.short && first.text.contains("## Method\n1. Restate the symptom"),
        "{}",
        first.text
    );
    let sent: BTreeSet<String> = ["debug".to_string()].into();
    let again = enhance_in("fix the timeout when loading the report", &t, &sent).unwrap();
    assert!(again.short, "{}", again.text);
    assert_eq!(
        again.text,
        "You are a senior software engineer who debugs systematically: evidence first, then the smallest fix that removes the root cause.\n\n## Request\nFix the timeout when loading the report\n\nUse the same method, output format and principles as the earlier debug request in this conversation."
    );
    // Another kind still gets its full template.
    let review = enhance_in(
        "review the changes in the payment module for bugs and security",
        &t,
        &sent,
    )
    .unwrap();
    assert!(
        !review.short && review.text.contains("## Review framework"),
        "{}",
        review.text
    );
}

#[test]
fn unedited_default_files_are_upgraded_and_edited_ones_kept() {
    let dir = tempfile::tempdir().unwrap();
    // A file holding an older default (0.0.14's debug template) and an edited one.
    let old = "You are a senior engineer debugging a problem in this repository.\n\n## Problem\n{request}\n\n## Approach\n1. Reproduce or locate the failure; read the code involved before changing it.\n2. Find the root cause, not only the symptom.\n3. Make the smallest fix; leave unrelated behaviour unchanged.\n4. Add or update a test that fails without the fix, and run the tests.\n\n## Answer with\nThe cause, the fix (files changed), and how it was verified.\n";
    std::fs::write(dir.path().join("debug.md"), old).unwrap();
    std::fs::write(dir.path().join("test.md"), "MY TESTS: {request}").unwrap();
    Templates::write_defaults(dir.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("debug.md")).unwrap(),
        Kind::Debug.default_template()
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("test.md")).unwrap(),
        "MY TESTS: {request}"
    );
    // Written by this version and not edited since: upgraded again next time too.
    let record = std::fs::read_to_string(dir.path().join(DEFAULTS_RECORD)).unwrap();
    assert!(record.contains("debug ") && !record.contains("test "), "{record}");
}

#[test]
fn the_record_written_before_the_rename_is_read_and_moved() {
    let dir = tempfile::tempdir().unwrap();
    // A default the old name wrote, recorded only in `.lge-defaults`: still upgraded.
    std::fs::write(dir.path().join("debug.md"), "an old default: {request}").unwrap();
    let hash = fnv("an old default: {request}");
    std::fs::write(dir.path().join(LEGACY_DEFAULTS_RECORD), format!("debug {hash:016x}\n")).unwrap();
    Templates::write_defaults(dir.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("debug.md")).unwrap(),
        Kind::Debug.default_template()
    );
    assert!(dir.path().join(DEFAULTS_RECORD).exists());
    assert!(!dir.path().join(LEGACY_DEFAULTS_RECORD).exists());
}

#[test]
fn templates_are_read_from_files_and_defaults_written_once() {
    let dir = tempfile::tempdir().unwrap();
    Templates::write_defaults(dir.path()).unwrap();
    for kind in Kind::ALL {
        assert!(dir.path().join(format!("{}.md", kind.name())).exists(), "{kind:?}");
    }
    std::fs::write(dir.path().join("debug.md"), "BUG: {request} -- root cause first").unwrap();
    // A file without the placeholder is ignored.
    std::fs::write(dir.path().join("test.md"), "no placeholder").unwrap();
    Templates::write_defaults(dir.path()).unwrap();
    let t = Templates::load(dir.path());
    let e = enhance("fix the crash when saving a file", &t).unwrap();
    assert_eq!(e.text, "BUG: Fix the crash when saving a file -- root cause first");
    assert!(t
        .get(Kind::Test)
        .starts_with("You are a senior engineer who writes meaningful, reliable tests"));
}

/// Prints what each sample request becomes (`cargo test -p argus-proxy
/// enhance::tests::show -- --nocapture --ignored`).
#[test]
#[ignore]
fn show() {
    let t = Templates::default();
    for text in [
        "the feature branch into commit and push to remote that branch",
        "now I need openapi right! contracts that is connect with my shop-fe project\nand legacy apis gone right! therefore shop-fe also generate the openapi require\nconfigure it! and don't touch shop-fe just openapi configure it and also\nsame branch named things create in shop-k8s-manifest and shop-fe repositories okay\nand same branch checkout in locally and commit it that changes\nshop-k8s-manifes require to touch right because the locally ingress f5 routes also changed right now shop-gateway-svc everytime reach and pass through this shop-gateway-svc right!",
        "WTF you keep doing the same mistake again, I told you not to touch the router!!",
    ] {
        let e = enhance(text, &t).unwrap();
        println!("=== {:?}\n{}\n", e.kind, e.text);
    }
}

#[test]
fn azure_kubernetes_and_issue_requests_get_their_templates() {
    assert_eq!(
        classify("the WAF on the application gateway v2 blocks file uploads, check the az waf policy"),
        Kind::Azure
    );
    assert_eq!(
        classify("set up azure cache for redis with a private endpoint and managed identity"),
        Kind::Azure
    );
    assert_eq!(
        classify("the work pod is in crashloop after the helm upgrade, check kubectl logs"),
        Kind::Kubernetes
    );
    assert_eq!(
        classify("break down the onboarding feature into linear tickets with estimates"),
        Kind::Issues
    );
    let t = Templates::default();
    let e = enhance(
        "the waf on application gateway v2 blocks the upload api with false positives",
        &t,
    )
    .unwrap();
    assert!(e.text.starts_with("You are an Azure cloud engineer"), "{}", e.text);
    assert!(
        e.text.contains("prefer a narrow exclusion or a custom rule"),
        "{}",
        e.text
    );
}

#[test]
fn a_template_of_one_s_own_is_chosen_by_its_keywords() {
    let dir = tempfile::tempdir().unwrap();
    Templates::write_defaults(dir.path()).unwrap();
    assert!(dir.path().join("custom/example.md.example").exists());
    std::fs::write(
        dir.path().join("custom/billing.md"),
        "keywords: billing, invoice, stripe\nYou know our billing service.\n\n## Request\n{request}\n\n## Rules\n- Never touch production invoices.\n",
    )
    .unwrap();
    // No keywords line, or no placeholder: not a template.
    std::fs::write(dir.path().join("custom/broken.md"), "just text {request}").unwrap();
    let t = Templates::load(dir.path());
    assert_eq!(t.custom().len(), 1);
    let e = enhance("fix the invoice total that stripe sends twice", &t).unwrap();
    assert_eq!((e.kind, e.label.as_str()), (Kind::Custom, "billing"));
    assert!(
        e.text
            .starts_with("You know our billing service.\n\n## Request\nFix the invoice total"),
        "{}",
        e.text
    );
    // Sent once in full, then short within the conversation.
    let sent: BTreeSet<String> = ["billing".to_string()].into();
    let again = enhance_in("why are invoice emails late for stripe customers", &t, &sent).unwrap();
    assert!(
        again.short && again.text.contains("as the earlier billing request"),
        "{}",
        again.text
    );
    // A request its keywords do not match gets a built-in kind.
    assert_eq!(
        enhance("refactor the router module into smaller files", &t)
            .unwrap()
            .kind,
        Kind::Refactor
    );
}
