//! A bot's identity: its role and instructions, and the text sent to the model from them.

/// The longest role, in characters.
pub const ROLE_LENGTH: usize = 80;
/// The longest instructions, in characters.
pub const INSTRUCTIONS_LENGTH: usize = 20_000;

/// The text sent to the model ahead of the conversation, or `None` for a bot with no role
/// and no instructions.
pub fn compose(name: &str, role: &str, instructions: &str) -> Option<String> {
    if role.is_empty() && instructions.is_empty() {
        return None;
    }
    let mut text = name_and_role(name, role);
    if !instructions.is_empty() {
        text.push_str("\n\n");
        text.push_str(instructions);
    }
    Some(text)
}

/// The sentence naming the bot, and the one giving its role when it has one.
pub fn name_and_role(name: &str, role: &str) -> String {
    let mut text = format!("Your name is {name}.");
    if !role.is_empty() {
        text.push_str(" Your role: ");
        text.push_str(role);
        if !role.ends_with(['.', '!', '?']) {
            text.push('.');
        }
    }
    text
}

/// A role as one trimmed line: line breaks become spaces.
pub fn tidy_role(role: &str) -> String {
    role.replace("\r\n", " ")
        .replace(['\n', '\r'], " ")
        .trim()
        .to_owned()
}

/// Instructions trimmed at both ends.
pub fn tidy_instructions(instructions: &str) -> String {
    instructions.trim().to_owned()
}

/// A tidied role, or a sentence saying why it is too long.
pub fn checked_role(role: &str) -> Result<String, String> {
    let role = tidy_role(role);
    if role.chars().count() > ROLE_LENGTH {
        return Err(format!(
            "Keep the role to one line of {ROLE_LENGTH} characters or fewer."
        ));
    }
    Ok(role)
}

/// Tidied instructions, or a sentence saying why they are too long.
pub fn checked_instructions(instructions: &str) -> Result<String, String> {
    let instructions = tidy_instructions(instructions);
    if instructions.chars().count() > INSTRUCTIONS_LENGTH {
        return Err("Keep the instructions to 20,000 characters or fewer.".to_owned());
    }
    Ok(instructions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_with_no_role_or_instructions_sends_nothing() {
        assert_eq!(compose("Fern", "", ""), None);
    }

    #[test]
    fn a_role_alone_gets_a_full_stop() {
        assert_eq!(
            compose("Fern", "Reviews pull requests", "").as_deref(),
            Some("Your name is Fern. Your role: Reviews pull requests.")
        );
    }

    #[test]
    fn a_role_that_already_ends_a_sentence_keeps_its_ending() {
        for role in ["Reviews code.", "Asks why?", "Ships it!"] {
            assert_eq!(
                compose("Fern", role, ""),
                Some(format!("Your name is Fern. Your role: {role}"))
            );
        }
    }

    #[test]
    fn instructions_alone_follow_the_name_after_a_blank_line() {
        assert_eq!(
            compose("Fern", "", "Answer in one line.\nNo emoji.").as_deref(),
            Some("Your name is Fern.\n\nAnswer in one line.\nNo emoji.")
        );
    }

    #[test]
    fn a_role_and_instructions_come_together() {
        assert_eq!(
            compose("Fern", "Reviews pull requests", "Be brief.").as_deref(),
            Some("Your name is Fern. Your role: Reviews pull requests.\n\nBe brief.")
        );
    }

    #[test]
    fn a_role_becomes_one_trimmed_line() {
        assert_eq!(
            tidy_role("  Reviews\npull\r\nrequests \r"),
            "Reviews pull requests"
        );
    }

    #[test]
    fn a_role_over_the_limit_is_refused() {
        let at_limit = "a".repeat(ROLE_LENGTH);
        assert_eq!(checked_role(&format!(" {at_limit} ")), Ok(at_limit.clone()));
        let refused = checked_role(&format!("{at_limit}b")).unwrap_err();
        assert_eq!(
            refused,
            "Keep the role to one line of 80 characters or fewer."
        );
    }

    #[test]
    fn instructions_are_trimmed_and_limited() {
        assert_eq!(
            checked_instructions("\n  Be brief.\n\n"),
            Ok("Be brief.".to_owned())
        );
        let at_limit = "a".repeat(INSTRUCTIONS_LENGTH);
        assert_eq!(checked_instructions(&at_limit), Ok(at_limit.clone()));
        assert_eq!(
            checked_instructions(&format!("{at_limit}b")).unwrap_err(),
            "Keep the instructions to 20,000 characters or fewer."
        );
    }
}
