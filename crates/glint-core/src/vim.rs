//! Vim keys: Normal-mode key sequences (`5j`, `gg`, `yy`, `dd`) and
//! `:` commands, independent of the UI.
//!
//! Keys are named as in Vim's docs: `j`, `G`, `<C-d>`, `<CR>`, `<Esc>`.

/// What a Normal-mode key sequence asks for. The app decides what each
/// means in the current view (results list, clipboard, Claude, dictionary).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Down(usize),
    Up(usize),
    /// `gg`, or `5G` → `Row(5)`.
    Top,
    Bottom,
    Row(usize),
    HalfDown,
    HalfUp,
    PageDown,
    PageUp,
    /// `l`, `o`, `<CR>`.
    Open,
    /// `O`: new instance (a folder: terminal there).
    OpenAlt,
    /// `-`: reveal in Finder (vim-vinegar's "up to the parent").
    Reveal,
    /// `yy`, `Y`.
    Yank,
    /// `p`: put (the clipboard into the query; in clipboard history, paste).
    Put,
    /// `dd`, `x`: delete (clipboard history).
    Delete,
    /// `m`: mark (pin, in clipboard history).
    Mark,
    /// `i`, `a`, `I`, `A`.
    Insert,
    Append,
    InsertStart,
    AppendEnd,
    /// `cc`, `S`: clear the query and insert.
    Change,
    /// `/`: a fresh search.
    Search,
    /// `:`.
    Ex,
    /// `<C-r>`: what you asked and searched for, as in a shell.
    History,
    /// `?`.
    Help,
    /// `h`: back (from Claude, clipboard, a definition, help).
    Back,
    /// `q`, `ZZ`, `<Esc>`: close.
    Quit,
    /// `<Tab>`: ask Claude.
    Claude,
}

/// Normal-mode input: counts and two-key sequences.
#[derive(Default, Debug)]
pub struct Keys {
    pending: String,
}

impl Keys {
    /// What is waiting for more keys (`5`, `g`, `d`), for the status line.
    pub fn pending(&self) -> &str {
        &self.pending
    }

    pub fn reset(&mut self) {
        self.pending.clear();
    }

    /// Feed one key. `None` while a sequence is incomplete, or for keys
    /// that mean nothing (they are swallowed either way in Normal mode).
    pub fn feed(&mut self, key: &str) -> Option<Cmd> {
        // A count: digits (but a leading 0 is not a count).
        if key.len() == 1
            && key.chars().all(|c| c.is_ascii_digit())
            && !(key == "0" && self.count_digits().is_empty())
            && self.pending.chars().all(|c| c.is_ascii_digit())
        {
            self.pending.push_str(key);
            return None;
        }
        let count: Option<usize> = {
            let d = self.count_digits();
            (!d.is_empty()).then(|| d.parse().unwrap_or(1))
        };
        let prefix: String = self.pending.chars().skip_while(|c| c.is_ascii_digit()).collect();
        let n = count.unwrap_or(1);
        let cmd = match (prefix.as_str(), key) {
            ("", "j" | "<Down>" | "<C-n>" | "<C-j>") => Some(Cmd::Down(n)),
            ("", "k" | "<Up>" | "<C-p>" | "<C-k>") => Some(Cmd::Up(n)),
            ("", "G") => Some(count.map_or(Cmd::Bottom, Cmd::Row)),
            ("g", "g") => Some(count.map_or(Cmd::Top, Cmd::Row)),
            ("", "<C-d>") => Some(Cmd::HalfDown),
            ("", "<C-u>") => Some(Cmd::HalfUp),
            ("", "<C-f>") => Some(Cmd::PageDown),
            ("", "<C-b>") => Some(Cmd::PageUp),
            ("", "l" | "o" | "<CR>") => Some(Cmd::Open),
            ("", "O") => Some(Cmd::OpenAlt),
            ("", "-") => Some(Cmd::Reveal),
            ("y", "y") | ("", "Y") => Some(Cmd::Yank),
            ("", "p" | "P") => Some(Cmd::Put),
            ("d", "d") | ("", "x") => Some(Cmd::Delete),
            ("", "m") => Some(Cmd::Mark),
            ("", "i") => Some(Cmd::Insert),
            ("", "a") => Some(Cmd::Append),
            ("", "I") => Some(Cmd::InsertStart),
            ("", "A") => Some(Cmd::AppendEnd),
            ("c", "c") | ("", "S") => Some(Cmd::Change),
            ("", "/") => Some(Cmd::Search),
            ("", ":") => Some(Cmd::Ex),
            ("", "<C-r>") => Some(Cmd::History),
            ("", "?") => Some(Cmd::Help),
            ("", "h" | "<BS>") => Some(Cmd::Back),
            ("", "q" | "<Esc>") | ("Z", "Z") => Some(Cmd::Quit),
            ("", "<Tab>") => Some(Cmd::Claude),
            // Start of a two-key sequence.
            ("", "g" | "y" | "d" | "c" | "Z") => {
                self.pending.push_str(key);
                return None;
            }
            _ => None,
        };
        self.pending.clear();
        cmd
    }

    fn count_digits(&self) -> String {
        self.pending.chars().take_while(|c| c.is_ascii_digit()).collect()
    }
}

/// A `:` command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ex {
    /// `:q` — close the panel.
    Close,
    /// `:qa`, `:quit!` — quit Glint.
    QuitGlint,
    Restart,
    /// `:e`, `:config`.
    Config,
    Clipboard,
    /// `:his`, `:history`.
    History,
    Define(String),
    Update,
    Reload,
    Help,
    /// `:42`.
    Row(usize),
    /// `:set vim` / `:set novim` (this session).
    Vim(bool),
    Unknown(String),
}

