use super::*;
use std::fs;

/// A home with skills in all the places, and a repository.
fn places(dir: &Path) -> Places {
    let places = Places {
        home: dir.join("home"),
        codex: dir.join("home/.codex"),
    };
    fs::create_dir_all(&places.codex).unwrap();
    places
}

fn put(dir: PathBuf, head: &str) {
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), format!("---\n{head}\n---\n\n# How\n")).unwrap();
}

fn named(skills: &[Skill]) -> Vec<(&str, Source)> {
    skills.iter().map(|skill| (skill.name.as_str(), skill.source)).collect()
}

#[test]
fn skills_are_found_where_codex_finds_them() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    let repo = dir.path().join("shop");
    let inside = repo.join("api/src");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(&inside).unwrap();
    put(
        repo.join(".agents/skills/release"),
        "name: release\ndescription: Cut a release of the shop",
    );
    put(
        dir.path().join(".agents/skills/outside"),
        "name: outside\ndescription: Over the repository",
    );
    put(
        places.home.join(".agents/skills/release"),
        "name: release\ndescription: Another one",
    );
    put(
        places.home.join(".agents/skills/pack/sql"),
        "name: sql\ndescription: 'The person''s queries'",
    );
    put(
        places.codex.join("skills/old"),
        "name: old\ndescription: >-\n  Two\n  lines",
    );
    put(
        places.codex.join("skills/.system/imagegen"),
        "name: imagegen\ndescription: \"Draws \\\"pictures\\\"\"",
    );
    put(
        places.home.join(".claude/skills/figma"),
        "name: figma\ndescription: Designs\ndisable-model-invocation: true",
    );
    for (market, name, skill) in [("m", "docs", "write"), ("m", "gone", "never")] {
        let version = places
            .codex
            .join(format!("plugins/cache/{market}/{name}/1.0/skills/{skill}"));
        put(version, &format!("name: {skill}\ndescription: Of a plugin"));
    }
    fs::write(
        places.codex.join("config.toml"),
        "[plugins.\"docs@m\"]\nenabled = true\n[plugins.\"gone@m\"]\nenabled = false\n[plugins.\"../x@m\"]\nenabled = true\n",
    )
    .unwrap();
    let all = read(&places, Some(&inside), false);
    use Source::{Codex, Plugin, Repository, Yours};
    let expected = [
        ("docs:write", Plugin),
        ("imagegen", Codex),
        ("old", Yours),
        ("release", Repository),
        ("sql", Yours),
    ];
    assert_eq!(named(&all), expected);
    let about: Vec<&str> = all.iter().map(|skill| skill.about.as_str()).collect();
    assert_eq!(
        about,
        [
            "Of a plugin",
            "Draws \"pictures\"",
            "Two lines",
            "Cut a release of the shop",
            "The person's queries"
        ]
    );
    // Without a repository, and with Claude Code's.
    let with = read(&places, None, true);
    assert!(with.iter().any(|skill| skill.name == "figma" && skill.only_by_name));
    assert_eq!(with.iter().find(|skill| skill.name == "release").unwrap().source, Yours);
    // One that is switched off in Codex does not count here either.
    let path = places.codex.join("skills/old/SKILL.md");
    fs::write(
        places.codex.join("config.toml"),
        format!(
            "[[skills.config]]\npath = {path:?}\nenabled = false\n[[skills.config]]\nname = \"sql\"\nenabled = false\n"
        ),
    )
    .unwrap();
    assert_eq!(
        named(&read(&places, None, false)),
        [("imagegen", Codex), ("release", Yours)]
    );
}

#[test]
fn a_link_that_leads_back_ends() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    let skills = places.home.join(".agents/skills");
    put(skills.join("one"), "name: one\ndescription: x");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&skills, skills.join("again")).unwrap();
    assert_eq!(named(&read(&places, None, false)), [("one", Source::Yours)]);
}

#[test]
fn a_skill_without_a_head_has_the_name_of_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    let bare = places.home.join(".agents/skills/bare");
    fs::create_dir_all(&bare).unwrap();
    fs::write(bare.join("SKILL.md"), "# No head\nname: wrong").unwrap();
    let all = read(&places, None, false);
    assert_eq!((all[0].name.as_str(), all[0].about.as_str()), ("bare", ""));
}

fn skill(name: &str, about: &str) -> Skill {
    Skill {
        name: name.into(),
        about: about.into(),
        path: format!("/Users/dev/.agents/skills/{name}/SKILL.md").into(),
        source: Source::Yours,
        only_by_name: false,
    }
}

fn index() -> Index {
    Index::new(vec![
        skill(
            "kubernetes",
            "Use this skill for Kubernetes clusters: pods, deployments, services, ingress and Helm values.",
        ),
        skill(
            "github-actions",
            "Use this skill when the user asks to write or debug GitHub Actions workflows and CI.",
        ),
        skill(
            "database-migration",
            "Plan and write safe schema migrations for Postgres: locks, backfills, rollbacks.",
        ),
        skill("pdf", "Read, fill, merge and split PDF files."),
        skill(
            "tailwind-design-system",
            "Design tokens, colors and components with Tailwind CSS.",
        ),
        skill(
            "incident-response",
            "Use this skill when production is down: triage, timeline, postmortem.",
        ),
        skill(
            "load-testing",
            "Use this skill to write k6 scripts that measure latency and throughput.",
        ),
        skill(
            "writing-docs",
            "Use this skill when the user asks to write documentation for a project.",
        ),
    ])
}

fn names(text: &str) -> Vec<String> {
    let index = index();
    let fitting = fitting(&index, &Choices::default(), text, true);
    fitting.into_iter().map(|skill| skill.name.clone()).collect()
}

