---
description: Find every HTTP route in this codebase and record it in the apiproof inventory
argument-hint: "[directory or framework hint]"
---

Use the apiproof skill to discover this project's API routes. Extra guidance from the user, if any: $ARGUMENTS

1. Run `apiproof --version`. If the command isn't found, stop and ask the user how they'd like to install it (the install script, or a build from source, both in the Installation section of the apiproof README at https://github.com/AL-Hareth/apiproof). Don't install anything without their yes.
2. If there's no `.apiproof/` directory yet, run `apiproof init` in the project root.
3. Read the code and find every route, as the skill's Workflow and `references/discovery.md` describe: method, full path (with router prefixes), file and line.
4. Pipe them to `apiproof inventory add --json -` and fix any `inventory.source_not_found` warnings.
5. Run `apiproof coverage --format json` and finish with a short summary: how many endpoints you recorded, grouped by file, and how many have no test yet.
