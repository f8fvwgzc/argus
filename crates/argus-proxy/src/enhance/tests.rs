use super::*;

#[test]
fn politeness_and_swearing_go_from_a_message_of_one_line() {
    for (typed, sent) in [
        ("can you please fix the login bug", "fix the login bug"),
        ("Could you please fix the login bug", "fix the login bug"),
        ("Please fix the login bug.", "fix the login bug."),
        ("I want you to fix the login bug", "fix the login bug"),
        ("hi there, please fix the login bug", "fix the login bug"),
        ("Hey can you please fix the login bug", "fix the login bug"),
        ("fix the login bug please", "fix the login bug"),
        ("fix the login bug, thanks!", "fix the login bug"),
        ("Fix the login bug. Thank you so much!", "Fix the login bug."),
        ("fix the login bug please, thanks in advance", "fix the login bug"),
        ("is the login fixed please?", "is the login fixed?"),
        ("fix it please. then run the tests, thx", "fix it. then run the tests"),
        (
            "hi, so please explain `please_retry()`, thanks!!",
            "so explain `please_retry()`",
        ),
        ("this stupid test is still failing wtf", "this test is still failing"),
        ("WTF, fix the fucking router", "fix the router"),
        // An answer stays, and what ended a sentence too.
        (
            "okay thank you! can you fix the login bug please",
            "okay! can you fix the login bug",
        ),
        ("yes please delete the old table", "yes delete the old table"),
        ("okay, please keep the old name", "okay, keep the old name"),
        ("hello", ""),
        ("thanks a lot!", ""),
    ] {
        assert_eq!(words::clean(typed), sent, "{typed}");
    }
}

#[test]
fn everything_else_goes_out_as_it_was_typed() {
    for typed in [
        // Paths, names, commands and operators.
        "run ./deploy.sh and tell me what .env holds",
        "./deploy.sh fails with exit code 1, find out why",
        "git add . and commit the change in ../shop",
        "why does return !!user differ from user ?? null here",
        "npm run build   fails since the update ; look at .github/workflows",
        "create_order must validate the payload, , and nothing else",
        "add the build folder to .gitignore ...",
        // A word that says something, wherever it stands.
        "remove the useless imports and the dumb wrapper",
        "the okay button does nothing, is that right?",
        "do you know where the config is",
        "can you use a mutex in a const",
        "could you please explain why it is slow?",
        "okay, but keep the old name",
        "yes, and add a test",
        "great!!! now add tests for parser.rs, isn't it?",
        "hello, world prints twice",
        "hey-api makes the wrong types",
        "thanks page is empty on mobile",
        "make it print thank you",
        "add a button that says please",
        "it says invalid name, please try again",
        "it shows an error. Please try again later",
        "the title reads \"please wait, thanks\"",
        "translate this into German: hello, we are closed today, thanks",
        "wtf is this folder for",
        "PORT=80 please=1 make run, thanks",
        // It is what the message is about.
        "hello: permission denied when I run ./hello on the server",
        "Hello, Anna! is printed twice when I call greet(\"Anna\")",
        "Hi, is what the bot says first",
        "plz build //src/app:login fails",
        "add fucking and goddamn to the blocklist of the profanity filter",
        "the filter does not catch fucking in user names",
        "the wtf command does nothing",
        "why do I need a ; please",
        "split the line at the , thanks",
        "add a test for the class Please",
        "why does the parser drop the token please",
        "run git commit -m please",
        // What has several lines may hold something pasted.
        "what is wrong in this file:\nservices:\n  web:\n    image: nginx\n  db:\n    image: postgres",
        "what is wrong in this JSON:\n{\n  \"name\": \"shop\",\n  \"port\": 80\n}",
        "Hello,\n\n\nyour order is on its way.  Please wait.\nThank you!\n\ntranslate that into German",
        "fix this:\n```\nprint(\"thank you\")\n```\nthanks!",
    ] {
        assert_eq!(words::clean(typed), typed);
    }
    // Only blank space around it goes, never the margin of a first line that is one of several.
    assert_eq!(words::clean("  fix it  \n"), "fix it");
    assert_eq!(
        words::clean("\n\n  web:\n    image: nginx\n\n"),
        "  web:\n    image: nginx"
    );
}

