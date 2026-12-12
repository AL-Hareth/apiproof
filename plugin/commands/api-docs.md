---
description: Build the apiproof docs site from the recorded examples, or open it in a local viewer
argument-hint: "[serve | build [output directory]]"
---

Use the apiproof skill to produce this project's API docs. Requested mode: $ARGUMENTS (blank means `build` into `.apiproof/site`).

1. Run `apiproof --version`. If the command isn't found, stop and ask the user how they'd like to install it (the install script, or a build from source, both in the Installation section of the apiproof README at https://github.com/AL-Hareth/apiproof). Don't install anything without their yes.
2. Run `apiproof lint`. If items have no recorded examples yet, say which ones and suggest `/api-test` to record them; the docs show requests without responses until then.
3. For `serve`, start `apiproof serve` in the background and give the user the address it prints. For `build`, run `apiproof build --out <directory>` and tell the user where the site is and that it's plain static files they can host anywhere (GitHub Pages, for example).
