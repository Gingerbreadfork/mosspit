//! A command the app handles must also be allowed, or the built app refuses it.

const LIB: &str = include_str!("lib.rs");
const BUILD: &str = include_str!("../build.rs");
const CAPABILITIES: [&str; 2] = [
    include_str!("../capabilities/default.json"),
    include_str!("../capabilities/desktop.json"),
];

fn handled() -> Vec<String> {
    let start = LIB.find("generate_handler![").expect("the handler list");
    let list = &LIB[start..];
    let list = &list[..list.find("])").expect("the end of the handler list")];
    list.lines()
        .filter_map(|line| line.trim().strip_prefix("commands::"))
        .map(|name| name.trim_end_matches(',').to_owned())
        .collect()
}

#[test]
fn every_handled_command_is_in_the_allow_list_and_a_capability() {
    let handled = handled();
    assert!(handled.len() > 10, "the handler list was not read");
    for name in handled {
        assert!(
            BUILD.contains(&format!("\"{name}\"")),
            "{name} is missing from build.rs"
        );
        let permission = format!("\"allow-{}\"", name.replace('_', "-"));
        assert!(
            CAPABILITIES.iter().any(|file| file.contains(&permission)),
            "{name} is missing from the capability files"
        );
    }
}

/// Links in replies are the only thing the window opens, and they are web and mail links.
#[test]
fn the_window_may_open_web_and_mail_links_and_nothing_else() {
    let mut opener = Vec::new();
    for file in CAPABILITIES {
        let capability: serde_json::Value = serde_json::from_str(file).unwrap();
        for permission in capability["permissions"].as_array().unwrap() {
            let name = permission
                .as_str()
                .or_else(|| permission["identifier"].as_str())
                .unwrap();
            if name.starts_with("opener:") {
                opener.push(permission.clone());
            }
        }
    }
    assert_eq!(
        opener,
        [serde_json::json!({
            "identifier": "opener:allow-open-url",
            "allow": [{ "url": "http://*" }, { "url": "https://*" }, { "url": "mailto:*" }]
        })]
    );
}
