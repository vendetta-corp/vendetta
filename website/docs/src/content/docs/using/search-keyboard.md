---
title: Search and keyboard
description: Find a message in a chat or across chats, and drive the web client from the keyboard with single-key, rebindable shortcuts.
---

How to find things in the apps, and how to use the web client without the mouse, for anyone who uses them daily. Search works the same in the web client and the iPhone app; the keyboard section is for the web client.

::clip{slug=search}

## Search in a chat

Pick **Search in chat** from the chat's menu. In the web client in Advanced there is also a button in the chat's header.

- Type at least two characters. Case and accents are ignored.
- The count reads "2 of 7", and the newest match is selected first.
- It searches the messages the chat has loaded. In the web client, **Show earlier messages** loads more to search.
- Folded in-between responses open while you search.

| | Web client | iPhone |
| --- | --- | --- |
| Older match | <kbd>Enter</kbd>, or **Older match** | **Earlier match** |
| Newer match | :kbd[Shift+Enter], or **Newer match** | **Later match**, or <kbd>Return</kbd> |
| Close | <kbd>Esc</kbd>, or **Close search** | **Done** |

## Search across chats

Use the search field above the chat list. It opens one search over the chats: in the web client with a keyboard, the field, <kbd>/</kbd>, and :kbd[Ctrl+K]; in the iPhone app, the field, and :kbd[Cmd+K] on a hardware keyboard. What you type carries over. With nothing typed, it lists the chats and projects you opened last first. On History, in the Projects layout, and while selecting agents, the field filters the list in place, as it does on a phone in the web client.

| Scope | Finds |
| --- | --- |
| **Titles** | Chats and projects by name. Each new search starts here. |
| **Messages** | Message text and voice-note transcripts, newest first, up to 50 |
| **All** | Both |

- Message search needs two characters and runs when you pause typing.
- Exited conversations that match by title or project show under **Exited**.
- Muted agents rank after the rest, in chats, messages, and exited conversations alike.
- A result opens its chat. It opens at the chat's end, so use search in the chat to reach the message.
- With a keyboard, <kbd>↑</kbd> and <kbd>↓</kbd> choose, <kbd>Enter</kbd> opens, and <kbd>Esc</kbd> closes. An exited conversation asks before it resumes.

Search runs on the device, over the messages that device holds. Nothing is sent to the host to search, and a device that has loaded less of a chat finds less.

In [Simple](/using/simple-advanced/) the scopes are hidden and search finds chats and projects by name.

## The web client's keyboard

Press <kbd>?</kbd> outside a text box to see every shortcut. **Change shortcuts** at the bottom of that list opens Settings → Shortcuts.

Keys act alone, with no leader key, whenever no text box has the caret. <kbd>Esc</kbd> leaves the message box and <kbd>Enter</kbd> puts the caret back. An open dialog or menu takes the keyboard first.

### Go to

| Key | Goes to | Key | Goes to |
| --- | --- | --- | --- |
| <kbd>O</kbd> | Overview | <kbd>L</kbd> | Chats |
| <kbd>T</kbd> | Tasks | <kbd>H</kbd> | History |
| <kbd>C</kbd> | Calendar | <kbd>U</kbd> | Tree layout |
| <kbd>R</kbd> | Schedules | <kbd>P</kbd> | Projects layout |
| <kbd>E</kbd> | Sharing | <kbd>M</kbd> | Master |
| <kbd>S</kbd> | Settings | <kbd>/</kbd> | Search chats |

A plugin's screen takes the letter its plugin asks for when it is free (Resources: F), else the first free letter of its name, or else the last free letter, and keeps it. The worker gives the letter, so the chooser uses the same one after <kbd>g</kbd>. Rebinding a key to a plugin screen's letter gives that screen another.

