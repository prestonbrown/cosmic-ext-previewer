# Candidate pop-os/cosmic-flatpak entry

**For pop-os/cosmic-flatpak only.** The manifest was written with AI help. cosmic-flatpak's PR
checklist allows that for the author's own app source and manifest. Flathub does not allow
AI-generated or AI-assisted content in manifests, so don't submit this one there.

- `app/io.github.prestonbrown.cosmic-ext-previewer/` uses the repo's layout: `<id>/<id>.json` plus
  `cargo-sources.json`.
- The source is the git repo, pinned by tag and commit, as about half of the existing entries do.
  `COMMIT_OF_v0.2.0` is a placeholder: put in the commit hash of the v0.2.0 tag.
- Delete the `x-note` key before submitting.
- `cargo-sources.json` must match `Cargo.lock` at the tagged commit. Copy `flatpak/cargo-sources.json`
  from the tag.
- Steps, checklist and likely reviewer questions: [docs/STORE.md](../../docs/STORE.md).
