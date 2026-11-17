# README

The current README is good: a specific headline, an honest "It isn't" list, real
screenshots, a safety section. This is an edit, with the copy-editing skill's rule that
a line which already works is left alone.

## What changes

| Part | Now | Change |
| --- | --- | --- |
| Top | Logo, headline, badges, six anchor links | Add links to the site, the docs, and the tour. Add release and CI badges once they exist. The headline becomes the site's. |
| First visual | A still of the web dashboard | The hero loop as an MP4 that GitHub plays inline, with the still as fallback. |
| Intro | Two paragraphs | Keep. Add one sentence: "Add the people you live or work with, and share a project with them." |
| Why table | Five rows | Keep. |
| What you get | Eleven subsections with stills | Keep the text. Swap stills for capability clips where motion explains more: chooser jump, question card, marks. Each subsection links to the site's feature anchor and the docs page. |
| People | One sentence under the apps | Its own subsection, with the family and friends cases linked. |
| Is it for you | "It isn't a hosted service. There is no account or cloud." | Keep it true and add: "A hosted version is planned; today you run it yourself." |
| Quickstart | Clone and `bash install.sh`, needs Rust | Keep. The clone URL becomes the GitHub one. |
| iPhone | "No App Store build yet; build it yourself" | "Get the iPhone app on TestFlight", with the link; building it yourself stays in the docs. |
| Safety | "Agents Vendetta starts run in YOLO mode by default" | Rewritten once the default changes: agents ask for approval unless you turn it off. |
| Documentation table | Links into `docs/` | Link to the site's docs; keep the table. |
| Development | A block of commands | Move to CONTRIBUTING.md, leave three lines and a link. |
| Licence | AGPL and "contact the author" | Add the contact address. |
| New | | A "Use cases" section: four lines, each linking to its page and film. A "Community" line: where to ask, where to report. |

## Order

Headline and film · what it is · Use cases · Why · Works with · What you get · Is it for
you · Quickstart · How it works · Safety · Documentation · FAQ · Contributing · Licence.

## Rules

- Under 350 lines. The README sells and starts; the docs explain.
- No claim the site doesn't also make, and the same words for the same things.
- Every image and clip comes from the media pipeline and is replaced at each release.
- Clips are MP4 under 10 MB so GitHub embeds them; a still sits in the same place for
  mirrors that don't play video.
- Nothing in it names the owner's hosts.