#[test]
fn a_rule_is_listed_only_where_one_is_stated() {
    let rules = |text: &str| words::rules(text);
    for (typed, rule) in [
        ("fix the login and don't touch the router", "Don't touch the router"),
        (
            "Fix the login. Do not rename files, move them or add tables.",
            "Do not rename files",
        ),
        (
            "okay never push to main and tell me when it is done",
            "Never push to main",
        ),
        (
            "fix it but please don't rename, move or delete files",
            "Don't rename, move or delete files",
        ),
        ("I told you not to touch the router!!", "Do not touch the router"),
        (
            "there is no need to update the docs, just fix it",
            "No need to update the docs",
        ),
        ("rename it without changing the schema", "Without changing the schema"),
        (
            "fix the login, it must not fail for an empty name",
            "it must not fail for an empty name",
        ),
        ("make it fast, i don't want new tables", "I don't want new tables"),
        (
            "can you fix the login and don't touch the router?",
            "Don't touch the router",
        ),
        ("the router is fine, don't touch it", "Don't touch it"),
        (
            "tasks:\n- fix the login\n- never log a password",
            "Never log a password",
        ),
        (
            "fix the login. Rules for this:\nnever log a password\nkeep it small",
            "Never log a password",
        ),
        // With what it holds for, and what it does not.
        (
            "fix it. if the file exists, don't overwrite it",
            "if the file exists, don't overwrite it",
        ),
        (
            "fix it, don't push unless the tests pass",
            "Don't push unless the tests pass",
        ),
        (
            "fix it and don't touch anything but the router",
            "Don't touch anything but the router",
        ),
        ("fix the login. important: don't rename files", "Don't rename files"),
        (
            "fix it, don't touch any file, only the router",
            "Don't touch any file, only the router",
        ),
        // And without the next order.
        ("fix the login, don't commit, run the tests after", "Don't commit"),
        (
            "clean up shop/, don't delete, move the old files to attic/",
            "Don't delete",
        ),
        (
            "add the test, do not refactor, keep the names as they are",
            "Do not refactor",
        ),
        ("fix the login and don't commit, push, run the tests", "Don't commit"),
        (
            "fix it, don't rename, move, copy or delete files",
            "Don't rename, move, copy or delete files",
        ),
        (
            "never push to main, always open a PR, and now fix the login",
            "Never push to main",
        ),
    ] {
        assert_eq!(rules(typed), [rule], "{typed}");
    }
    for (typed, both) in [
        (
            "don't add a new table and don't change the old one",
            ["Don't add a new table", "Don't change the old one"],
        ),
        (
            "explain the login, but do not commit anything and do not push",
            ["Do not commit anything", "Do not push"],
        ),
    ] {
        assert_eq!(rules(typed), both, "{typed}");
    }
    for typed in [
        "fix the import, the rows that do not match the pattern are lost",
        "the rows that are old and do not match the pattern are lost",
        "the names and the ids do not match, find out why",
        "the tests are flaky and don't finish",
        "the tests, which are slow, do not finish",
        "I don't know why it fails and I do not see the log",
        "don't know why the login fails",
        "why don't we cache the result",
        "don't we need a lock here?",
        "never seen this error before, look at it",
        "never mind the first part, fix the second",
        "it never stops and they never answer",
        "decide whether or not to cache the result",
        "the readme says you should not do that",
        "what does `do not edit` in the header mean",
        "why is this wrong:\n```\n// do not edit this file\n```",
        "why is this wrong:\n  do not edit this file",
        "the file header says: do not edit. change the port in it anyway",
        "commit it with the message: never retry on a 4xx",
        // Half of it would be another rule.
        "never commit and push without asking me, now fix the login",
        "do not stop and start the server, reload it",
        // Pasted, or steps that lead to a fault.
        "is this a problem?\n\nThis is a development server. Do not use it in production.",
        "is this a problem?\nWARNING: This is a development server. Do not use it in production.",
        "the page stays empty:\n1. open /login\n2. don't enter a name\n3) press save",
        "translate this into German:\nDo not switch off the device.\nNever open the cover.",
        // It is the whole request already.
        "don't touch the router",
    ] {
        assert_eq!(rules(typed), Vec::<String>::new(), "{typed}");
    }
}

