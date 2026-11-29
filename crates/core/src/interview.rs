//! The interview that drafts a bot's role and instructions: its prompts, the text sent to
//! the model, and the reading of the model's replies.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::identity::{INSTRUCTIONS_LENGTH, ROLE_LENGTH};
use crate::ids::BackendId;

/// The system text for asking questions.
pub const QUESTIONS_PROMPT: &str = r#"You are helping someone set up an AI assistant. They will tell you what they want it to do. The assistant may already have a role and instructions.

Ask the three or four questions whose answers would most change how the assistant should work. Good questions are about concrete choices: what to do first, what never to do, how much to do without asking, how long and how detailed answers should be. Do not ask about anything they already told you. Do not ask for a name.

Write each question as one short sentence in the assistant's own voice, speaking to the person, such as "Should I change files myself, or only suggest changes?" When a question has a few likely answers, add two to four short choices.

Reply with JSON only, in exactly this shape:
{"questions":[{"question":"...","choices":["...","..."]},{"question":"...","choices":[]}]}"#;

/// The system text for writing the draft.
pub const DRAFT_PROMPT: &str = r#"You are writing the role and instructions for an AI assistant, from what the person who will use it has told you.

The role is one line of at most eight words that says what the assistant is for. Start it with a verb, such as "Reviews pull requests" or "Plans errands and chores".

The instructions are addressed to the assistant as "you". Do not say who it is or what its role is, because its name and role are sent to it separately. Write short plain paragraphs: what to do and in what order, what to leave alone, when to ask first, and how to answer. Stay under 150 words. Use only what the person said. Do not invent requirements and do not mention these questions.

Reply with JSON only, in exactly this shape:
{"role":"...","instructions":"..."}"#;

/// The line added to the user text when the model is asked again.
pub const RETRY_LINE: &str = "Your last reply could not be read. Reply with the JSON only.";

/// The error when neither reply could be read.
pub const UNREADABLE: &str =
    "The model's answer couldn't be read. Try again, or write the role and instructions yourself.";

pub const MAX_QUESTIONS: usize = 4;
pub const MAX_CHOICES: usize = 4;
pub const CHOICE_LENGTH: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InterviewQuestion {
    pub question: String,
    /// Likely answers to offer. Empty when the question wants the person's own words.
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InterviewAnswer {
    pub question: String,
    /// Empty when the person skipped the question.
    pub answer: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InterviewDraft {
    pub role: String,
    pub instructions: String,
}

/// What the model is told about the bot being set up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InterviewContext {
    pub backend: BackendId,
    pub model: Option<String>,
    pub name: String,
    /// What the person wants the bot to do, in their own words.
    pub goal: String,
    /// The role and instructions the editor holds now, possibly empty.
    pub role: String,
    pub instructions: String,
    /// The questions asked so far with what the person replied.
    pub answers: Vec<InterviewAnswer>,
}

/// The user text for both calls, one fact per line, leaving out what is empty.
/// `None` when the goal is empty.
pub fn user_text(context: &InterviewContext) -> Option<String> {
    let goal = context.goal.trim();
    if goal.is_empty() {
        return None;
    }
    let mut lines = vec![format!("What I want the assistant to do: {goal}")];
    let name = context.name.trim();
    if !name.is_empty() {
        lines.push(format!("Its name: {name}"));
    }
    let role = context.role.trim();
    if !role.is_empty() {
        lines.push(format!("Its role so far: {role}"));
    }
    let instructions = context.instructions.trim();
    if !instructions.is_empty() {
        lines.push("Its instructions so far:".to_owned());
        lines.push(instructions.to_owned());
    }
    let answered: Vec<(&str, &str)> = context
        .answers
        .iter()
        .map(|pair| (pair.question.trim(), pair.answer.trim()))
        .filter(|(question, answer)| !question.is_empty() && !answer.is_empty())
        .collect();
    if !answered.is_empty() {
        lines.push("What I have answered so far:".to_owned());
        for (question, answer) in answered {
            lines.push(format!("Q: {question}"));
            lines.push(format!("A: {answer}"));
        }
    }
    Some(lines.join("\n"))
}

/// The user text for a second try after an unreadable reply.
pub fn retry_text(user: &str) -> String {
    format!("{user}\n{RETRY_LINE}")
}

/// The questions in a reply, cleaned, or `None` when the reply can't be read.
pub fn read_questions(reply: &str) -> Option<Vec<InterviewQuestion>> {
    let object = find_object(reply, &["questions"])?;
    let mut questions = Vec::new();
    for item in object.get("questions")?.as_array()? {
        let (question, choices) = match item {
            Value::String(question) => (question.as_str(), &[][..]),
            Value::Object(fields) => (
                fields.get("question").and_then(Value::as_str).unwrap_or(""),
                fields
                    .get("choices")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice),
            ),
            _ => continue,
        };
        let question = question.trim();
        if question.is_empty() {
            continue;
        }
        questions.push(InterviewQuestion {
            question: question.to_owned(),
            choices: clean_choices(choices),
        });
        if questions.len() == MAX_QUESTIONS {
            break;
        }
    }
    (!questions.is_empty()).then_some(questions)
}

