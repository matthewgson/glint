//! Built-in commands and System Settings shortcuts.
//!
//! The engine only knows *that* these exist and how to find them; the
//! platform layer decides how to execute a [`CommandId`].

/// Commands the front end knows how to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    LockScreen,
    Sleep,
    SleepDisplays,
    Restart,
    ShutDown,
    LogOut,
    EmptyTrash,
    ToggleDarkMode,
    ShowDesktop,
    OpenClaudeInTerminal,
    ReloadIndex,
    OpenConfig,
    QuitGlint,
    CheckForUpdates,
    ClipboardHistory,
    History,
    /// Change how long the history is kept (a row in the history view).
    KeepHistory,
    RestartGlint,
    /// Only offered while macOS keeps Safari's favorites from Glint.
    AllowBookmarks,
}

impl CommandId {
    /// Hard to undo, or ends your session: never the top hit for a couple
    /// of letters typed on the way to something else.
    pub fn is_destructive(self) -> bool {
        matches!(self, Self::Restart | Self::ShutDown | Self::LogOut | Self::EmptyTrash | Self::QuitGlint)
    }
}

pub struct Command {
    pub id: CommandId,
    pub title: &'static str,
    pub subtitle: &'static str,
    /// Extra words that should find this command.
    pub keywords: &'static str,
    /// SF Symbol name for the icon.
    pub symbol: &'static str,
}

pub const COMMANDS: &[Command] = &[
    Command { id: CommandId::LockScreen, title: "Lock Screen", subtitle: "System", keywords: "lock", symbol: "lock.fill" },
    Command { id: CommandId::Sleep, title: "Sleep", subtitle: "System", keywords: "suspend", symbol: "moon.zzz.fill" },
    Command { id: CommandId::SleepDisplays, title: "Sleep Displays", subtitle: "System", keywords: "screen off monitor", symbol: "display" },
    Command { id: CommandId::Restart, title: "Restart", subtitle: "System", keywords: "reboot", symbol: "arrow.clockwise.circle.fill" },
    Command { id: CommandId::ShutDown, title: "Shut Down", subtitle: "System", keywords: "power off shutdown", symbol: "power" },
    Command { id: CommandId::LogOut, title: "Log Out", subtitle: "System", keywords: "logout sign out", symbol: "rectangle.portrait.and.arrow.right" },
    Command { id: CommandId::EmptyTrash, title: "Empty Trash", subtitle: "Finder", keywords: "bin delete", symbol: "trash.fill" },
    Command { id: CommandId::ToggleDarkMode, title: "Toggle Dark Mode", subtitle: "Appearance", keywords: "light theme appearance night", symbol: "circle.lefthalf.filled" },
    Command { id: CommandId::ShowDesktop, title: "Show Desktop", subtitle: "Finder", keywords: "hide windows", symbol: "menubar.dock.rectangle" },
    Command { id: CommandId::OpenClaudeInTerminal, title: "Open Claude Code in Terminal", subtitle: "Claude Code", keywords: "ai chat agent cli", symbol: "terminal.fill" },
    Command { id: CommandId::ReloadIndex, title: "Reload Glint Index", subtitle: "Glint", keywords: "refresh rescan reindex", symbol: "arrow.triangle.2.circlepath" },
    Command { id: CommandId::OpenConfig, title: "Open Glint Settings", subtitle: "Glint", keywords: "config preferences toml", symbol: "gearshape.fill" },
    Command { id: CommandId::ClipboardHistory, title: "Clipboard History", subtitle: "Glint", keywords: "clip clipboard paste copied pasteboard", symbol: "doc.on.clipboard" },
    Command { id: CommandId::History, title: "History", subtitle: "What you asked and searched for", keywords: "past recent previous again reuse questions searches", symbol: "clock.arrow.circlepath" },
    Command { id: CommandId::RestartGlint, title: "Restart Glint", subtitle: "Glint", keywords: "relaunch refresh reopen", symbol: "arrow.clockwise" },
    Command { id: CommandId::AllowBookmarks, title: "Allow Safari Favorites", subtitle: "Turn on Full Disk Access for Glint", keywords: "bookmarks favorites sites sync", symbol: "bookmark.fill" },
    Command { id: CommandId::CheckForUpdates, title: "Check for Glint Updates", subtitle: "Glint", keywords: "update upgrade version", symbol: "arrow.down.circle" },
    Command { id: CommandId::QuitGlint, title: "Quit Glint", subtitle: "Glint", keywords: "exit", symbol: "xmark.circle.fill" },
];

/// A System Settings pane reachable through an `x-apple.systempreferences:` URL.
pub struct SettingsPane {
    pub title: &'static str,
    pub keywords: &'static str,
    pub id: &'static str,
    pub symbol: &'static str,
}

impl SettingsPane {
    pub fn url(&self) -> String {
        format!("x-apple.systempreferences:{}", self.id)
    }
}

