use std::path::PathBuf;

use crate::commands::CommandId;

/// What kind of thing a result is. Drives the section it lands in, its icon
/// and the default action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Calculator,
    Application,
    Setting,
    Command,
    Folder,
    File,
    Claude,
    /// A search shortcut (`gs …` → Google Scholar).
    Web,
    /// A favorite site (`[sites]` in the config).
    Site,
    /// An address you typed (`yahoo.com`).
    Address,
    /// A Claude action on the selected text.
    TextAction,
    /// A clipboard history entry.
    Clip,
    /// Something you asked or searched for before.
    Past,
    /// A word in the Mac's dictionaries.
    Dictionary,
}

impl Kind {
    pub fn section_title(self) -> &'static str {
        match self {
            Kind::Calculator => "Calculator",
            Kind::Application => "Applications",
            Kind::Setting | Kind::Command => "Commands",
            Kind::Folder => "Folders",
            Kind::File => "Files",
            Kind::Claude => "Claude Code",
            Kind::Web => "Web Search",
            Kind::Site => "Sites",
            Kind::Address => "Address",
            Kind::TextAction => "Selected Text",
            Kind::Clip => "Clipboard History",
            Kind::Past => "History",
            Kind::Dictionary => "Dictionary",
        }
    }
}

/// What pressing Return on an item does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Open a file, folder or application with the default handler.
    Open(PathBuf),
    /// Open a URL (System Settings panes use `x-apple.systempreferences:`).
    OpenUrl(String),
    /// Search the web for `query`: open `url`, at `place` ("Google AI").
    Search { place: String, query: String, url: String },
    /// Copy text to the clipboard (calculator results).
    Copy(String),
    /// Run a built-in command.
    Command(CommandId),
    /// Switch to the Claude Code pane with this prompt.
    AskClaude(String),
    /// Run the Claude text action with this title on the selected text.
    TextAction(String),
    /// Paste (or copy) the clipboard history entry with this id.
    Paste(u64),
    /// Replace the search text (a shortcut keyword: `gs ` then the query).
    Fill(String),
}

/// One row in the results list.
#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub action: Action,
    /// Path to draw the icon from (apps, files, folders). `None` uses a symbol.
    pub icon_path: Option<PathBuf>,
    /// SF Symbol name used when there is no `icon_path`.
    pub symbol: Option<&'static str>,
    /// Higher is better. Only comparable within one query.
    pub score: u32,
    /// Char indices in `title` that matched the query (for fzf-style highlighting).
    pub highlights: Vec<u32>,
}

impl Item {
    /// The filesystem path behind this item, if any.
    pub fn path(&self) -> Option<&PathBuf> {
        match &self.action {
            Action::Open(p) => Some(p),
            _ => None,
        }
    }

    /// Stable identity for learning which item was picked for a query.
    /// `None` for results that only make sense for one query (calculator,
    /// web searches, "Ask Claude").
    pub fn key(&self) -> Option<String> {
        match &self.action {
            Action::Open(p) => Some(p.to_string_lossy().into_owned()),
            // Where you go is your browser's to remember.
            Action::OpenUrl(_) if self.kind == Kind::Address => None,
            Action::OpenUrl(u) => Some(format!("url:{u}")),
            // A row of the history view, not something you search for.
            Action::Command(CommandId::KeepHistory) => None,
            Action::Command(id) => Some(format!("cmd:{id:?}")),
            Action::TextAction(t) => Some(format!("text:{t}")),
            Action::Fill(_) if self.kind == Kind::Past => None,
            Action::Fill(t) => Some(format!("fill:{t}")),
            // Every web search has its own URL: nothing to learn. The history
            // keeps them, for as long as you want (`history.rs`).
            Action::Search { .. } => None,
            Action::Copy(_) | Action::AskClaude(_) | Action::Paste(_) => None,
        }
    }
}
