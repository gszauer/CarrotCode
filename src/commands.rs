//! Every action of the menus and shortcuts, as one command set: a menu row shows a command's label and
//! chord, and a chord or a pick fires it into the app. The chords follow lite-xl for editing and Notepad++ for files
//! and search. `Cmd` is Command on the Mac and Ctrl elsewhere.

use craft::ui::contract::CommandSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, CommandSet)]
#[command(prefix = "carrot")]
#[non_exhaustive]
pub enum Cmd {
    // ---- File ----
    #[command(label = "New", default = "Cmd+N", icon = "new_file")]
    New,
    #[command(label = "Open…", default = "Cmd+O", icon = "folder_open")]
    Open,
    #[command(label = "Reload from Disk")]
    Reload,
    #[command(label = "Save", default = "Cmd+S", icon = "save")]
    Save,
    #[command(label = "Save As…", default = "Cmd+Alt+S")]
    SaveAs,
    #[command(label = "Save All", default = "Cmd+Shift+S")]
    SaveAll,
    #[command(label = "Close", default = "Cmd+W", icon = "close")]
    Close,
    #[command(label = "Close All", default = "Cmd+Shift+W")]
    CloseAll,
    #[command(label = "Close All but This")]
    CloseOthers,
    #[command(label = "Close All to the Left")]
    CloseLeft,
    #[command(label = "Close All to the Right")]
    CloseRight,
    #[command(label = "Close All Unchanged")]
    CloseUnchanged,
    #[command(label = "Reopen Closed File", default = "Cmd+Shift+T")]
    ReopenClosed,
    #[command(label = "Copy Full Path")]
    CopyPath,
    #[command(label = "Copy File Name")]
    CopyName,
    #[command(label = "Show in Folder")]
    Reveal,

    // ---- Edit ----
    #[command(label = "Undo", icon = "undo")]
    Undo,
    #[command(label = "Redo", icon = "redo")]
    Redo,
    #[command(label = "Cut", icon = "scissors")]
    Cut,
    #[command(label = "Copy", icon = "copy")]
    Copy,
    #[command(label = "Paste")]
    Paste,
    #[command(label = "Delete")]
    Delete,
    #[command(label = "Select All")]
    SelectAll,
    #[command(label = "Duplicate", default = "Cmd+Shift+D")]
    Duplicate,
    #[command(label = "Delete Line", default = "Cmd+Shift+K")]
    DeleteLine,
    #[command(label = "Move Line Up", default = "Ctrl+Shift+Up")]
    MoveLineUp,
    #[command(label = "Move Line Down", default = "Ctrl+Shift+Down")]
    MoveLineDown,
    #[command(label = "Join Lines", default = "Cmd+J")]
    JoinLines,
    #[command(label = "Insert Line Below", default = "Cmd+Enter")]
    InsertLineBelow,
    #[command(label = "Insert Line Above", default = "Cmd+Shift+Enter")]
    InsertLineAbove,
    #[command(label = "Indent", default = "Cmd+]")]
    Indent,
    #[command(label = "Unindent", default = "Cmd+[")]
    Unindent,
    #[command(label = "Toggle Line Comment", default = "Cmd+/")]
    ToggleComment,
    #[command(label = "Toggle Block Comment", default = "Cmd+Shift+/")]
    ToggleBlockComment,
    #[command(label = "UPPERCASE", default = "Cmd+Shift+U")]
    Upper,
    #[command(label = "lowercase", default = "Cmd+U")]
    Lower,
    #[command(label = "Title Case")]
    TitleCase,
    #[command(label = "Invert Case")]
    InvertCase,
    #[command(label = "Sort Lines Ascending")]
    SortAsc,
    #[command(label = "Sort Lines Descending")]
    SortDesc,
    #[command(label = "Sort Lines Case-Insensitive")]
    SortInsensitive,
    #[command(label = "Reverse Line Order")]
    ReverseLines,
    #[command(label = "Remove Duplicate Lines")]
    UniqueLines,
    #[command(label = "Remove Empty Lines")]
    RemoveEmptyLines,
    #[command(label = "Trim Trailing Space")]
    TrimTrailing,
    #[command(label = "Trim Leading Space")]
    TrimLeading,
    #[command(label = "Indentation to Tabs")]
    SpacesToTabs,
    #[command(label = "Indentation to Spaces")]
    TabsToSpaces,
    #[command(label = "Read-Only", kind = "toggle")]
    ReadOnly,
    #[command(label = "Windows (CR LF)", kind = "toggle")]
    EolCrlf,
    #[command(label = "Unix (LF)", kind = "toggle")]
    EolLf,
    #[command(label = "Macintosh (CR)", kind = "toggle")]
    EolCr,

