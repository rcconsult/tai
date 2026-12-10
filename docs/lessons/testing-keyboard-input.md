# Testing keyboard input

Hazards found while checking keys, dead keys and input methods in `tai`
and `tai-gui` with simulated input (ADR 0014 step 5, ADR 0015), on
macOS 12.7, Windows 11 and Linux under Xvfb. Each one gave a false
result at least once. Check a surprising result against the platform's
own text editor (TextEdit, xterm) before calling it a bug in tai.

## Everywhere

- **"Nothing was sent" doesn't prove a cancel.** A composition left
  open sends nothing too. Look at the screen, or keep reading after the
  test, before counting an empty result as a cancelled composition.
- **Capture the whole pane** when checking for a stale display. A
  capture of part of it looks frozen once the output scrolls past it.
- **Count events, not bytes, for timing bugs.** A lost or duplicated key
  under fast typing was found by logging the toolkit's key events and
  the X key events, not from the bytes the program received.

## macOS

- **AppleScript `keystroke` with a modifier can press the keypad key.**
  System Events' `keystroke "/" using control down` sends keyCode 75
  (keypad `/`), and `keystroke "." using command down` keyCode 65
  (keypad `.`), not the main keys 44 and 47. For a particular physical
  key use `key code N`, never `keystroke "<char>"` with modifiers.
- **Switching the input source commits the marked text.**
  `TISSelectInputSource` (from another process) while a preedit is up
  makes the text input system call `insertText` with the marked string,
  outside `keyDown`. The input menu and Ctrl+Space are expected to do
  the same; not verified. A test that switches back to U.S. at the end
  can "pass" a commit the key under test never made, or leak the text
  into the next command. Read the result before switching the source.
- **Kotoeri (Japanese) needs two keys in some states**, in TextEdit too:
  - with the candidate list open, the first Enter only accepts the
    candidate (no `NSTextInputClient` call but `selectedRange`) and the
    second commits;
  - with unconverted kana, the first Escape sends `setMarkedText` with
    the same text again and the second cancels it, with
    `setMarkedText(" ")` then `setMarkedText("")` (no `unmarkText`, no
    `cancelOperation:`).
- **A CGEvent poster that exits right after `CGEventPost`** can lose the
  event; wait about 100 ms before exiting.

## Windows

- **Never send input without the target window in front.** `SendInput`
  goes to whatever window has the focus. A driver that lost its target
  (a process that exited, or one that hands its window to another
  process) typed into another app. Check the window exists and that
  `GetForegroundWindow` returns it before every send.
- **Don't drive apps that restore sessions.** Windows 11 Notepad hands
  its window to an already running process and reopens the last
  session's tabs, so its PID is gone and its window holds other files.
- **The Microsoft IME can't be switched on by simulated keys.** With
  Japanese added, `Win+Space`, `VK_IME_ON` and `Alt+` `` ` `` from
  `SendInput` left it in direct input, so composition stayed untested.
- **Switch layouts as a user does.** Loading a layout that isn't
  installed with `LoadKeyboardLayout` and posting
  `WM_INPUTLANGCHANGEREQUEST` from another process made `tai-gui` (winit)
  drop every key and then hang; `Win+Space` to an installed layout works
  in both apps.
- **Move the mouse, wait, then press.** winit's button events carry no
  position, so egui places a press at the last move it saw. A driver that
  sets the cursor and presses in the same instant makes the press land
  where the cursor was before: a click on a button became a press in the
  terminal, which then dragged a selection. Send a move, wait about
  100 ms, then press.
- **`SendKeys` Enter doesn't reach `tai`**: miniquad needs the scan code;
  send `VK_RETURN` with its scan code through `SendInput`.

## Linux (X11, Xvfb)

- **xdotool remaps a spare keycode for characters the layout lacks**
  (`xdotool type "ä€"`), which races at short delays and with IBus
  running; those characters can go missing in any app. Use keys the
  layout has, or slow down.
- **A modifier released before its key** (xdotool lets go of Ctrl
  before C) makes the Kitty release report no modifiers; that's correct.
- **Run a private IBus daemon** on the test display (in-memory settings)
  so the user's IBus and its settings stay untouched, and stop it after.
- **A fresh IBus daemon can take the first keys** typed into the first
  app launched after it; give it a moment, or type a throwaway line.

## macOS: check the Accessibility grant first

- **The driver can lose its Accessibility grant.** After a reboot, the
  terminal that runs the test driver reported `AXIsProcessTrusted()`
  false. System Events then refused `osascript` with "not allowed
  assistive access" (-1719), or blocked on the permission prompt until
  the command timed out, and the prompt brought System Preferences to
  the front. Check `AXIsProcessTrusted()` before a run, and stop and ask
  for the grant rather than retrying.
- **Gate every batch of input on the target being in front.** Before each
  click or key, check that `screencapture -x` works (it fails while the
  screen is locked or the display is gone) and that `lsappinfo front`
  names the app under test. The same check caught System Preferences
  taking the front above, before any input went astray.
