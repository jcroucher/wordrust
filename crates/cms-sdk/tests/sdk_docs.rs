//! E09-12: the SDK reference the agent gets in context stays small.

#[test]
fn sdk_docs_fit_the_context_budget() {
    let docs = include_str!("../SDK.md");
    // About four characters per token for English and code.
    let tokens = docs.len() / 4;
    assert!(tokens < 20_000, "SDK.md is about {tokens} tokens");
    for api in [
        "#[cms::command",
        "#[cms::query",
        "#[cms::on",
        "#[cms::job",
        "cms::export!",
        "MemSite",
    ] {
        assert!(docs.contains(api), "SDK.md doesn't document {api}");
    }
}
