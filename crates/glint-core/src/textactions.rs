//! Claude actions on selected text: fix grammar, translate, rephrase, …
//!
//! Select text in any app, open Glint, pick an action; Claude Code rewrites
//! the text and ↩ pastes the result over the selection. Built-ins below;
//! add your own in the config:
//!
//! ```toml
//! [[text_actions]]
//! title = "Translate to Korean"
//! instruction = "Translate the text into natural Korean."
//! keywords = "korean 한국어"
//! ```

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TextAction {
    pub title: String,
    /// What to do with the text, phrased as an instruction to Claude.
    pub instruction: String,
    /// Extra words that find the action (space-separated).
    #[serde(default)]
    pub keywords: String,
    /// The result replaces the selection (↩ pastes). `false` for answers
    /// *about* the text (summaries, explanations), which are shown, not pasted.
    #[serde(default = "yes")]
    pub replaces: bool,
}

fn yes() -> bool {
    true
}

const BUILT_IN: &[(&str, &str, &str, bool)] = &[
    ("Fix Spelling and Grammar", "Fix spelling, grammar and punctuation. Keep the wording, tone and formatting otherwise unchanged.", "grammar spelling typo proofread correct", true),
    ("Improve Writing", "Improve the writing: clearer, more concise and better flowing, keeping the meaning and the author's voice.", "rewrite edit polish", true),
    ("Make More Professional", "Rewrite in a professional tone suitable for work email.", "formal tone", true),
    ("Make Friendlier", "Rewrite in a warmer, friendlier tone.", "casual tone warm", true),
    ("Make Shorter", "Make it shorter, keeping the key points.", "shorten concise condense", true),
    ("Make Longer", "Expand it with more detail, keeping the tone.", "expand elaborate lengthen", true),
    ("Translate to English", "Translate into natural English. If it already is English, improve it instead.", "translate english", true),
    ("Summarize", "Summarize the key points as a few short bullet points.", "summary tldr", false),
    ("Explain", "Explain this clearly and briefly, as to a smart non-expert.", "explain meaning what", false),
];

/// Built-ins followed by the config's own (which can override a built-in
/// by using the same title).
pub fn resolve(config: &[TextAction]) -> Vec<TextAction> {
    let mut all: Vec<TextAction> = BUILT_IN
        .iter()
        .map(|&(t, i, k, r)| TextAction { title: t.into(), instruction: i.into(), keywords: k.into(), replaces: r })
        .collect();
    for a in config {
        match all.iter_mut().find(|b| b.title.eq_ignore_ascii_case(&a.title)) {
            Some(b) => *b = a.clone(),
            None => all.push(a.clone()),
        }
    }
    all
}

/// Appended to Claude Code's system prompt for text actions.
pub const SYSTEM: &str = "You are a text transformation tool inside a launcher. Do not use tools. \
Reply with only the result: no preamble, no explanation, no quotation marks, no code fences \
(unless the input itself is code). Preserve the input's language unless asked to translate, and \
keep its line breaks and Markdown/LaTeX markup.";

/// Claude Code settings for a text action: the text model, no tools, no
/// MCP servers or skills (fast start), the [`SYSTEM`] prompt.
pub fn claude_config(base: &crate::config::ClaudeConfig) -> (crate::config::ClaudeConfig, Vec<String>) {
    let mut cfg = base.clone();
    if !cfg.text_model.is_empty() {
        cfg.model = cfg.text_model.clone();
    }
    cfg.allowed_tools.clear();
    cfg.permission_mode.clear();
    cfg.append_system_prompt = SYSTEM.into();
    let args = ["--tools", "", "--strict-mcp-config", "--disable-slash-commands"].map(String::from).to_vec();
    (cfg, args)
}

impl TextAction {
    pub fn prompt(&self, text: &str) -> String {
        format!("{}\n\nText:\n<<<\n{}\n>>>", self.instruction, text.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_overrides_and_adds() {
        #[derive(Deserialize)]
        struct C {
            text_actions: Vec<TextAction>,
        }
        let c: C = toml::from_str(
            r#"
            [[text_actions]]
            title = "Translate to Korean"
            instruction = "Translate into Korean."
            [[text_actions]]
            title = "summarize"
            instruction = "One sentence."
            replaces = false
            "#,
        )
        .unwrap();
        let all = resolve(&c.text_actions);
        assert_eq!(all.len(), BUILT_IN.len() + 1);
        assert!(all.iter().any(|a| a.title == "Translate to Korean" && a.replaces));
        assert_eq!(all.iter().find(|a| a.title.eq_ignore_ascii_case("summarize")).unwrap().instruction, "One sentence.");
        let p = all[0].prompt("teh cat\n");
        assert!(p.starts_with("Fix spelling") && p.ends_with("<<<\nteh cat\n>>>"));
    }
}