pub const SETTINGS: &[SettingsPane] = &[
    SettingsPane { title: "Wi-Fi", keywords: "wifi wireless internet", id: "com.apple.wifi-settings-extension", symbol: "wifi" },
    SettingsPane { title: "Bluetooth", keywords: "airpods headphones", id: "com.apple.BluetoothSettings", symbol: "dot.radiowaves.left.and.right" },
    SettingsPane { title: "Network", keywords: "ethernet vpn proxy dns", id: "com.apple.Network-Settings.extension", symbol: "network" },
    SettingsPane { title: "Displays", keywords: "monitor resolution screen brightness night shift", id: "com.apple.Displays-Settings.extension", symbol: "display" },
    SettingsPane { title: "Sound", keywords: "audio volume output input microphone", id: "com.apple.Sound-Settings.extension", symbol: "speaker.wave.2.fill" },
    SettingsPane { title: "Battery", keywords: "power energy charging", id: "com.apple.Battery-Settings.extension", symbol: "battery.100" },
    SettingsPane { title: "Keyboard", keywords: "shortcuts input sources key repeat", id: "com.apple.Keyboard-Settings.extension", symbol: "keyboard" },
    SettingsPane { title: "Trackpad", keywords: "gestures scroll click", id: "com.apple.Trackpad-Settings.extension", symbol: "rectangle.and.hand.point.up.left" },
    SettingsPane { title: "Mouse", keywords: "pointer scroll", id: "com.apple.Mouse-Settings.extension", symbol: "computermouse" },
    SettingsPane { title: "Privacy & Security", keywords: "permissions accessibility full disk access filevault", id: "com.apple.settings.PrivacySecurity.extension", symbol: "hand.raised.fill" },
    SettingsPane { title: "Notifications", keywords: "alerts banners", id: "com.apple.Notifications-Settings.extension", symbol: "bell.badge.fill" },
    SettingsPane { title: "Focus", keywords: "do not disturb dnd", id: "com.apple.Focus-Settings.extension", symbol: "moon.fill" },
    SettingsPane { title: "General", keywords: "about software", id: "com.apple.systempreferences.GeneralSettings", symbol: "gear" },
    SettingsPane { title: "Appearance", keywords: "dark mode light accent color", id: "com.apple.Appearance-Settings.extension", symbol: "circle.lefthalf.filled" },
    SettingsPane { title: "Desktop & Dock", keywords: "dock mission control hot corners stage manager", id: "com.apple.Desktop-Settings.extension", symbol: "menubar.dock.rectangle" },
    SettingsPane { title: "Wallpaper", keywords: "background desktop picture", id: "com.apple.Wallpaper-Settings.extension", symbol: "photo.fill" },
    SettingsPane { title: "Accessibility", keywords: "voiceover zoom", id: "com.apple.Accessibility-Settings.extension", symbol: "accessibility" },
    SettingsPane { title: "Control Center", keywords: "menu bar", id: "com.apple.ControlCenter-Settings.extension", symbol: "switch.2" },
    SettingsPane { title: "Lock Screen", keywords: "screen saver password", id: "com.apple.Lock-Screen-Settings.extension", symbol: "lock.fill" },
    SettingsPane { title: "Users & Groups", keywords: "accounts login", id: "com.apple.Users-Groups-Settings.extension", symbol: "person.2.fill" },
    SettingsPane { title: "Passwords", keywords: "keychain passkeys", id: "com.apple.Passwords-Settings.extension", symbol: "key.fill" },
    SettingsPane { title: "Internet Accounts", keywords: "email google icloud", id: "com.apple.Internet-Accounts-Settings.extension", symbol: "at" },
    SettingsPane { title: "Printers & Scanners", keywords: "print scan", id: "com.apple.Print-Scan-Settings.extension", symbol: "printer.fill" },
    SettingsPane { title: "Software Update", keywords: "upgrade macos", id: "com.apple.Software-Update-Settings.extension", symbol: "arrow.down.circle.fill" },
    SettingsPane { title: "Storage", keywords: "disk space", id: "com.apple.settings.Storage", symbol: "internaldrive.fill" },
    SettingsPane { title: "Date & Time", keywords: "clock timezone", id: "com.apple.Date-Time-Settings.extension", symbol: "clock.fill" },
    SettingsPane { title: "Login Items & Extensions", keywords: "startup launch at login", id: "com.apple.LoginItems-Settings.extension", symbol: "list.bullet" },
    SettingsPane { title: "Sharing", keywords: "airdrop file sharing remote login ssh", id: "com.apple.Sharing-Settings.extension", symbol: "folder.badge.person.crop" },
    SettingsPane { title: "Time Machine", keywords: "backup", id: "com.apple.Time-Machine-Settings.extension", symbol: "clock.arrow.circlepath" },
    SettingsPane { title: "Siri & Spotlight", keywords: "apple intelligence search", id: "com.apple.Siri-Settings.extension", symbol: "magnifyingglass" },
];
