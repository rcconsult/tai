# ADR 0016: Workspace tabs in tai-gui, each a project of its own

- **Status:** Accepted 2026-11-29 (owner), with idle slots kept alive
  (Accepted risks). Steps 1-3 implemented 2026-11-29 and checked on
  Windows, Linux and macOS; step 4 (`/terminal` across workspaces) came
  with step 2. Proposed 2026-11-29. The owner chose workspace tabs as the
  next item on ADR 0011's list and settled the three questions below
  (what a workspace owns, how aliases are scoped, the keys) the same day.
  The macOS session reviewed it from the sources (keys, menus, input
  methods) and checked the keys live, and the Linux session from GNOME's
  keybinding settings.
- **Deciders:** owner. Written by the Claude session on the Windows dev
  host.
- **Related:** [ADR 0011](0011-native-gui-egui.md) (tai-gui; "workspace
  tabs" is on its list of what's still to build),
  [ADR 0013](0013-terminals-by-alias.md) (terminals by number or name),
  [ADR 0010](0010-engine-link-loopback-tcp.md) (one `ppxai-server` child),
  ppxai ADR 0018 (runs know their conversation).

## Context

tai-gui has one layout per window (`src/bin/tai-gui/main.rs`, `App`): one
`egui_dock` dock with one chat pane, one preview (runs) pane, the
terminals, and the image and text tabs `/show` opens. To work on two
projects at once a user needs two windows or one crowded dock.

ppxai already serves several chats from one client: each chat pane opens
an engine slot of its own (`X-Session-Id`, `src/bin/tai-gui/ppxai.rs`),
and a slot holds its own conversation, folder and tools setting. Runs are
stamped with the conversation they came from (ppxai ADR 0018), so a runs
pane follows one conversation.

Workspaces in other tools: WezTerm and herdr keep named workspaces of
panes in one window and switch between them; tmux has sessions.

## Decision

1. **A workspace owns everything a project needs.** Each has:
   - its own dock layout, hidden tabs, zoom and tab places;
   - its own chat pane, on its own engine slot: its own conversation,
     folder, provider and model, and tools setting;
   - its own preview pane, showing the runs of its conversation;
   - the terminals opened in it, and the image and text tabs `/show`
     opened from its chat.

   One `ppxai-server` serves them all (ADR 0010). Terminals in a
   workspace that isn't shown keep running: their shells and pty readers
   go on, and only drawing waits.
2. **Terminal aliases stay window-wide** (ADR 0013). Numbers and names
   are unique across the window, so `/terminal build` from any
   workspace's chat reaches the same terminal, and switches to the
   workspace holding it. A plain `/terminal`, or `run_shell`, goes to the
   last terminal of the chat's own workspace. A new terminal a chat asks
   for opens in that chat's workspace, in its folder.
3. **A workspace tab strip** sits above the dock: one tab per workspace,
   titled by its name (default "Workspace 1", "Workspace 2"…), with a `+`
   for a new one. Double-click renames; closing asks first when any of
   its terminals is busy (ADR 0013's rule), then ends its shells and
   releases its engine slot. The last workspace can't be closed; closing
   the window is quitting. View > Workspaces lists them too.
4. **Keys** (the owner's choice), taken before any pane sees them:
   - Ctrl+Alt+1…9: go to workspace 1…9;
   - Ctrl+Alt+PageUp / PageDown: the previous / next workspace;
   - Ctrl+Alt+N: a new workspace;
   - on macOS, Cmd+Ctrl instead of Ctrl+Alt.

   **AltGr on Windows** arrives as Ctrl+Alt, and on common layouts it
   types characters on the digit keys (Swiss French AltGr+2 is `@`,
   AltGr+3 `#`; German AltGr+7 `{`; Slovak AltGr+1 `~`). A Ctrl+Alt chord
   that types text is text: only one that types nothing switches. tai-gui
   pairs a key with the text that follows it (ADR 0014 step 5), so the
   decision is made once the key's text, if any, has come. The rule
   applies on every platform: on Linux AltGr is its own modifier
   (ISO_Level3_Shift), but the xkb option `lv3:lalt_switch` makes the
   left Alt a level-3 key too, and then Ctrl+Alt+digit types text there
   as well. Keypad digits are the main digits (ADR 0014 step 5), so
   Ctrl+Alt+keypad 1…9 switch too.

   Checked on Windows (step 3): the AltGr key itself (right Alt) reaches
   tai-gui with no modifiers and its text, so it never looks like the
   chord, and `@` on Swiss French types as before. Left Ctrl+Alt+digit,
   which Windows also treats as AltGr, arrives as Ctrl+Alt with no text
   (egui-winit drops text while Ctrl is held), so it is the workspace
   key; before step 3 it typed the AltGr character only because ConPTY
   turned the encoded chord back into a key the shell read with the
   layout.

   The keys follow the shortcut rule of ADR 0014 step 5: their press,
   repeats and release never reach a program, or a Kitty-protocol program
   gets a release with no press. They're handled in egui, never as
   AppKit menu key equivalents, which would take keys before the panes.

   On macOS (macOS session's review): Cmd+Ctrl+1…9 and Cmd+Ctrl+N have no
   system or AppKit default. Mac laptop keyboards have no PageUp/PageDown
   (they're Fn+Up/Down); Cmd+Ctrl+Fn+Up/Down reaches tai-gui, and macOS
   also gets Cmd+Ctrl+Left/Right as a previous/next pair without Fn.
   Checked live on macOS 12: every one of these chords reaches tai-gui,
   and none opens Mission Control or moves a Space (Ctrl+arrows alone
   do). Don't add Shift
   variants on 3, 4 or 5 (Shift+Cmd+Ctrl+3/4 are screenshot keys), and
   keep clear of Cmd+Ctrl+Q (lock screen), Cmd+Ctrl+D (look up) and
   Cmd+Ctrl+Space (the emoji picker).
5. **A new workspace** starts with the starting layout (chat, a terminal
   and preview) in the folder of the workspace it was opened from, or the
   launch folder for the first.
6. **Switching is like losing the focus** for the workspace left: its
   terminals end any composition and forget held keys
   (`Keys::focus_lost`, ADR 0015), and only the shown workspace's focused
   pane tells the input method where the cursor is. Text the emoji picker
   or dictation commits after a switch goes to the pane that has the
   focus then.
7. **Nothing is restored** when tai-gui starts again, as for terminals
   (ADR 0013 decision 5); saving workspaces is a later decision.
8. **Order of work**, each step checked on all three hosts:
   1. split `App` into a window part (terminals and their aliases, the
      engine, quitting) and a `Workspace` part (dock, chat, runs, images,
      texts, zoom, hidden tabs, last terminal), with one workspace, so
      nothing changes for the user;
   2. the workspace strip, new, switch, rename and close;
   3. the keys, with the AltGr rule;
   4. `/terminal` across workspaces (decision 2).

## Implementation notes (2026-11-29)

- **Background work.** A chat streams its answer and runs its jobs only
  when something reads them, which was the pane's drawing. Each chat and
  runs pane now has an `update` the app calls every frame for every
  workspace; this also fixed a chat whose tab was hidden stalling its
  answer, which happened before workspaces.
- **Ownership of terminals.** A workspace holds the terminals in its
  dock and its editors' (`App::terminals_in`); closing one finds its
  workspace, and `/terminal` with another workspace's alias goes there.
- **Keys.** On Windows the AltGr key reaches tai-gui with no modifiers
  and its text, so it never collides; only the left Ctrl+Alt is the
  chord. On Linux AltGr is Level3, and with `lv3:lalt_switch` the left
  Alt is too, so those users can't reach the keys with it; egui-winit
  drops text while Ctrl is held, so the text rule doesn't come into
  play there. A digit with no workspace behind it is still taken.
- **Rename.** The Enter or Escape that ends a rename is consumed, or the
  terminal that takes the focus back gets it (both peers found the
  Escape).
- **Known cosmetic gaps.** On X11 IBus's candidate window stays up for a
  moment after a switch, until a pane of the new workspace is clicked.
  A new workspace takes the first free "Workspace N", and terminal
  numbers are reused once freed.

## Why this and not the alternatives

- **Layout and terminals only, one shared chat.** Simpler, but the chat
  then has one folder and one conversation for every project, and its
  runs mix; the owner chose independent workspaces.
- **Per-workspace aliases.** `/terminal build` would mean a different
  terminal in each workspace, and a chat couldn't reach another
  workspace's terminal; window-wide names are what ADR 0013 users expect.
- **Ctrl+Tab or Ctrl+Shift+digits.** Browser-like, but programs get those
  today (the Kitty keyboard protocol reports them), so tai would take
  keys away from the terminal.
- **One window per project.** Works today, but the OS window switcher
  doesn't know which window is which project, and each window starts its
  own `ppxai-server`.

## Accepted risks

- Every workspace holds an engine slot, and ppxai drops a slot unused
  for an hour (`ppxai/server/session_manager.py`,
  `cleanup_expired_sessions`, `_session_timeout = 3600`). `ppxai.rs`
  recreates it on the next call (`conversation`), with a fresh
  conversation. Today's single chat has the same risk; a workspace left
  in the background makes it likelier. The owner chose (2026-11-29) to
  keep every workspace's slot alive: a cheap call on each slot well
  inside the hour while the workspace exists, from step 2 on.
- Shells in hidden workspaces keep running and producing output; their
  panes don't draw, but their terminals' state updates.
- Ctrl+Alt+PageUp/PageDown or Ctrl+Alt+digits may be taken by a desktop
  environment on Linux before tai sees them. On Pop!_OS with GNOME Shell
  42.9 (X11 and Wayland, Linux session's review of the effective
  keybinding settings) none is: GNOME holds Ctrl+Alt+arrows, Tab, Esc, T,
  Delete and F1–F12, and its workspace keys are Super-based. KDE and Xfce
  are unchecked.
- Programs lose those chords. In the legacy encoding Ctrl+Alt+digit is
  ESC and the digit's Ctrl byte, so a few are other spellings of shell
  bindings (Ctrl+Alt+8 is ESC DEL, bash's and zsh's backward-kill-word,
  which Alt+Backspace also sends; Ctrl+Alt+3 is ESC ESC, bash's
  completion), each with its usual key besides. Emacs binds C-M-digits
  to digit-argument, which M-digit also does. Windows Terminal uses
  Ctrl+Alt+1…9 for its own tabs the same way.
- If tai-gui ever opens a second window on macOS, native window tabs
  (`set_allows_automatic_window_tabbing`) stay off, so no second tab bar
  appears beside the workspace strip.

## Triggers to revisit

- A user wants workspaces back after a restart: decide what to save
  (layout, folders, conversations) and where.
- ppxai gains a server-side notion of a project or workspace: map tai's
  workspaces onto it.
- More than nine workspaces in real use: a switcher by name.
