# Vercel: putting a site online

The owner makes a token at vercel.com/account/tokens and stores it with
`chelus env set VERCEL_TOKEN`. Vercel's program reads it from there. Don't pass it with
`--token`: that shows it to every program on the device.

1. **Is the folder linked already?** `.vercel/project.json` or `.vercel/repo.json` says yes.
   If the site is deployed from git, a `git push` is the deployment. Ask before pushing.
2. **Node is needed** for the program: `node --version`, then `npm install -g vercel`. That is
   a lot for a small device. If the project is on GitHub, connecting it once on vercel.com
   means nothing has to run here at all. Offer that first.
3. **Preview:** `vercel deploy --yes --no-wait` prints the address. With several teams, add
   `--scope TEAM`; `vercel teams list` shows them. Without a link, `--yes` creates a new
   project, so say that first.
4. **State and errors:** `vercel inspect ADDRESS`, `vercel inspect ADDRESS --logs`.
5. **Live for everyone:** `--prod`, only when the owner says so.

- If `VERCEL_ORG_ID` or `VERCEL_PROJECT_ID` is set, both must be.
- Previews may ask visitors to sign in to Vercel. That is a setting of the project, not a
  failed deployment.
- Settings the site needs are added with `vercel env add NAME`; the next deployment has them.
- Current options: `vercel deploy --help` and `https://vercel.com/docs/cli`.