/// Choices trimmed, without empty, repeated or overlong ones, at most four.
fn clean_choices(choices: &[Value]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for choice in choices.iter().filter_map(Value::as_str) {
        let choice = choice.trim();
        let repeated = kept.iter().any(|seen| seen.eq_ignore_ascii_case(choice));
        if choice.is_empty() || repeated || choice.chars().count() > CHOICE_LENGTH {
            continue;
        }
        kept.push(choice.to_owned());
        if kept.len() == MAX_CHOICES {
            break;
        }
    }
    kept
}

/// The draft in a reply, cleaned, or `None` when the reply can't be read.
pub fn read_draft(reply: &str) -> Option<InterviewDraft> {
    let object = find_object(reply, &["role", "instructions"])?;
    let role = clean_role(object.get("role")?.as_str()?);
    let instructions = object.get("instructions")?.as_str()?.trim();
    if instructions.is_empty() || instructions.chars().count() > INSTRUCTIONS_LENGTH {
        return None;
    }
    Some(InterviewDraft {
        role,
        instructions: instructions.to_owned(),
    })
}

/// A role as one trimmed line with no closing full stop, cut at a word to fit the editor.
fn clean_role(role: &str) -> String {
    let line = role.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = line.strip_suffix('.').unwrap_or(&line).trim_end();
    if line.chars().count() <= ROLE_LENGTH {
        return line.to_owned();
    }
    let mut cut = String::new();
    for word in line.split(' ') {
        let longer = if cut.is_empty() {
            word.chars().count()
        } else {
            cut.chars().count() + 1 + word.chars().count()
        };
        if longer > ROLE_LENGTH {
            break;
        }
        if !cut.is_empty() {
            cut.push(' ');
        }
        cut.push_str(word);
    }
    if cut.is_empty() {
        // A single word too long to fit is cut where the limit falls.
        cut = line.chars().take(ROLE_LENGTH).collect();
    }
    cut
}

