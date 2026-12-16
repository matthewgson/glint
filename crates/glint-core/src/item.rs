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
    /// Copy text to the clipboard (calculator results).
    Copy(String),
    /// Run a built-in command.
    Command(CommandId),
    /// Switch to the Claude Code pane with this prompt.
    AskClaude(String),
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
    /// "Ask Claude").
    pub fn key(&self) -> Option<String> {
        match &self.action {
            Action::Open(p) => Some(p.to_string_lossy().into_owned()),
            Action::OpenUrl(u) => Some(format!("url:{u}")),
            Action::Command(id) => Some(format!("cmd:{id:?}")),
            Action::Copy(_) | Action::AskClaude(_) => None,
        }
    }
}