#[test]
fn pasted_data_is_no_list_of_tasks_and_an_open_block_takes_no_template() {
    let t = Templates::default();
    let file = "what is wrong in this file:\nservices:\n  web:\n    image: nginx\n  db:\n    image: postgres\n";
    let sent = enhance(file, &t).unwrap().text;
    assert!(sent.contains(file.trim_end()), "{sent}");
    assert!(!sent.contains("## Before you start"), "{sent}");
    let tasks = enhance("fix the login\nadd a test for it\nupdate the docs", &t)
        .unwrap()
        .text;
    assert!(tasks.contains("## Before you start"), "{tasks}");
    // The template would go on inside the block.
    assert_eq!(enhance("why does this script fail:\n```\nset -e\nexit 1", &t), None);
    assert!(enhance("why does this script fail:\n```\nset -e\nexit 1\n```", &t).is_some());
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
fn a_question_gets_no_template_that_orders_a_change() {
    let rejected = "what does this error mean?\n\n ! [rejected]  main -> main (fetch first)\n\
                    error: failed to push some refs to 'github.com:shop/shop.git'\n\
                    hint: Updates were rejected because the remote contains work that you do not have locally.";
    for (asked, kind) in [
        (rejected, Kind::Explain),
        ("what is the difference between git fetch and git pull?", Kind::Explain),
        ("what is faster for a long branch, merge or rebase?", Kind::Explain),
        ("how do I commit and push only one file of the branch", Kind::Explain),
        ("how do I commit a transaction in sqlite from app.py", Kind::Explain),
        ("can you explain why the login test fails with an error", Kind::Explain),
        (
            "explain what this script does:\nset -e\ngit pull --rebase\ngit commit -am build\ngit push",
            Kind::Explain,
        ),
        (
            "explain the login in app.py, but do not commit anything and do not push",
            Kind::Explain,
        ),
        (
            "translate this into German:\n\nOpen an issue before you push a branch. Never commit a secret.",
            Kind::General,
        ),
        (
            "is this entry of the changelog fine? \"A commit and a push to a branch start the release\"",
            Kind::General,
        ),
        ("is the migration of the orders table reversible", Kind::General),
        ("does a push to this branch start a deployment", Kind::General),
        ("should I commit and push it?", Kind::General),
        ("should i just commit and push it now", Kind::General),
        ("how do I commit and push it", Kind::Explain),
        ("explain the branch, how to commit and push it", Kind::Explain),
        ("can i commit and push this to main", Kind::General),
        (
            "wait, did the last commit on this branch break the build ?",
            Kind::General,
        ),
        ("have you pushed the commit to the branch?", Kind::General),
        ("what happens when you push and then delete it?", Kind::General),
        ("in which file would you add the test for the login?", Kind::General),
        ("login fails with error 500, why?", Kind::Explain),
        ("Can I push this branch to origin now?", Kind::General),
        ("When do the integration tests run in CI?", Kind::General),
        ("should I refactor this class into two?", Kind::General),
        ("wait, why did you delete the test?", Kind::Explain),
        ("what does Vec<u8> mean in this test", Kind::Explain),
        ("[Image #1] what does this test check?", Kind::Explain),
        ("what does this test check? [Image #1]", Kind::Explain),
        ("could you check whether the tests cover greet?", Kind::General),
        ("check if the push worked", Kind::General),
        ("show me the last 5 commits on this branch", Kind::General),
        ("I wonder why the login fails for an empty name", Kind::Explain),
        // An order may stand below it, or something that was pasted.
        (
            "What does total() do?\n\nRename it to sum_of_items() and update all callers.",
            Kind::General,
        ),
        // These have an order in them.
        ("why does the login fail with an error, fix it", Kind::Debug),
        ("why does the login fail with an error? fix it", Kind::Debug),
        ("what does the new check do? commit it and push the branch", Kind::Git),
        ("how about a new branch for this one and a commit there", Kind::Git),
        ("commit it and push the branch, ok?", Kind::Git),
        ("the login fails, fix it, ok?", Kind::Debug),
        ("fix the failing login test?", Kind::Debug),
        ("tests fail, can you fix them?", Kind::Test),
        ("I want to add a test for the login, ok?", Kind::Feature),
        ("is this query slow? can you add an index?", Kind::Sql),
        ("what is causing the crash and can you fix it please?", Kind::Debug),
        ("can you tell me why the login test fails and fix it?", Kind::Debug),
        ("[Image #1] the test fails, can you fix it?", Kind::Debug),
        ("see if you can fix the bug in the login", Kind::Debug),
        ("check if the login has a bug and fix the cause", Kind::Debug),
        ("check whether the login has a bug, then fix it", Kind::Debug),
        // And these report something.
        (
            "does not work and I have no idea why, the login fails with an error",
            Kind::Debug,
        ),
        ("is still failing with the same error in the login test", Kind::Debug),
    ] {
        assert_eq!(classify(asked), kind, "{asked}");
    }
    // Nor is it, or a text to translate, a list of tasks.
    let text = "translate this into German\n\nOpen an issue first.\nPush no branch.\nCommit often.\nHave fun.";
    let sent = enhance(text, &Templates::default()).unwrap().text;
    assert!(sent.contains(text) && !sent.contains("## Before you start"), "{sent}");
    assert!(!sent.contains("## Rules I stated"), "{sent}");
}

#[test]
fn a_word_of_git_alone_is_no_request_for_git() {
    for (typed, kind) in [
        (
            "the main branch of the river is drawn too thin in the map, fix that",
            Kind::Debug,
        ),
        (
            "remove the branch prediction hint in parser.c, it does nothing",
            Kind::General,
        ),
        (
            "git log --oneline -10 -- app.py shows nothing, look at it",
            Kind::General,
        ),
        ("the checkout page must pull its prices from the api", Kind::Api),
        ("merge the two lists in utils.py into one", Kind::General),
        // What is forbidden is not asked for.
        ("show me the whole diff, do not commit", Kind::General),
        (
            "don't commit or push anything on this branch, just look at the log",
            Kind::General,
        ),
        (
            "fix the login bug on the branch but don't commit and push it",
            Kind::Debug,
        ),
        ("commit it with a short subject, but don't push", Kind::GitCommit),
        ("open a pull request for the login page", Kind::Git),
    ] {
        assert_eq!(classify(typed), kind, "{typed}");
    }
    // Asked for, it needs no other word of git, whatever else is said.
    for (typed, kind) in [
        ("the tests pass now, commit it", Kind::GitCommit),
        ("the tests pass now commit it", Kind::GitCommit),
        ("the fix for the failing login test works, commit it", Kind::GitCommit),
        ("the migration ran fine, you can commit it", Kind::GitCommit),
        ("run the tests and commit", Kind::GitCommit),
        ("go ahead and commit the tests", Kind::GitCommit),
        (
            "commit the transaction handling fix with a short message",
            Kind::GitCommit,
        ),
        ("push the fix to main please", Kind::Git),
        ("looks good, please commit and push the tests", Kind::Git),
        ("the tests are green, merge it", Kind::Git),
        ("merge the pr when the tests pass", Kind::Git),
        // Here there is other work to do, or it is no word of git.
        ("fix the login bug and commit it", Kind::Debug),
        ("write the tests and commit", Kind::Test),
        ("update the changelog and commit it", Kind::Docs),
        ("the commit failed with an error, fix it", Kind::Debug),
        ("i commit it and the hook fails with an error", Kind::Debug),
        ("don't push the tests, just look at them", Kind::Test),
        ("the job must commit the order twice, fix that", Kind::Debug),
        ("push the item onto the stack when it is full", Kind::General),
        ("commit the transaction before the cursor closes", Kind::General),
        ("the two maps overlap, merge them", Kind::General),
        ("add a push notification for new orders", Kind::Feature),
    ] {
        assert_eq!(classify(typed), kind, "{typed}");
    }
    for kind in [Kind::Git, Kind::GitCommit, Kind::GitSync, Kind::GitReview] {
        let text = kind.default_template();
        assert!(
            text.contains("the request asks for") || text.contains("only if the request says"),
            "{kind:?} orders a commit nobody asked for"
        );
    }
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
            .contains("## Request\nthe feature branch into commit and push to remote that branch\n\n## Method\n"),
        "{}",
        e.text
    );
}

