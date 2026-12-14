use super::*;

// Removing the skip destination, serial labels, protected actions or visible primary enrollment
// would leave keyboard operators unable to find or safely use the same machine controls.
#[test]
fn panel_navigation_and_forms_preserve_operator_actions() {
    let mut first = facts();
    first.console_url = None;
    first.console_attempt = None;
    let html = page(&first, None, "test-boot").into_string();
    let body = html.split("<body").nth(1).unwrap();
    let first_link = body
        .split("<a ")
        .nth(1)
        .unwrap()
        .split("</a>")
        .next()
        .unwrap();
    assert!(
        first_link.contains("href=\"#content\""),
        "skip is the first link"
    );
    assert!(html.contains("data-machine-view=\"overview\" data-active-view=\"true\""));
    assert!(html.contains("data-machine-view=\"machine\""));
    assert!(
        html.contains("href=\"/activity\""),
        "the /activity alias stays in Work"
    );
    assert_eq!(html.matches("<h1").count(), 1);
    assert!(html.contains("<main id=\"content\" tabindex=\"-1\">"));
    assert!(html.contains("<label for=\"term-port\">Serial port</label>"));
    assert!(html.contains("<label for=\"term-baud\">Baud rate</label>"));
    assert!(html.contains(
        "class=\"final-btn\" href=\"/panel?view=machine#enroll-form\">Enroll this machine</a>"
    ));
    for (action, fields) in [
        (
            "/panel/enroll",
            vec![
                "panel_token",
                "console_url",
                "code",
                "force",
                "allow_plaintext",
            ],
        ),
        ("/api/panel/update", vec!["panel_token"]),
    ] {
        let form = html
            .split("<form ")
            .skip(1)
            .find(|form| form.contains(&format!("action=\"{action}\"")))
            .unwrap()
            .split("</form>")
            .next()
            .unwrap();
        for field in fields {
            assert!(
                form.contains(&format!("name=\"{field}\"")),
                "{action}: {field}"
            );
        }
        assert!(form.contains(&format!("value=\"{}\"", first.panel_token)));
    }
    assert!(
        !html.contains("id=\"sidebar-copy-status\""),
        "the sidebar copy action is gone"
    );
    assert!(html.contains("id=\"machine-copy-status\" role=\"status\""));
    assert!(
        !html.contains("id=\"copy-status\""),
        "copy-status id must be unique per instance"
    );
    let connected = page(&facts(), None, "test-boot").into_string();
    assert!(connected.contains(
            "class=\"final-btn\" href=\"https://console.example.test\" target=\"_blank\" rel=\"noopener noreferrer\">Open console</a>"
        ));
    let sections: Vec<_> = [
        "id=\"workspace-events\"",
        "id=\"terminal\"",
        "id=\"machine-details\"",
        "id=\"console-settings\"",
        "id=\"mcp\"",
        "id=\"maintenance\"",
        "id=\"machine-diagnostics\"",
    ]
    .iter()
    .map(|id| html.find(id).expect(id))
    .collect();
    assert!(sections.windows(2).all(|pair| pair[0] < pair[1]));
}
