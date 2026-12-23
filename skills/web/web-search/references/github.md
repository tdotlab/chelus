# Reading GitHub without cloning

`web_fetch` against the public API: no key, no approval. Without a key it allows 60 calls an
hour for each internet address, so plan them.

| To see | Address |
|---|---|
| Someone's repositories | `https://api.github.com/users/OWNER/repos?per_page=100&sort=pushed` |
| About one repository | `https://api.github.com/repos/OWNER/REPO` |
| All its files | `https://api.github.com/repos/OWNER/REPO/git/trees/main?recursive=1` |
| The latest release and its downloads | `https://api.github.com/repos/OWNER/REPO/releases/latest` |
| Open issues on a word | `https://api.github.com/search/issues?q=WORD+repo:OWNER/REPO+state:open` |
| One file | `https://raw.githubusercontent.com/OWNER/REPO/main/PATH` |

- Files from `raw.githubusercontent.com` don't count against the 60.
- The main branch may be `master`; `default_branch` in the repository's data says so.
- A long file list is saved whole. Page it with `read_file` or search it.
- A README says what was planned. Recent commits, releases and issues say what is.
- Private repositories don't show up. Not finding one doesn't mean it doesn't exist.
