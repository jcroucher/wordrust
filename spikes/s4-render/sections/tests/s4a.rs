//! E00-11 acceptance tests.

use std::path::Path;

use s4_sections::*;

fn theme() -> Theme {
    Theme::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../theme")).unwrap()
}

fn home() -> JsonTemplate {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../theme/templates/home.json"),
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn five_section_page_renders_from_json_template() {
    let exec = FakeExecutor::default();
    let page = theme().render_page(&home(), &exec).unwrap();
    assert_eq!(page.len(), 5);
    insta::assert_snapshot!(concat(&page));
}

#[test]
fn declared_queries_run_once_per_page_not_per_section() {
    let exec = FakeExecutor::default();
    theme().render_page(&home(), &exec).unwrap();
    // 3 declared query instances (featured, upcoming, news); featured and upcoming
    // both ask for events.upcoming@1 with limit 3, so 2 distinct queries in 1 batch.
    assert_eq!(exec.batches.get(), 1);
    assert_eq!(exec.queries.get(), 2);
}

#[test]
fn script_in_setting_is_escaped() {
    let page = theme()
        .render_page(&home(), &FakeExecutor::default())
        .unwrap();
    let hero = &page[0].html;
    assert!(!hero.contains("<script>"), "{hero}");
    assert!(hero.contains("&lt;script&gt;"), "{hero}");
}

#[test]
fn query_results_are_escaped_too() {
    let page = theme()
        .render_page(&home(), &FakeExecutor::default())
        .unwrap();
    let news = &page[4].html;
    assert!(
        news.contains("Short &lt;b&gt;excerpt&lt;&#x2f;b&gt;."),
        "{news}"
    );
}

#[test]
fn runaway_loop_stops_on_fuel_with_typed_error() {
    let mut t = theme();
    t.add_section("runaway", "{#- schema\nname = \"Runaway\"\n-#}{% for i in range(100000) %}{% for j in range(100000) %}x{% endfor %}{% endfor %}").unwrap();
    let tpl: JsonTemplate =
        serde_json::from_str(r#"{"sections":[{"id":"r","type":"runaway"}]}"#).unwrap();
    let started = std::time::Instant::now();
    let err = t.render_page(&tpl, &FakeExecutor::default()).unwrap_err();
    assert_eq!(
        err,
        RenderError::OutOfFuel {
            section: "r".into()
        }
    );
    assert!(
        started.elapsed().as_millis() < 500,
        "fuel stop took {:?}",
        started.elapsed()
    );
}

#[test]
fn deep_recursion_is_stopped() {
    let mut t = theme();
    t.add_section(
        "recurse",
        "{#- schema\nname = \"Recurse\"\n-#}{% macro r(n) %}{{ r(n + 1) }}{% endmacro %}{{ r(0) }}",
    )
    .unwrap();
    let tpl: JsonTemplate =
        serde_json::from_str(r#"{"sections":[{"id":"r","type":"recurse"}]}"#).unwrap();
    let err = t.render_page(&tpl, &FakeExecutor::default()).unwrap_err();
    assert!(
        matches!(
            err,
            RenderError::Template { .. } | RenderError::OutOfFuel { .. }
        ),
        "{err:?}"
    );
    println!("recursion error: {err:?}");
}

#[test]
fn undefined_variable_errors() {
    let mut t = theme();
    t.add_section("typo", "{#- schema\nname = \"Typo\"\n[settings]\nheading = { type = \"text\", default = \"x\" }\n-#}<h2>{{ section.settings.headng }}</h2>").unwrap();
    let tpl: JsonTemplate =
        serde_json::from_str(r#"{"sections":[{"id":"t","type":"typo"}]}"#).unwrap();
    let err = t.render_page(&tpl, &FakeExecutor::default()).unwrap_err();
    assert!(
        matches!(err, RenderError::Undefined { ref section, .. } if section == "t"),
        "{err:?}"
    );
}

#[test]
fn unknown_setting_and_out_of_range_fail_validation() {
    let t = theme();
    let tpl: JsonTemplate = serde_json::from_str(
        r#"{"sections":[{"id":"u","type":"upcoming-events","settings":{"cuont":3}}]}"#,
    )
    .unwrap();
    assert!(
        matches!(t.render_page(&tpl, &FakeExecutor::default()), Err(RenderError::InvalidSetting { ref key, .. }) if key == "cuont")
    );
    let tpl: JsonTemplate = serde_json::from_str(
        r#"{"sections":[{"id":"u","type":"upcoming-events","settings":{"count":99}}]}"#,
    )
    .unwrap();
    assert!(
        matches!(t.render_page(&tpl, &FakeExecutor::default()), Err(RenderError::InvalidSetting { ref key, .. }) if key == "count")
    );
}

#[test]
fn cacheability_comes_from_front_matter() {
    let page = theme()
        .render_page(&home(), &FakeExecutor::default())
        .unwrap();
    let by_id: std::collections::HashMap<_, _> =
        page.iter().map(|s| (s.id.as_str(), s.cache)).collect();
    assert_eq!(by_id["hero"], Cacheability::Public);
    assert_eq!(by_id["news"], Cacheability::PerRole);
    let mut t = theme();
    t.add_section("bare", "{#- schema\nname = \"Bare\"\n-#}<p>x</p>")
        .unwrap();
    assert_eq!(
        t.schema("bare").unwrap().cache,
        Cacheability::None,
        "default must be none"
    );
}

#[test]
fn front_matter_rejects_unknown_keys() {
    assert!(split_front_matter("{#- schema\nname = \"X\"\ncahce = \"public\"\n-#}x").is_err());
    assert!(split_front_matter("<p>no schema</p>").is_err());
}
