//! Argument parsing for the architecture gate's command line.

use super::USAGE;

pub(crate) struct ParsedArgs {
    pub(crate) metadata: Option<String>,
    pub(crate) self_test: bool,
}

pub(crate) fn parse_args(args: &[String]) -> Result<ParsedArgs, String> {
    let mut metadata: Option<String> = None;
    let mut self_test = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--self-test" {
            self_test = true;
        } else if arg == "--metadata" {
            let Some(value) = args.get(index + 1) else {
                return Err(format!("--metadata needs a path\n{USAGE}"));
            };
            metadata = Some(value.clone());
            index += 1;
        } else if let Some(value) = arg.strip_prefix("--metadata=") {
            if value.is_empty() {
                return Err(format!("--metadata needs a path\n{USAGE}"));
            }
            metadata = Some(value.to_owned());
        } else {
            return Err(format!(
                "unknown argument {}\n{USAGE}",
                serde_json::to_string(arg).unwrap_or_else(|_| "\"\"".to_owned())
            ));
        }
        index += 1;
    }
    if self_test && metadata.as_deref().is_some_and(|path| !path.is_empty()) {
        return Err(format!(
            "--self-test and --metadata are alternatives\n{USAGE}"
        ));
    }
    Ok(ParsedArgs {
        metadata,
        self_test,
    })
}
