// D2Gamma's own: mod-kit tooling.
//! The lifted PantherJavelin AI (`templates/ai-lift-panther-javelin`) is a mod folder whose `ai.toml` reads and holds the graph of AI row
//! 95.

use std::path::Path;

use d2_sim::rules::data_mod::AiRules;

#[test]
fn the_panther_javelin_lift_is_a_mod_folder_with_a_graph_that_reads() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/ai-lift-panther-javelin");
    let folder = d2_modkit::ModFolder::scan(&dir).unwrap();
    assert_eq!(folder.manifest.id, "ai-lift-panther-javelin");
    let paths: Vec<&str> = folder.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["files/ai.toml"], "the ai file and no game files");
    let text = std::fs::read_to_string(dir.join("files/ai.toml")).unwrap();
    let rules = AiRules::from_toml(&text).unwrap_or_else(|e| panic!("{e}"));
    assert!(rules.get(95).is_some(), "no graph for AI row 95");
    assert!(dir.join("README.md").is_file());
}
