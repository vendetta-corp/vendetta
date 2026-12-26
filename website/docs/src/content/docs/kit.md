---
title: Components
description: Every component a docs page can use, as it renders. Writers copy from the source of this page.
pagefind: false
sidebar:
  hidden: true
---

This page isn't in the menu. It shows what `docs/WRITING.md` describes, so a change to the
theme can be checked in one place.

## Text

Body text is 16 px in ink-2 with a 72-character measure. **Strong** is ink at weight 500.
A [link](/start/install/) is ink with a hairline underline. Inline code looks like
`vendetta agent list`, and a glossary word like :term[person] has a dotted underline.

Keys are `<kbd>`: press <kbd>Alt</kbd> <kbd>s</kbd> for the chooser, or write
:kbd[Alt+w] for the overview.

- A list item.
- Another, with `code`.

## Notes

:::note
The worker applies the file about a second after you save it.
:::

:::caution
A paired phone of yours can add and remove people. Revoke a lost one at once.

A second paragraph sits under the first.
:::

## Code

```toml title="~/.config/vendetta/config.toml"
[plugins.terminal-tmux.keys]
chooser = "alt+s"    # opens the chooser
overview = "alt+w"   # opens the overview
```

```console
$ vendetta people add ani
folder     ok
workers    ok
address    https://workstation.example.ts.net/
```

```sh
vendetta notify start   # start the worker
```

```json
{"type":"request","id":1,"method":"list_agents","params":{}}
```

## Tabs

::::tabs
:::tab[Linux]
```sh
systemctl --user enable --now vendetta-notify.service
```
:::
:::tab[macOS]
```sh
launchctl kickstart gui/$(id -u)/dev.vendetta.notify
```
:::
::::

## Path

::::path
### Add them

Add a person with the name they'll see, then make their pairing code.

```console
$ vendetta people add ani --display-name "Ani"
$ vendetta people connect ani
pairing    7K2M-Q9
```

### Send them the code

They open the address on their phone and enter the code.

:::caution
The code works once.
:::

### Share the list

Create a sandbox project named groceries and share it with them.
::::

## Table

| | You | Them |
| --- | --- | --- |
| Prompt, answer, start agents in the project | Yes | Yes |
| Stop and delete | Yes | No |
| See your other chats | | No |

## Media

`::clip{slug=question-buttons}` puts a clip here once its manifest exists; until then
nothing renders.

::clip{slug=question-buttons}

::still[The chat on a phone]{slug=still-chat}