/// The last outermost JSON object in the text that has every one of the keys.
/// The last one wins because reasoning before the answer may echo the requested shape.
fn find_object(text: &str, keys: &[&str]) -> Option<serde_json::Map<String, Value>> {
    let mut found = None;
    let mut at = 0;
    while let Some(offset) = text[at..].find('{') {
        let start = at + offset;
        let mut stream = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        match stream.next() {
            Some(Ok(Value::Object(object))) if keys.iter().all(|key| object.contains_key(*key)) => {
                at = start + stream.byte_offset();
                found = Some(object);
            }
            _ => at = start + 1,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> InterviewContext {
        InterviewContext {
            backend: BackendId::new("b1"),
            model: None,
            name: String::new(),
            goal: "Review my pull requests".into(),
            role: String::new(),
            instructions: String::new(),
            answers: Vec::new(),
        }
    }

    fn texts(questions: &[InterviewQuestion]) -> Vec<&str> {
        questions.iter().map(|q| q.question.as_str()).collect()
    }

    const PLAIN: &str = r#"{"questions":[{"question":"Should I fix things myself?","choices":["Yes","No"]},{"question":"How long should reviews be?","choices":[]}]}"#;

    #[test]
    fn the_user_text_holds_only_the_goal_when_nothing_else_is_known() {
        assert_eq!(
            user_text(&context()).unwrap(),
            "What I want the assistant to do: Review my pull requests"
        );
    }

    #[test]
    fn the_user_text_lists_every_known_fact_in_order() {
        let mut context = context();
        context.name = " Fern ".into();
        context.role = "Reviews code".into();
        context.instructions = "Be brief.\nBe kind.".into();
        context.answers = vec![
            InterviewAnswer {
                question: "Fix things?".into(),
                answer: "Only suggest".into(),
            },
            InterviewAnswer {
                question: "Skipped one?".into(),
                answer: "  ".into(),
            },
            InterviewAnswer {
                question: "How long?".into(),
                answer: "Short".into(),
            },
        ];
        assert_eq!(
            user_text(&context).unwrap(),
            "What I want the assistant to do: Review my pull requests\n\
             Its name: Fern\n\
             Its role so far: Reviews code\n\
             Its instructions so far:\n\
             Be brief.\nBe kind.\n\
             What I have answered so far:\n\
             Q: Fix things?\n\
             A: Only suggest\n\
             Q: How long?\n\
             A: Short"
        );
    }

    #[test]
    fn only_skipped_answers_leave_out_the_answers_heading() {
        let mut context = context();
        context.answers = vec![InterviewAnswer {
            question: "Fix things?".into(),
            answer: String::new(),
        }];
        assert!(!user_text(&context).unwrap().contains("answered"));
    }

    #[test]
    fn an_empty_goal_has_no_user_text() {
        let mut context = context();
        context.goal = " \n".into();
        assert_eq!(user_text(&context), None);
    }

    #[test]
    fn the_retry_adds_one_line_at_the_end() {
        assert_eq!(
            retry_text("What I want the assistant to do: x"),
            "What I want the assistant to do: x\nYour last reply could not be read. Reply with the JSON only."
        );
    }

    #[test]
    fn questions_are_read_from_plain_json() {
        let questions = read_questions(PLAIN).unwrap();
        assert_eq!(
            questions,
            [
                InterviewQuestion {
                    question: "Should I fix things myself?".into(),
                    choices: vec!["Yes".into(), "No".into()],
                },
                InterviewQuestion {
                    question: "How long should reviews be?".into(),
                    choices: vec![],
                },
            ]
        );
    }

    #[test]
    fn questions_are_read_from_fenced_json() {
        let reply = format!("```json\n{PLAIN}\n```");
        assert_eq!(read_questions(&reply).unwrap().len(), 2);
    }

    #[test]
    fn questions_are_read_from_json_with_prose_around_it() {
        let reply = format!("Here are my questions:\n\n{PLAIN}\n\nLet me know if that helps!");
        assert_eq!(read_questions(&reply).unwrap().len(), 2);
    }

    #[test]
    fn questions_are_read_after_reasoning_that_echoes_the_shape() {
        let reply = format!(
            "<think>I must reply as {{\"questions\":[{{\"question\":\"...\",\"choices\":[]}}]}} with care.</think>\n{PLAIN}"
        );
        assert_eq!(
            texts(&read_questions(&reply).unwrap()),
            ["Should I fix things myself?", "How long should reviews be?"]
        );
    }

    #[test]
    fn a_reply_without_the_expected_key_cannot_be_read() {
        assert_eq!(read_questions(r#"{"items":[{"question":"A?"}]}"#), None);
        assert_eq!(read_questions("I have no questions."), None);
        assert_eq!(read_questions(r#"{"questions": ["A?""#), None);
    }

    #[test]
    fn questions_are_trimmed_and_empty_ones_dropped() {
        let reply = r#"{"questions":[{"question":"  A?  "},{"question":"  "},{"question":"B?","choices":null}]}"#;
        assert_eq!(texts(&read_questions(reply).unwrap()), ["A?", "B?"]);
    }

    #[test]
    fn questions_given_as_plain_strings_are_read() {
        let reply = r#"{"questions":["A?","B?"]}"#;
        assert_eq!(texts(&read_questions(reply).unwrap()), ["A?", "B?"]);
    }

    #[test]
    fn at_most_four_questions_are_kept() {
        let reply = r#"{"questions":[{"question":"1?"},{"question":""},{"question":"2?"},{"question":"3?"},{"question":"4?"},{"question":"5?"}]}"#;
        assert_eq!(
            texts(&read_questions(reply).unwrap()),
            ["1?", "2?", "3?", "4?"]
        );
    }

    #[test]
    fn a_reply_with_no_question_left_cannot_be_read() {
        assert_eq!(read_questions(r#"{"questions":[]}"#), None);
        assert_eq!(read_questions(r#"{"questions":[{"question":" "}]}"#), None);
    }

    #[test]
    fn choices_are_trimmed_and_empty_or_repeated_ones_dropped() {
        let reply = r#"{"questions":[{"question":"A?","choices":[" Yes ","","yes","No",3,"No"]}]}"#;
        assert_eq!(read_questions(reply).unwrap()[0].choices, ["Yes", "No"]);
    }

    #[test]
    fn choices_longer_than_eighty_characters_are_dropped() {
        let long = "x".repeat(81);
        let fits = "y".repeat(80);
        let reply =
            format!(r#"{{"questions":[{{"question":"A?","choices":["{long}","{fits}"]}}]}}"#);
        assert_eq!(read_questions(&reply).unwrap()[0].choices, [fits]);
    }

    #[test]
    fn at_most_four_choices_are_kept() {
        let reply = r#"{"questions":[{"question":"A?","choices":["1","2","3","4","5"]}]}"#;
        assert_eq!(
            read_questions(reply).unwrap()[0].choices,
            ["1", "2", "3", "4"]
        );
    }

    #[test]
    fn a_draft_is_read_from_fenced_json_after_prose() {
        let reply = "Sure.\n```json\n{\"role\":\"Reviews pull requests\",\"instructions\":\"  Read the diff first.\\n\\nAsk before pushing.  \"}\n```";
        assert_eq!(
            read_draft(reply).unwrap(),
            InterviewDraft {
                role: "Reviews pull requests".into(),
                instructions: "Read the diff first.\n\nAsk before pushing.".into(),
            }
        );
    }

    #[test]
    fn a_draft_role_becomes_one_line_without_a_closing_full_stop() {
        let reply = r#"{"role":"  Reviews pull\nrequests. ","instructions":"Be brief."}"#;
        assert_eq!(read_draft(reply).unwrap().role, "Reviews pull requests");
    }

    #[test]
    fn a_long_draft_role_is_cut_at_the_last_word_that_fits() {
        let words = "Reviews Rust pull requests carefully and thoroughly for safety, style, speed and clarity always";
        assert!(words.len() > 80);
        let reply = format!(r#"{{"role":"{words}","instructions":"Be brief."}}"#);
        let role = read_draft(&reply).unwrap().role;
        assert_eq!(
            role,
            "Reviews Rust pull requests carefully and thoroughly for safety, style, speed and"
        );
        assert!(role.chars().count() <= 80);
    }

    #[test]
    fn a_single_word_role_too_long_to_fit_is_cut_at_the_limit() {
        let word = "a".repeat(100);
        let reply = format!(r#"{{"role":"{word}","instructions":"Be brief."}}"#);
        assert_eq!(read_draft(&reply).unwrap().role, "a".repeat(80));
    }

    #[test]
    fn a_draft_with_empty_or_overlong_instructions_cannot_be_read() {
        assert_eq!(read_draft(r#"{"role":"Helps","instructions":"  "}"#), None);
        let long = "x".repeat(20_001);
        let reply = format!(r#"{{"role":"Helps","instructions":"{long}"}}"#);
        assert_eq!(read_draft(&reply), None);
        let fits = "x".repeat(20_000);
        let reply = format!(r#"{{"role":"Helps","instructions":"{fits}"}}"#);
        assert!(read_draft(&reply).is_some());
    }

    #[test]
    fn a_draft_missing_a_key_cannot_be_read() {
        assert_eq!(read_draft(r#"{"instructions":"Be brief."}"#), None);
        assert_eq!(read_draft(r#"{"role":"Helps"}"#), None);
    }
}
