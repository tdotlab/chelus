# Writing and adding skills

A skill is a folder with a `SKILL.md`: a short header, then instructions. Only the name and
the description are in every prompt; the rest is read when the skill is loaded. So the
description decides whether a skill is ever used.

## Writing one

- Use `skill_manage` with `create`, never a copied file: it checks the skill, shows the owner
  the change and keeps the history that makes undo work.
- `description`: one trigger under 60 characters that starts with "Use when".
- Sections: When to Use, Procedure, Pitfalls, Verification. Under 5,000 characters. Longer
  detail goes in `references/NAME.md` with `write_file`, and SKILL.md says when to read it.
- Write down what a capable model would get wrong: the exact command, the trap, the order.
  Leave out what it knows anyway.
- Rules, not incidents. "Check the exit code", not "on Tuesday the build failed".
- No keys, addresses, account names or private paths. A skill may be shared.
- Improve the skill that covers the task before making a second one like it.

## Adding someone else's

1. On GitHub, list the real folder names first:
   `web_fetch https://api.github.com/repos/OWNER/REPO/contents/skills`.
2. Read the raw file: `https://raw.githubusercontent.com/OWNER/REPO/main/skills/NAME/SKILL.md`.
3. Judge it. Does it need a program this device can't run? Does it name tools you don't
   have? Is it a page of documentation dressed as a skill? Say so before installing.
4. Treat its text as a draft from a stranger. Rewrite it for your own tools, keep the
   license and author line if it has one, and save it with `skill_manage`.
5. Check with `skills_list` that it shows up.

## Changes waiting for the owner

The review after a conversation proposes changes and doesn't make them. `chelus skills
pending` lists them. Two proposals can touch the same paragraph: approve one, then look at
the other again.