#[test]
fn a_message_gets_the_skills_it_speaks_of() {
    assert_eq!(
        names("the pods in our kubernetes cluster restart every minute, why?"),
        ["kubernetes"]
    );
    assert_eq!(
        names("Our GitHub Actions workflow fails since yesterday"),
        ["github-actions"]
    );
    assert_eq!(
        names("write a migration for the orders database, without long locks on postgres"),
        ["database-migration"]
    );
    assert_eq!(names("merge these two PDFs"), ["pdf"]);
    assert_eq!(
        names("measure the latency and throughput of /search with k6"),
        ["load-testing"]
    );
}

#[test]
fn a_message_about_nothing_of_them_gets_none() {
    for text in [
        "hi",
        "fix the failing test in cart.rs",
        "add a button to the settings page please",
        "why does the parser return an empty list for this file?",
        "use the same pattern as in the other services and write it in one file",
        "continue",
        "commit it and push",
        "このテストを直してください",
    ] {
        assert_eq!(names(text), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn the_persons_choices_count() {
    let index = index();
    let text = "the pods in our kubernetes cluster restart";
    let of = |choices: &Choices, text: &str, first: bool| -> Vec<String> {
        let skills = fitting(&index, choices, text, first);
        skills.into_iter().map(|skill| skill.name.clone()).collect()
    };
    let mut choices = Choices::default();
    let patch = |text: &str| serde_json::from_str::<Patch>(text).unwrap();
    choices
        .apply(&patch(r#"{"skills":{"kubernetes":"off","pdf":"always"}}"#))
        .unwrap();
    assert_eq!(of(&choices, text, true), ["pdf"]);
    assert_eq!(of(&choices, text, false), Vec::<String>::new());
    choices.apply(&patch(r#"{"skills":{"kubernetes":"auto"}}"#)).unwrap();
    assert_eq!(of(&choices, text, true), ["pdf", "kubernetes"]);
    assert!(!choices.skills.contains_key("kubernetes"));
    // Codex gives the model the skill that is called by its name.
    assert_eq!(
        of(
            &choices,
            "$kubernetes the pods in our kubernetes cluster restart",
            false
        ),
        Vec::<String>::new()
    );
    let many = r#"{"skills":{"a":"always","b":"always","c":"always","d":"always","e":"always"}}"#;
    assert!(choices.clone().apply(&patch(many)).unwrap_err().contains("at most 5"));
    assert!(serde_json::from_str::<Patch>(r#"{"onn":true}"#).is_err());
}

#[test]
fn the_block_names_each_skill_once_and_short() {
    let long = skill("long", &"word <b>and</b> ".repeat(40));
    let text = block(&[&long, &skill("pdf", "Read PDF files.")]).unwrap();
    assert!(
        text.starts_with("<skills_that_may_fit>\n") && text.ends_with("\n</skills_that_may_fit>"),
        "{text}"
    );
    assert!(
        text.contains("\n- pdf: Read PDF files (file: /Users/dev/.agents/skills/pdf/SKILL.md)\n"),
        "{text}"
    );
    let line = text.lines().find(|line| line.starts_with("- long")).unwrap();
    assert!(
        line.len() < 260 && line.contains('…') && !line.contains("<b>"),
        "{line}"
    );
    assert_eq!(block(&[]), None);
}

#[test]
fn what_codex_lists_is_not_told_again() {
    let pdf = skill("pdf", "Read, fill, merge and split PDF files.");
    assert!(is_listed(
        &pdf,
        "### Available skills\n- pdf: Read, fill, merge and split PDF files. (file: r0/pdf/SKILL.md)"
    ));
    // The name alone, or another skill's line.
    assert!(!is_listed(
        &pdf,
        "- pdf (file: r0/pdf/SKILL.md)\n- pdf: (file: x)\n- pdf-x: Read, fill, merge and split PDF files."
    ));
}

#[test]
fn the_registry_keeps_the_choices_and_reads_again_after_one() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    put(
        places.home.join(".agents/skills/pdf"),
        "name: pdf\ndescription: Merge and split PDF files",
    );
    put(
        places.home.join(".claude/skills/helm"),
        "name: helm\ndescription: Charts for a kubernetes cluster",
    );
    let data = dir.path().join("argus");
    let registry = Registry::open(places.clone(), &data);
    let ask = |registry: &Registry, text: &str| registry.for_message(None, text, true, "");
    assert!(ask(&registry, "merge the two pdf files").unwrap().contains("- pdf: "));
    assert_eq!(ask(&registry, "helm charts for the cluster"), None);
    let patch = Patch {
        claude: Some(true),
        ..Default::default()
    };
    assert!(registry.change(&patch).unwrap().claude);
    assert!(ask(&registry, "helm charts for the cluster")
        .unwrap()
        .contains("- helm: "));
    // For a model that cannot open the file.
    let whole = registry
        .with_text(dir.path(), "helm charts for the cluster", true)
        .unwrap();
    assert!(
        whole.contains("# How") && before_block(&format!("words\n\n{whole}")) == "words",
        "{whole}"
    );
    // After a restart, and when it is off.
    let again = Registry::open(places, &data);
    assert!(again.choices().claude);
    let off = Patch {
        on: Some(false),
        ..Default::default()
    };
    again.change(&off).unwrap();
    assert_eq!(ask(&again, "merge the two pdf files"), None);
    // A broken file is no reason to stop.
    fs::write(data.join("skills.json"), "{").unwrap();
    assert_eq!(Choices::load(&data.join("skills.json")), Choices::default());
}