pub fn parse_ex(line: &str) -> Ex {
    let line = line.trim().trim_start_matches(':').trim();
    let (cmd, arg) = line.split_once(' ').map_or((line, ""), |(c, a)| (c, a.trim()));
    if let Ok(n) = cmd.parse::<usize>() {
        return Ex::Row(n);
    }
    match cmd {
        "q" | "quit" | "x" | "wq" | "close" => Ex::Close,
        "qa" | "qall" | "quit!" | "q!" | "qa!" => Ex::QuitGlint,
        "restart" | "res" | "source" | "so" => Ex::Restart,
        "e" | "edit" | "config" | "settings" => Ex::Config,
        "clip" | "clipboard" | "reg" | "registers" => Ex::Clipboard,
        "his" | "history" => Ex::History,
        "define" | "def" | "dict" | "dictionary" if !arg.is_empty() => Ex::Define(arg.to_string()),
        "update" | "up" => Ex::Update,
        "reload" | "rescan" => Ex::Reload,
        "h" | "help" => Ex::Help,
        "set" if arg == "vim" => Ex::Vim(true),
        "set" if arg == "novim" => Ex::Vim(false),
        _ => Ex::Unknown(line.to_string()),
    }
}

/// The cheat sheet `?` and `:h` show: (keys, what) per section.
pub const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Modes",
        &[
            ("esc", "Insert → Normal; in Normal, close the panel"),
            ("i a I A", "back to Insert (at the cursor, after, at the start, at the end)"),
            ("cc S /", "clear the query and type a new one"),
            (":", "a command (:q :qa :restart :e :clip :his :define word :update :42 :set novim)"),
        ],
    ),
    (
        "Moving",
        &[
            ("j k", "down, up (5j moves five)"),
            ("gg G 5G", "first, last, fifth result"),
            ("⌃d ⌃u ⌃f ⌃b", "half page, page down/up (also scrolls answers and definitions)"),
            ("⌃j ⌃k ⌃n ⌃p", "down, up — in Insert mode too"),
        ],
    ),
    (
        "Acting",
        &[
            ("l o ↩", "open"),
            ("O", "open a new instance (a folder: terminal there)"),
            ("-", "reveal in Finder"),
            ("yy Y", "yank: the path, result, entry, answer or definition"),
            ("p", "put the clipboard in the query; in clipboard history, paste"),
            ("h", "back to search (from Claude, clipboard, a definition, help)"),
            ("⇥", "ask Claude"),
            ("⌘G ⇧⌘G ⌘Y", "search the web for the query: Google AI, Google, YouTube"),
            ("⌃R", "history: what you asked and searched for (also ↑ before anything else)"),
            ("⌘L", "go to the query as an address: yahoo.com, or just yahoo"),
            ("q ZZ", "close"),
        ],
    ),
    ("Clipboard history", &[("dd x", "delete the entry"), ("m", "mark (pin) it")]),
    (
        "History",
        &[
            ("l ↩", "put it back in the search field"),
            ("⇥ ⌘G ⇧⌘G ⌘Y", "send it to Claude, Google AI, Google, YouTube"),
            ("dd x", "forget it"),
        ],
    ),
    ("Insert mode", &[("⌃w", "delete the word before the cursor"), ("⌃u", "delete to the start")]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn run(keys: &[&str]) -> Vec<Cmd> {
        let mut k = Keys::default();
        keys.iter().filter_map(|key| k.feed(key)).collect()
    }

    #[test]
    fn motions_counts_and_sequences() {
        assert_eq!(run(&["j", "k", "<C-n>"]), [Cmd::Down(1), Cmd::Up(1), Cmd::Down(1)]);
        assert_eq!(run(&["5", "j"]), [Cmd::Down(5)]);
        assert_eq!(run(&["1", "2", "k"]), [Cmd::Up(12)]);
        assert_eq!(run(&["g", "g"]), [Cmd::Top]);
        assert_eq!(run(&["G"]), [Cmd::Bottom]);
        assert_eq!(run(&["3", "G"]), [Cmd::Row(3)]);
        assert_eq!(run(&["y", "y", "Y"]), [Cmd::Yank, Cmd::Yank]);
        assert_eq!(run(&["d", "d", "x"]), [Cmd::Delete, Cmd::Delete]);
        assert_eq!(run(&["c", "c"]), [Cmd::Change]);
        assert_eq!(run(&["Z", "Z"]), [Cmd::Quit]);
        // A broken sequence is dropped, and the next key starts afresh.
        assert_eq!(run(&["g", "x", "j"]), [Cmd::Down(1)]);
        assert_eq!(run(&["d", "j"]), []);
        // 0 alone is not a count.
        assert_eq!(run(&["<C-r>"]), [Cmd::History]);
        assert_eq!(run(&["0", "j"]), [Cmd::Down(1)]);
        assert_eq!(run(&["1", "0", "j"]), [Cmd::Down(10)]);
    }

    #[test]
    fn ex_commands() {
        assert_eq!(parse_ex(":q"), Ex::Close);
        assert_eq!(parse_ex("qa"), Ex::QuitGlint);
        assert_eq!(parse_ex(":42"), Ex::Row(42));
        assert_eq!(parse_ex(":define  serendipity "), Ex::Define("serendipity".into()));
        assert_eq!(parse_ex(":set novim"), Ex::Vim(false));
        assert_eq!(parse_ex(":e"), Ex::Config);
        assert_eq!(parse_ex(":his"), Ex::History);
        assert_eq!(parse_ex(":restart"), Ex::Restart);
        assert_eq!(parse_ex(":frobnicate"), Ex::Unknown("frobnicate".into()));
        assert_eq!(parse_ex(":define"), Ex::Unknown("define".into()));
    }
}
