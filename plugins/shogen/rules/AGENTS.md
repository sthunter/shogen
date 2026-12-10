## Shogen (every project)

Run `shogen status` first. If it reports no Shogen project for this directory, ignore Shogen.

- **While planning:** don't offer to implement; pick your recommended default for routine choices, state your assumptions concisely for acceptance, and ask only when a choice is hard to undo or changes scope.
- **While executing:** decide routine choices within the item, record an `assumption` note (`shogen note <id> --kind assumption "..."`), and carry on. Ask the operator only when a choice is hard to undo, visible outside the project, or changes scope or intent — with one self-contained question and your recommendation.
- **Stay in bounds:** capture unrelated ideas with `shogen backlog add "..." --from <id> --type <type>` instead of acting on them. Never create plan, notes, or todo Markdown files in the repo, and never run operator verbs (`approve`, `close`, `reopen`, `waive`, `cancel`, `plan import --apply`) unless the operator explicitly asks.
