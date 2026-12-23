# Chelus website

The product site and user documentation for Chelus, the Rust agent. Its line is "One agent. Every forgotten device you own." The design: warm cream, burgundy, large editorial serif headings, fine rules, a CSS drawing of an e-reader, illustrative phone photography, and a practical conversation demonstration. The homepage leads with where Chelus has actually run; no one phone is the pitch.

The device shelf is the site's promise. A device is "Running" only when it happened on the real thing; otherwise say what it is (young, Python edition, emulated only). The same table lives in `../README.md`, so change both together.

## Build and preview

Python 3.11+ only. No package install, framework, pip dependencies, analytics, third-party font request, or client router.

```sh
python3 website/build.py --base-path /chelus/
python3 -m unittest discover -s website/tests
cd website
python3 dev.py --host 127.0.0.1 --port 4173
```

The preview redirects `/` to `/chelus/` and rebuilds when authored content, templates, or assets change. Open the `/chelus/` path on that local server. Generated output is ignored under `dist/` and `.preview/`.

## Routes and source

| Route | Role | Source |
| --- | --- | --- |
| `/` | What Chelus is, where it runs, demonstration | `templates/home.html` |
| `/start/` | Requirements, install, key setup, first task | `content.py` |
| `/guide/` | Documentation introduction | `content.py` |
| `/guide/kindle/` | Cross-build, copy and sign-in on a jailbroken Kindle | `content.py` |
| `/guide/android-app/` | The app: what it is and what is unproven | `content.py` |
| `/guide/telegram/` | Bot setup and bridge limits | `content.py` |
| `/guide/memory-and-skills/` | Persistent facts and procedures | `content.py` |
| `/guide/notes/` | The notes folder | `content.py` |
| `/guide/tools-and-approvals/` | Tools, permissions, shell boundary | `content.py` |
| `/guide/scheduling/` | Scheduled prompts and script jobs | `content.py` |
| `/reference/` | Commands, defaults, paths, limitations | `content.py`, `../src/config.rs` |

`build.py` assembles real HTML directory routes from the shared `templates/base.html`. `assets/site.css` holds the responsive design, and `assets/site.js` adds mobile menu behavior and clipboard buttons. Links, content, and navigation remain usable without JavaScript. All assets are self-hosted; the browser makes no external requests unless the visitor follows a link.

`{{base}}` in authored HTML is replaced with the configured deployment prefix. Default `/chelus/` matches the project Pages URL; `/` also works. Do not introduce browser-history routing or absolute `/assets/` links. The reference page's defaults table is read from `impl Default for Settings` in `../src/config.rs` at build time, without compiling Chelus or touching private runtime paths; the build fails if a default can no longer be read.

## GitHub Pages

`.github/workflows/pages.yml` checks pull requests and builds/deploys changes on `main`. Actions are pinned to verified release commit SHAs. Select **Settings → Pages → Build and deployment → Source: GitHub Actions**. Enabling Pages alone may leave a branch-source configuration; the workflow expects Actions mode.

The production URL is `https://chelus.clankclub.site/`. The configure step supplies the base path; the workflow falls back to `/` for the custom domain. Update `ORIGIN` in `build.py` if the domain changes.

Known problem (2026-12-22): HTTPS on the custom domain is answered with GitHub's `*.github.io` certificate, so browsers reject it; plain HTTP works. The domain's CNAME still points at `clankclub.github.io` although the repository now belongs to `tdotlab`, which is the likely cause. Fixing it takes a DNS change and the repository's Pages settings.

Pull-request runs build and test only; they do not publish. Only `main` can deploy, with Pages write and OIDC permissions restricted to the deployment job. Never publish a new branch or change a Pages setting without the user's public-repository approval.

## Content and asset maintenance

- Setup and behavior must match `../README.md` and the implementation. Current live verification and release status belong in `../docs/STATUS.md`; link there rather than copying its changing test history.
- The site remains pre-1.0 until a release is actually made. The agent runs on the device; the model is remote (an API key for one of ten named services, a ChatGPT sign-in or another OpenAI-compatible API). Do not imply offline inference, universal device support, sandboxed shell access, or reliable Android background survival.
- `phone-front.webp` and `phone-back.webp` are AI-generated illustrative photography, visibly captioned. They are not evidence or photographs of the owner's installation. Replace them with real supplied device photography when available; keep the art direction and image dimensions. Generated imagery must not contain private real-world details.
- Brand symbol is reused verbatim from `../assets/chelus-header.svg` by the build. `assets/social-card.png` is an old rendering that still says Termux, so no page links it; re-render it from the header before restoring `og:image`.
- Libre Caslon Display is self-hosted under its included OFL license. The system serif and monospace stacks are fallbacks and body faces. Bootstrap Icons SVGs are unmodified vendored upstream assets with their MIT license.

Before publishing: run the route and link tests, a production build and `cargo test`, then check desktop and phone widths in a browser, including the menu, keyboard focus and copy buttons. Pushing to `main` publishes the site.
