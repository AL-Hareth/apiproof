---
description: Write and run apiproof tests for the endpoints that have none, then record real responses
argument-hint: "[endpoint, e.g. \"GET /users/{id}\", or blank for every untested one]"
---

Use the apiproof skill to test this project's API. Which endpoints to cover: $ARGUMENTS (blank means every endpoint `apiproof coverage` lists as untested).

1. Run `apiproof --version`. If the command isn't found, stop and ask the user how they'd like to install it (the install script, or a build from source, both in the Installation section of the apiproof README at https://github.com/AL-Hareth/apiproof). Don't install anything without their yes.
2. If the inventory is empty or missing, discover the routes first, as `/api-discover` does.
3. For each endpoint, `apiproof add` an item and fill in its request and `x-assert` checks, as the skill's "What to test for each endpoint" section describes. Run `apiproof lint` after editing.
4. Make sure the app is running locally (ask the user how to start it if you can't tell), then `apiproof run --format json`. Fix the items until every failure is a real bug in the app, never by loosening a check to hide one.
5. Once the run passes, `apiproof run --record` to save the real responses as examples. Follow the skill's safety rules: never run against production, and never write secrets into the collection.
6. Finish with a short summary: what you added, what passes, and any failures that look like bugs in the app.
