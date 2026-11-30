# ppxai change request: `@file` completion, and `/terminal`'s "Sent to"

For the ppxai session. Found while tai-gui gained `POST /complete` completion
and while the Linux and macOS sessions checked ADR 0013 on tai-gui
(2026-11-28). Facts below are from ppxai `b3c21798`, "fix(edit): Cancel in
/edit's create prompt ends the command". Items 1 and 2 affect the web app
too.

**Status (2026-11-29):** items 1, 2 and 4 are in ppxai `feature/v1.19.5` at
`b47c57c9`, "feat(completion,sessions): @ completion inserts the path; GET
/sessions/current/messages". tai-gui dropped its item 1 workaround and shows
a restored conversation's turns from the item 4 route. Item 3 is open.
(2026-11-30: items 1, 2 and 4 are released in ppxai 1.19.5; item 3 is
still open there.)

## 1. An `@file` suggestion inserts the file's name, not its path

`engine/completion.py`, `_complete_at_query`, builds each file item as:

```python
"text": f"@{filename}",
"display": filename,
"description": filepath,      # relative to the working directory
"kind": "file_ref",
```

A client inserts `text`, so choosing `fonts/README.md` inserts `@README.md`.
That's the wrong file when the root has a file of the same name, and an
unresolvable reference otherwise. The path is only in `description`.

On Windows `filepath` also has backslashes (`str(path.relative_to(root))`),
and the injector's pattern (`engine/context.py`, `FILE_PATTERNS`,
`@([\w./\-_~]+\.\w+)`) takes no backslash, so even the path wouldn't be read.

**Asked for:** `"text": "@" + path.relative_to(root).as_posix()`, keeping
`display` as the name and `description` as the path.

tai-gui worked around it, inserting `@` plus the description with forward
slashes, until ppxai sent the path (`b47c57c9`); now it inserts `text` as
ppxai writes it, `@"..."` included.

## 2. `@` completion finds nested files only by luck on a big repo

`_complete_at_query` walks `root.rglob("*")`, keeps the first
`max_files * 2` (200) files not under `_IGNORE_DIRS`, and only then filters
them by the query (`query in filename` or `query in filepath`), keeping 100.
So the query never reaches most of the tree:

- `_IGNORE_DIRS` (`.git`, `node_modules`, `__pycache__`, `.venv`, `venv`,
  `.tox`, `dist`, `build`, `.eggs`, `.mypy_cache`) lacks `target` and other
  build output, and differs from the file tree's configurable
  `get_file_tree_ignore_dirs()` (`config/features.py`).
- `rglob` still walks into the ignored folders; their files are only dropped
  afterwards.

On the macOS check, in tai's repo `@READ` listed only the top-level
`README.md` and `@fonts/` listed nothing: `target/` filled the 200 first.

**Asked for:**

- Filter by the query while walking, and stop at `max_files` matches.
- Prune ignored folders before descending (`os.walk` with `dirnames[:]`
  edited), so their contents aren't read at all.
- Use the file tree's `get_file_tree_ignore_dirs()`, so the tree and `@`
  completion skip the same folders and users configure them once.

## 3. `/terminal … -- command` says "Sent to terminal" before the client types

`commands/system.py` (`/terminal`, about line 909) answers a command with a
`run_shell` side effect and the message `Sent to {target}`. The client then
decides whether to type it: tai-gui types only at a shell prompt (tai ADR
0013 decision 7) and otherwise adds "Terminal 7 isn't at its prompt, so this
wasn't typed there: `echo x`". The chat then shows "Sent to terminal 7"
directly above "wasn't typed", which reads as a contradiction (seen on Linux
and macOS).

**Asked for:** a message that doesn't claim the outcome, such as
`For {target}: {command}` or `Typing into {target}`. The client reports
what happened. The web app's xterm.js pane always types, so its users
lose nothing.

## 4. A route that returns the conversation's messages

Added 2026-11-28 at the owner's request. `POST /sessions/restore` and
`POST /sessions/load/{name}` (`server/routes/sessions.py`) give the slot
its history back, but no route returns the messages, so a client can only
say "Session restored: name (N messages)". The web app does that; tai-gui
wants to show the old turns, as a conversation does after a restart.

**Asked for:** `GET /sessions/current/messages` for the caller's slot
(`X-Session-Id`), returning the user and assistant turns as the chat shows
them: `[{role, text, attachments?: [{name, kind}], model?, created_at?}]`,
with tool and system messages left out or flagged, and `text` from
`Message.text_content()`, so multimodal parts aren't sent back. tai-gui
calls it after a restore or a load and shows the turns below the
"restored" line; with a ppxai without the route (404) it says the model has
the earlier conversation.
