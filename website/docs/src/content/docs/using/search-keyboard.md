---
title: Search and keyboard
description: Find a message in a chat or across chats, and drive the web client from the keyboard with jump mode and rebindable shortcuts.
---

How to find things in the apps, and how to use the web client without the mouse, for anyone who uses them daily. Search works the same in the web client and the iPhone app; the keyboard section is for the web client.

## Search in a chat

Pick **Search in chat** from the chat's menu. In the web client in Advanced there is also a button in the chat's header.

- Type at least two characters. Case and accents are ignored.
- The count reads "2 of 7", and the newest match is selected first.
- It searches the messages the chat has loaded. In the web client, **Show earlier messages** loads more to search.
- Folded in-between responses open while you search.

| | Web client | iPhone |
| --- | --- | --- |
| Older match | <kbd>Enter</kbd>, or **Older match** | **Earlier match** |
| Newer match | <kbd>Shift</kbd>+<kbd>Enter</kbd>, or **Newer match** | **Later match**, or <kbd>Return</kbd> |
| Close | <kbd>Esc</kbd>, or **Close search** | **Done** |

## Search across chats

Use the search field above the chat list. In the web client, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>K</kbd> goes to it (<kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>K</kbd> on a Mac).

| Scope | Finds |
| --- | --- |
| **Titles** | Chats and projects by name. Each new search starts here. |
| **Messages** | Message text and voice-note transcripts, newest first, up to 50 |
| **All** | Both |

- Message search needs two characters and runs when you pause typing.
- Exited conversations that match by title or project show under **Exited**.
- A result opens its chat. It opens at the chat's end, so use search in the chat to reach the message.
- In the web client, <kbd>Enter</kbd> opens the top result, <kbd>↓</kbd> moves into the list, and <kbd>Esc</kbd> clears.

Search runs on the device, over the messages that device holds. Nothing is sent to the computer to search, and a device that has loaded less of a chat finds less.

In [Simple](/using/simple-advanced/) the scopes are hidden and search finds chats and projects by name.

## The web client's keyboard

Press <kbd>?</kbd> outside a text box to see every shortcut. **Change shortcuts** at the bottom of that list opens Settings → Shortcuts.

### Shortcuts

| Key | Does |
| --- | --- |
| <kbd>Alt</kbd>+<kbd>G</kbd> | Jump mode: a key on everything |
| <kbd>Ctrl</kbd>+<kbd>K</kbd> | Jump to a chat by a few letters of its name or project |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>K</kbd> | Search chats |
| <kbd>Alt</kbd>+<kbd>↓</kbd> / <kbd>Alt</kbd>+<kbd>↑</kbd> | Next chat / previous chat |
| <kbd>Alt</kbd>+<kbd>I</kbd> | Go to the message box |
| <kbd>Alt</kbd>+<kbd>R</kbd> | Mark the chat as read |
| <kbd>Shift</kbd>+<kbd>Enter</kbd> | Send the message, from anywhere but a text box |
| <kbd>Esc</kbd> | Close the chat |
| <kbd>?</kbd> | Keyboard shortcuts |

On a Mac, <kbd>Ctrl</kbd> in this table is <kbd>Cmd</kbd>.

Keys without <kbd>Ctrl</kbd>, <kbd>Alt</kbd>, or <kbd>Cmd</kbd> wait while you type in a box, and an open dialog or menu takes the keyboard first.

### Jump mode

Screens, chats, and buttons have no keys of their own. <kbd>Alt</kbd>+<kbd>G</kbd>, from a text box too, puts a label on each: press it to go there.

These letters never change:

| Key | Goes to | Key | Goes to |
| --- | --- | --- | --- |
| <kbd>O</kbd> | Overview | <kbd>N</kbd> | New agent |
| <kbd>C</kbd> | Calendar | <kbd>A</kbd> | Mark all as read |
| <kbd>T</kbd> | Tasks | <kbd>V</kbd> | Talk to Master |
| <kbd>R</kbd> | Schedules | <kbd>X</kbd> | Select agents |
| <kbd>H</kbd> | History | <kbd>L</kbd> | Chats |
| <kbd>S</kbd> | Settings | <kbd>U</kbd> | Tree layout |
| <kbd>M</kbd> | Master | <kbd>P</kbd> | Projects layout |

- Projects and chats in the sidebar take the letters left, in list order, home row first, and two letters each once those run out.
- The open screen's buttons take digits.
- A plugin's screen takes the first free letter of its name and keeps it.
- <kbd>Esc</kbd>, or any key without a label, cancels and leaves the caret where it was.

With **Show shortcut hints** on in Settings → Shortcuts, the sidebar shows the letters all the time, on a computer with a keyboard and a mouse.

### In the message box

| Key | Does |
| --- | --- |
| <kbd>Enter</kbd> | Send |
| <kbd>Shift</kbd>+<kbd>Enter</kbd> | New line |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | Add to the queue |
| <kbd>Esc</kbd> | Leave the message box |
| <kbd>Ctrl</kbd>+<kbd>B</kbd>, <kbd>I</kbd>, <kbd>E</kbd> | Bold, italic, code |
| <kbd>Ctrl</kbd>+<kbd>K</kbd> | Link the selected text. With nothing selected, it jumps to a chat. |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>X</kbd> | Strikethrough |

These are fixed. In the full-screen editor <kbd>Enter</kbd> is a new line and <kbd>Ctrl</kbd>+<kbd>Enter</kbd> sends. With a mouse or trackpad, opening a chat puts the caret in its message box unless you are typing somewhere else.

### On the overview

| Key | Does |
| --- | --- |
| <kbd>←</kbd> / <kbd>→</kbd> | Move between lanes |
| <kbd>↑</kbd> / <kbd>↓</kbd> | Move between cards |
| <kbd>Enter</kbd> | Open the chat |
| <kbd>/</kbd> | Search |
| <kbd>1</kbd>–<kbd>3</kbd> | Pick an option of the question in focus |
| <kbd>A</kbd> / <kbd>D</kbd> | Approve / deny |

### Rebind a shortcut

Settings → Shortcuts lists every action in the first table.

| Button | Does |
| --- | --- |
| **Change** | Records the next keys you press. <kbd>Esc</kbd> cancels. |
| **Clear** | Leaves the action without a key |
| **Reset** | Puts the action's default back |
| **Reset all** | Puts every default back |

It warns when a key is already another action's (only the one listed first runs), or when the browser uses it. Keys the browser never gives a page, such as the ones that open or close a tab, are refused.

Your bindings are kept in that browser. Another browser, or another device, has its own.

## The terminal's keys

The chooser and the terminal overview have their own keys, set in `[tui.keys]`. See [The chooser](/using/chooser/) and [Configuration](/running/configuration/).