| Key | Does |
| --- | --- |
| <kbd>Backspace</kbd> or :kbd[Alt+←] | Back: out of a project in the list, then off the screen |
| :kbd[Ctrl+K] | Search chats, projects, and messages, as <kbd>/</kbd> does; with nothing typed, the last opened first |
| <kbd>N</kbd> | New agent |
| <kbd>X</kbd> | Select agents |
| <kbd>V</kbd> | Talk to Master |
| <kbd>K</kbd> | Command |
| :kbd[Shift+R] | Mark all as read (press twice) |
| :kbd[Alt+↓] / :kbd[Alt+↑] | Next chat / previous chat |
| :kbd[Alt+Shift+↓] / :kbd[Alt+Shift+↑] | Next / previous chat needing you: a question or approval, then unread replies |
| :kbd[Alt+R] | Mark the chat as read |
| :kbd[Alt+.] | The chat's actions, as its ⋯ menu; arrows move, <kbd>Enter</kbd> picks |
| :kbd[Shift+Enter] | Send the message, from anywhere but a text box |
| <kbd>Esc</kbd> | Close the chat |
| <kbd>?</kbd> | Keyboard shortcuts |

On a Mac, <kbd>Ctrl</kbd> in this table is <kbd>Cmd</kbd>.

### Lists

Chats, History, Projects, and a project's agents all number their rows the same way, by position:

- <kbd>1</kbd>–<kbd>9</kbd> open the first nine rows.
- <kbd>A</kbd> then a digit opens the next nine (A1–A9), then <kbd>B</kbd>, <kbd>Q</kbd>, <kbd>W</kbd>, <kbd>Y</kbd>, and <kbd>Z</kbd>.
- No screen uses those six letters. After one, the list waits a moment for the digit. <kbd>Esc</kbd> cancels.

A chat opened from the keyboard leaves the caret out of its message box, so the next key goes on. A chat opened with the mouse puts it there.

With **Show shortcut hints** on in Settings → Shortcuts, each screen and row shows its key in one column at the right, on a computer with a keyboard and a mouse.

### In the message box

| Key | Does |
| --- | --- |
| <kbd>Enter</kbd> | Send |
| :kbd[Shift+Enter] | New line |
| :kbd[Ctrl+Enter] | Add to the queue |
| <kbd>Esc</kbd> | Leave the message box |
| :kbd[Ctrl+B], <kbd>I</kbd>, <kbd>E</kbd> | Bold, italic, code |
| :kbd[Ctrl+K] | Link the selected text. With nothing selected, it opens the search. |
| :kbd[Ctrl+Shift+X] | Strikethrough |

These are fixed. The iPhone app's message box takes :kbd[Cmd+B], <kbd>I</kbd>, <kbd>E</kbd>, :kbd[Cmd+K], and :kbd[Cmd+Shift+X] the same way on a hardware keyboard. In the full-screen editor <kbd>Enter</kbd> is a new line and :kbd[Ctrl+Enter] sends.

### On the overview

| Key | Does |
| --- | --- |
| <kbd>←</kbd> / <kbd>→</kbd> | Move between lanes |
| <kbd>↑</kbd> / <kbd>↓</kbd> | Move between cards |
| <kbd>Enter</kbd> | Open the chat |
| <kbd>/</kbd> | Search |
| <kbd>1</kbd>–<kbd>3</kbd> | Pick an option of the question in focus |
| <kbd>A</kbd> / <kbd>D</kbd> | Approve / deny |

While a card has the focus, its keys come before the ones above.

### Rebind a shortcut

Settings → Shortcuts lists every action in the first table.

| Button | Does |
| --- | --- |
| **Change** | Records the next keys you press. <kbd>Esc</kbd> cancels. |
| **Clear** | Leaves the action without a key |
| **Reset** | Puts the action's default back |
| **Reset all** | Puts every default back |

It refuses a key that is already another action's, a digit, and keys the browser never gives a page, such as the ones that open or close a tab. It warns when the browser has its own use for a key. The list's letters change the same way: type them in order, then <kbd>Enter</kbd>.

Your bindings are kept in that browser. Another browser, or another device, has its own.

## The terminal's keys

The chooser and the terminal overview have their own keys, set in `[tui.keys]`. See [The chooser](/using/chooser/) and [Configuration](/running/configuration/).