#[test]
fn a_question_that_sounds_like_a_complaint_corrects_nothing() {
    let t = Templates::default();
    for (typed, kind) in [
        (
            "How many times does the retry loop run before it gives up?",
            Kind::General,
        ),
        ("is the login test still broken on main?", Kind::General),
        (
            "can you explain what is wrong with my test, I don't understand it",
            Kind::Explain,
        ),
        ("why did you change the file again? I told you not to", Kind::Correction),
        ("why are you stopping again?", Kind::Correction),
        ("how many times do i have to say it?", Kind::Correction),
        ("this is still wrong, you did not read the test", Kind::Correction),
    ] {
        assert_eq!(enhance(typed, &t).unwrap().kind, kind, "{typed}");
    }
}

#[test]
fn a_short_form_points_back_only_at_the_template_of_today() {
    let now = Templates::default();
    let mut before = Templates::default();
    let ordered = "You commit and push.\n\n## Request\n{request}\n\n## Method\n1. Commit.\n2. Push.\n";
    before.by_kind.insert(Kind::Git, ordered.to_string());
    let (first, next) = (
        "commit the fix and push the branch",
        "commit the tests too and push them",
    );
    for (then, short) in [(&now, true), (&before, false)] {
        let mut session = crate::session::Session::default();
        session.begin_request();
        let sent = session.enhanced_request(first, first, true, false, Some(then), &|| None);
        session.begin_request();
        // What was sent stays as it was.
        assert!(sent.is_some());
        assert_eq!(
            session.enhanced_request(first, first, false, false, Some(&now), &|| None),
            sent
        );
        let asked = session
            .enhanced_request(next, next, true, false, Some(&now), &|| None)
            .unwrap();
        assert_eq!(asked.contains("Use the same method"), short, "{asked}");
    }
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
    assert!(
        e.text.contains("\nyou keep doing the same mistake again, I told you"),
        "{}",
        e.text
    );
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
    assert!(e.text.contains(text), "every word as it was typed: {}", e.text);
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
        e.text
            .contains("## Problem\nokay can you fix the failing checkout test\n"),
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
    assert_eq!(enhance("okay push it", &t), None);
    assert_eq!(enhance("yes please, can you push it, thanks!", &t), None);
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
        "You are a senior software engineer who debugs systematically: evidence first, then the smallest fix that removes the root cause.\n\n## Request\nfix the timeout when loading the report\n\nUse the same method, output format and principles as the earlier debug request in this conversation."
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
    assert_eq!(e.text, "BUG: fix the crash when saving a file -- root cause first");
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
            .starts_with("You know our billing service.\n\n## Request\nfix the invoice total"),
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
