# osno2 — Creative Brief

## Product vision

**osno2 makes music a first-class, glanceable part of a developer’s everyday terminal workflow.** It should feel like a well-designed terminal workspace with an integrated local music player—not a music app that happens to contain a shell, and not a replacement shell.

When launched, osno2 opens a dedicated WezTerm window. A compact, graphical music panel sits at the top; a real, ordinary shell occupies the space below. The user should be able to work in that shell as they normally would while seeing what is playing and controlling music without interrupting their workflow.

## Product principles

1. **The shell is real.** Use the user’s normal shell and preserve its ordinary behavior, output, shortcuts, and interaction. Don’t build a shell or make users type into a shell-shaped app prompt.
2. **Music stays out of the way.** The player should be immediately readable and easy to control, but must not compete with terminal work for attention.
3. **The interface earns its space.** Album art, track details, and playback status should be useful at a glance. Visualizers are subtle accents, not the main event.
4. **Local-first and offline-capable.** Music discovery and playback work without a network connection. Streaming is not an alpha goal.
5. **Keep boundaries clear.** The UI, music playback, and terminal session are separate concerns. They communicate through explicit controls and state, rather than sharing a tangled event loop.
6. **Be dependable before being elaborate.** Reliable playback, shell behavior, and library handling matter more than visual effects or extensive configuration.

## The experience

### On launch

osno2 opens a dedicated WezTerm window with a practical default layout:

- **Top:** a persistent music panel.
- **Below:** the user’s normal interactive shell, with most of the window’s space.
- **No extra ceremony:** users should reach a working prompt quickly.

WezTerm is the intended host and can be treated as a requirement for the alpha. Supporting other terminals should be considered only if it is practical and does not compromise the main experience.

### The music panel

The panel is a compact, readable header—not a full-screen music dashboard.

- Album art appears in a square, justified to the left or right.
- Track name, artist, album, and relevant playback details fill the adjacent rectangular space.
- Missing art or metadata gets a clean fallback rather than an empty or broken-looking panel.
- Playback state and position are easy to identify.
- A small, modest visualizer may appear when music is playing; it should never dominate the metadata or the shell.

The panel should resize gracefully and remain useful in smaller windows. Theme and placement options should be minimal and intentional.

### Working in the shell

The user interacts with the terminal **as they would with a normal shell**. Shell input and output should not be duplicated, swallowed, or transformed by an app-owned prompt. Commands, errors, and other terminal output should appear in the terminal context where users expect them.

Music controls should fit that workflow. The design notes mention commands such as `/play` and `/volume`, but literal slash-prefixed commands may conflict with ordinary shell path syntax. The implementation should preserve the command-oriented feel while choosing a shell-compatible interface—for example, an `osno2` command with subcommands, or optional shell aliases/functions. Do not introduce a second, modal command line that users must focus before typing.

### Music and library behavior

- Scan configured local music folders automatically at startup.
- Allow browsing arbitrary directories from the filesystem.
- Ignore files that are not supported audio; video is explicitly out of scope.
- Keep the library current when files change, with background watching where practical.
- Support playback, queue or playlist management, and metadata/rating edits.
- Persist playlists and library information between runs.
- Remember the last played track, but **never resume playback automatically**. On startup, load that track in a paused state.
- Keep library management and playback available offline.

## Visual and interaction direction

The design should feel like a polished developer tool: restrained, information-dense, legible, and comfortable to leave open for hours. Favor clear hierarchy and carefully fitted typography over decoration. Use color sparingly to communicate state and provide a small amount of personality.

Keyboard behavior should respect normal shell conventions. Music-specific shortcuts are welcome only when they are explicit, discoverable, and do not interfere with ordinary shell use. The primary interaction should remain command-oriented rather than requiring navigation through a separate application mode.

## Architecture direction

The product goal implies an important boundary: **osno2 should not become its own terminal emulator.** The preferred direction is to let WezTerm provide the real shell and terminal behavior, while osno2 owns the music panel and playback services. A WezTerm-native pane/layout arrangement is a strong option to validate: it can keep the player and shell visually distinct while leaving the shell to WezTerm.

Keep these responsibilities separate:

- **WezTerm and the shell:** terminal input, shell execution, terminal rendering, and normal shell output.
- **Music UI:** presentation of track, album, and playback state; user-facing music controls.
- **Playback service:** decoding and audio output, independently of UI rendering.
- **Library service:** scanning, metadata extraction and editing, indexing, and playlists.
- **Control and state communication:** a clear mechanism for sending music commands and reporting updated status between the UI, CLI, library, and playback service.

For the alpha, favor a simple architecture that preserves those boundaries. Tokio is available, but should be used where it solves a real coordination or I/O problem rather than being a requirement in itself. Audio callbacks must remain isolated from blocking work and UI rendering.

A database can be the authoritative library index while human-readable metadata files are also maintained as synchronized records or exports. Avoid making two independent stores authoritative, since that invites conflicting state.

## Alpha priorities

1. A dedicated WezTerm launch experience.
2. A genuine shell session that behaves normally below the music panel.
3. A compact top panel with album art, readable track metadata, and playback status.
4. Reliable local playback and basic music controls.
5. Automatic scanning of configured folders, plus filesystem browsing.
6. Persistent library and playlists, with support for metadata/rating edits.
7. Remember the last track and load it paused on the next launch.
8. Clear handling of unsupported files and errors without breaking the shell or UI.
9. A small visualizer only after the core player and layout are dependable.

Cross-platform support should be pursued pragmatically: make the alpha solid on the primary development platform, and avoid promising parity on other operating systems until the launch, shell, and audio paths have been tested there.

## Explicit non-goals

- Video playback or video-library support.
- Networked libraries, streaming, or online music discovery in the alpha.
- Replacing, emulating, or sandboxing the user’s shell.
- Complex visualizers, extensive themes, or a large settings surface.
- Resuming music automatically after relaunch.

## Guiding success test

A developer should be able to open osno2, see what is playing, start or control music, and then use the shell below it for ordinary work without having to think about the application’s terminal machinery. If the player makes the shell feel less normal, or the shell makes the music panel feel unreliable, the core experience is not yet achieved.

## Repository alignment note

The current worker uses a PTY and a `vt100` parser to host and render a shell. That is a useful prototype, but it puts osno2 in the position of implementing terminal-emulator behavior. The brief’s preferred direction is to validate whether WezTerm can provide the shell and layout natively before investing further in custom terminal handling.
