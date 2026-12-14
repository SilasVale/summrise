use super::*;

/// The current Session's goal remains a badged claim in the document face, not an instruction.
#[test]
fn the_panel_goal_is_set_in_the_document_face() {
    let mut facts = facts();
    facts.sessions[0].goal = Some("ship the installer".to_owned());
    facts.sessions[0].goal_by = Some("token srm_7f".to_owned());
    let html = page(&facts, None, "test-boot").into_string();
    assert!(
        html.contains(r#"<p class="workspace-goal">"#),
        "the workspace draws the goal line: {html}"
    );
    assert!(html.contains("ship the installer"));
    let goal = rule(panel_workspace::WORKSPACE_COMPONENTS, ".workspace-goal");
    assert!(goal.contains("font-family:var(--font-serif)"));
}