    // ---- Selection ----
    #[command(label = "Select Next Occurrence", default = "Cmd+D")]
    SelectNext,
    #[command(label = "Select All Occurrences", default = "Cmd+Shift+L")]
    SelectAllOccurrences,
    #[command(label = "Add Caret Above", default = "Cmd+Alt+Up")]
    CaretAbove,
    #[command(label = "Add Caret Below", default = "Cmd+Alt+Down")]
    CaretBelow,
    #[command(label = "Split Selection into Lines", default = "Cmd+Alt+L")]
    SplitLines,
    #[command(label = "Select Line", default = "Cmd+L")]
    SelectLine,
    #[command(label = "Single Selection")]
    SingleSelection,
    #[command(label = "Go to Matching Bracket", default = "Cmd+B")]
    MatchingBracket,

    // ---- Search ----
    #[command(label = "Find…", default = "Cmd+F", icon = "search")]
    Find,
    #[command(label = "Replace…", default = "Cmd+R")]
    Replace,
    #[command(label = "Find Next", default = "F3")]
    FindNext,
    #[command(label = "Find Previous", default = "Shift+F3")]
    FindPrev,
    #[command(label = "Find Selected Next", default = "Cmd+F3")]
    FindSelected,
    #[command(label = "Replace All")]
    ReplaceAll,
    #[command(label = "Find All in Current Document")]
    FindAllCurrent,
    #[command(label = "Find All in All Open Documents")]
    FindAllOpen,
    #[command(label = "Select All Matches")]
    SelectMatches,
    #[command(label = "Count")]
    Count,
    #[command(label = "Next Search Result", default = "F4")]
    NextResult,
    #[command(label = "Previous Search Result", default = "Shift+F4")]
    PrevResult,
    #[command(label = "Search Results", kind = "toggle")]
    ResultsPanel,
    #[command(label = "Go to Line…", default = "Cmd+G")]
    GoToLine,

    // ---- View ----
    #[command(label = "Word Wrap", kind = "toggle", icon = "align_left")]
    Wrap,
    #[command(label = "Show Whitespace and Tabs", kind = "toggle")]
    ShowWhitespace,
    #[command(label = "Show End of Line", kind = "toggle")]
    ShowEol,
    #[command(label = "Show All Characters", kind = "toggle", icon = "pilcrow")]
    ShowAll,
    #[command(label = "Indent Guides", kind = "toggle")]
    IndentGuides,
    #[command(label = "Line Numbers", kind = "toggle")]
    LineNumbers,
    #[command(label = "Highlight Current Line", kind = "toggle")]
    HighlightLine,
    #[command(label = "Edge Column", kind = "toggle")]
    Ruler,
    #[command(label = "Zoom In", default = "Cmd+=", icon = "zoom_in")]
    ZoomIn,
    #[command(label = "Zoom Out", default = "Cmd+-", icon = "zoom_out")]
    ZoomOut,
    #[command(label = "Restore Default Zoom", default = "Cmd+0")]
    ZoomReset,
    #[command(label = "Status Bar", kind = "toggle")]
    StatusBar,
    #[command(label = "Match System", kind = "toggle")]
    ThemeSystem,
    #[command(label = "Light", kind = "toggle")]
    ThemeLight,
    #[command(label = "Dark", kind = "toggle")]
    ThemeDark,
    #[command(label = "Next Tab", default = "Ctrl+Tab")]
    NextTab,
    #[command(label = "Previous Tab", default = "Ctrl+Shift+Tab")]
    PrevTab,
    #[command(label = "Next Tab in Order", default = "Cmd+PageDown")]
    NextTabOrder,
    #[command(label = "Previous Tab in Order", default = "Cmd+PageUp")]
    PrevTabOrder,
    #[command(label = "Move Tab Forward", default = "Cmd+Shift+PageDown")]
    MoveTabForward,
    #[command(label = "Move Tab Backward", default = "Cmd+Shift+PageUp")]
    MoveTabBackward,

    // ---- Preferences (Edit › Preferences; the Mac app menu's Settings) ----
    #[command(label = "Preferences…", default = "Cmd+,")]
    Preferences,

    // ---- Encoding › QR ----
    #[command(label = "Encode…")]
    QrEncode,
    #[command(label = "Encode All…")]
    QrEncodeAll,
    #[command(label = "Decode…")]
    QrDecode,

    // ---- Picks from a list: the choice is the command's parameter ----
    #[command(label = "Language")]
    SetLanguage,
    #[command(label = "Encoding")]
    SetEncoding,
    #[command(label = "Reopen with Encoding")]
    ReopenEncoding,
    #[command(label = "Tab Width")]
    SetTabWidth,
    #[command(label = "Show Tab")]
    ActivateTab,

}
