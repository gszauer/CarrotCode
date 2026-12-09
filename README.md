# Carrot Code

![Carrot Code with a document split into two panes and four carets](docs/screenshot.png)

Carrot Code is a lightweight text editor for programmers. The editing core follows [lite](https://github.com/rxi/lite) and
[lite-xl](https://github.com/lite-xl/lite-xl): a document of lines, multiple carets, undo that merges typing, and lite's
pattern-based syntax highlighting. The interface follows Notepad++: open files as tabs, with no project folder and no
command palette. It runs on Windows, macOS, Linux and in the browser, and it uses the same Craft UI framework as PhotoCraft
and PixelPlacer.

## Features

- **Tabs and panes.** Every open file is a tab. Drag a tab onto the edge of a pane to split it in that direction, or onto
  the middle of a pane to join its tabs (PixelPlacer's cross dock). Drag the line between panes to resize them.
- **Multiple carets** (lite-xl): Select Next Occurrence (Cmd/Ctrl+D), Select All Occurrences, Add Caret Above/Below,
  Split Selection into Lines, Ctrl/Cmd+click to add or remove a caret, and Alt+drag for a column selection.
- **Editing.** Auto-indent that adds a level inside brackets, smart Home, line operations (duplicate, delete, move, join,
  sort, reverse, remove duplicate or empty lines), line and block comments, case conversion, trimming whitespace,
  converting indentation between tabs and spaces, and optional auto-closing of brackets and quotes.
- **Find and replace** in Notepad++'s three modes: Normal, Extended (`\n`, `\t`, `\xNN`) and Regular expression. Options
  are match case, whole word, wrap, all open documents and in selection. Find All lists hits in a results panel,
  matches show in the scroll bar, and Go To Line accepts `line:column`.
- **Files.** Text encodings UTF-8, UTF-8 with BOM, UTF-16 LE/BE, ANSI (Windows-1252) and ISO-8859-1. Line endings CRLF,
  LF and CR are detected and kept, and can be converted. Indentation is detected from the file. A file changed on disk
  reloads, or asks first if it has unsaved changes. Also: Reopen Closed File, and the session is remembered with unsaved
  text, like Notepad++'s session snapshot.
- **QR codes** (Encoding › QR). Encode saves the document in front as QR codes: one PNG, or a zip of PNGs when the text
  needs more than one code (up to about 2.3 KB each). Encode All does every open document into one zip. Decode reads a
  PNG or a zip of them into a new document, joining the codes in name order; opening or dropping a `.png` or `.zip`
  does the same. On the web, saving downloads the file.
- **View.** Word wrap, whitespace and end-of-line symbols, indent guides, line numbers, current-line highlight,
  matching brackets, other occurrences of the word under the caret, an edge column, zoom, and light, dark or system
  theme.
- **29 languages** built in (C, C++, C#, CSS, Go, HTML with embedded CSS and JavaScript, Java, JavaScript, JSON, Lua,
  Markdown, PHP, Python, Rust, shell, SQL, Swift, TypeScript, XML, YAML and more). You can add your
  own; see below.

## Building

Install the Rust toolchain named in `rust-toolchain.toml`.

```sh
cargo run --release -- file1.txt file2.rs   # desktop
cargo test --workspace                      # the editing core and the app's models
```

On macOS, `./packaging/macos.sh` builds `build/Carrot Code.app` (ad-hoc signed, or set `MACOS_SIGN_IDENTITY`). Drag it to
Applications. It shows under Open With for text and other files, and opens files dropped on its Dock icon.

### Linux

Built and tested on Debian 13 (arm64; amd64 type-checks), under Wayland; X11 works too. The build needs only the Rust
toolchain and a C compiler (`build-essential`); no `-dev` packages. The binary links only libc; at run time it loads
`libwayland-client0` and `libxkbcommon0` (or the X11 libraries), and Vulkan or OpenGL (`mesa-vulkan-drivers` or `libegl1` and
`libgl1-mesa-dri`); file dialogs go through the desktop's portal (`xdg-desktop-portal`).

```sh
cargo build --release --locked
cargo test --workspace --locked
./packaging/linux.sh /usr/local                              # build, then stage an install tree (DESTDIR is honoured)
SKIP_BUILD=1 DESTDIR=/tmp/stage ./packaging/linux.sh /usr    # stage an existing build
```

`packaging/linux.sh` installs `bin/carrotcode`, `share/applications/carrotcode.desktop`, the icon at 16 to 512 pixels
in `share/icons/hicolor` (made from `carrotcode.png`, in `packaging/linux/icons`) and the licences in
`share/licenses/carrotcode`. The window's Wayland app id (X11 class) is `carrotcode`, which the desktop file names in
`StartupWMClass`.

**File types.** Carrot Code has no file format of its own, so it installs no shared-mime-info package. The desktop file
lists the standard text types it opens: plain text, Markdown, logs, CSV, the source types of its built-in languages
(C, C++, C#, Java, Go, Rust, Python, Lua, JavaScript, JSON, HTML, CSS, XML, YAML, TOML, SQL, PHP, shell, batch,
Makefile, CMake, diffs) and config files (`.desktop`, systemd units). Files the MIME database doesn't know (`.glsl`,
`.swift`, `.ini`, …) are `text/plain` there when they hold text. It doesn't claim `image/png` or `application/zip`:
Encoding › QR › Decode reads those, and so does opening or dropping one, but listing them would put a text editor in
Open With for every picture and archive.

**Menus in the desktop's menu bar.** On Linux the menus are also exported over D-Bus as `com.canonical.dbusmenu` at
`/MenuBar`, and the window is registered with `com.canonical.AppMenu.Registrar` (the window id is the process id, as
Wayland has no window ids): the protocol global menu bars such as Moonlighter's read. While a registrar has the window,
the window's own menu bar is hidden; without one (most desktops), or when it goes away, the window shows its menus as
before. Clicks there run the same commands, and checks, radio choices and greyed items follow the app. Set
`MOONUI_GLOBAL_MENU=0` to not export the menus, or `=1` to hide the window's menu bar even without a registrar.

The browser build needs [Trunk](https://trunkrs.dev):

```sh
trunk serve --release                       # http://127.0.0.1:8080
trunk build --release                       # a static site in dist/
```

The browser version opens files with the browser's file chooser, saves them as downloads, and keeps the session in local
storage.

## Languages

Edit › Preferences › Languages › Open Languages Folder (desktop) opens the folder where your own definitions go, with a
README. A definition is one JSON file in lite's form. Patterns are Lua patterns, tried in order at each position. A
pattern pair spans text across lines, and a pair can hold another language (`"syntax": "CSS"`). A symbol table turns
words into keywords. A file with the name of a built-in language replaces it. See `crates/carrot-core/languages/` for
the built-in ones.

## Layout of the source

- `crates/carrot-core`: the editing core, with no UI. It holds the buffer, selections, history, document operations,
  the Lua pattern matcher, the tokenizer and highlight cache, search, and encodings.
- `src/editor`: the text view (a monospace cell grid, wrapping, painting, mouse and keys).
- `src/workspace.rs`: the panes and tabs. `src/app.rs`: the commands. `src/ui.rs`: the window. `src/dialogs.rs`: prompts and small windows.
- `vendor/craft`: PixelPlacer's copies of the Craft UI crates, which add the cross dock. Patched in by `Cargo.toml`.
- `references/` (not committed): lite, lite-xl, Notepad++ and PhotoCraft, plus lite's blog posts.

## Credits

The editing design follows lite (© rxi) and lite-xl, both under the MIT licence. The Lua pattern matcher is a port of Lua's
`lstrlib.c` (© Lua.org, PUC-Rio, MIT licence). The code face is Monaspace Neon (© GitHub, SIL Open Font License 1.1, see
`assets/fonts/Monaspace-LICENSE.txt`). The Craft UI framework is under the MIT or Apache 2.0 licence (see `vendor/craft`).
See `NOTICE` for the full list.

Carrot Code is under the MIT licence.
