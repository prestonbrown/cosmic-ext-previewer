# Listing in the COSMIC™ Store

The COSMIC Store shows apps from two Flatpak remotes: Flathub and
[pop-os/cosmic-flatpak](https://github.com/pop-os/cosmic-flatpak). This app goes to
cosmic-flatpak. Why not Flathub is at the end.

A candidate entry is in [`store/cosmic-flatpak/`](../store/cosmic-flatpak/). Its manifest was
written with AI help. cosmic-flatpak allows that for the author's own app manifest. Flathub does
not.

## What goes in the PR

Two files, in a fork of pop-os/cosmic-flatpak:

```
app/io.github.prestonbrown.cosmic-ext-previewer/io.github.prestonbrown.cosmic-ext-previewer.json
app/io.github.prestonbrown.cosmic-ext-previewer/cargo-sources.json
```

`cargo-sources.json` is generated from `Cargo.lock` by `flatpak-cargo-generator.py`
(flatpak-builder-tools). It is a copy of `flatpak/cargo-sources.json` at the tagged commit.

## Steps, in order

1. **Rename the repo** to `cosmic-ext-previewer` on GitHub, if not done yet. The metainfo's
   homepage, bugtracker and screenshot URLs point there.
2. **Tag and push `v0.2.0`.** The screenshot URLs are pinned to that tag and 404 until it exists.
   Note its full commit hash: `git rev-parse v0.2.0^{commit}`.
3. **Check `flatpak/cargo-sources.json` matches `Cargo.lock` at the tag.** If `Cargo.lock` changed
   after the last regeneration, regenerate it and retag (see docs/DEVELOPING.md).
4. **Prepare the entry.** Copy `store/cosmic-flatpak/app/io.github.prestonbrown.cosmic-ext-previewer/`
   into your fork's `app/`. In the JSON:
   - delete the `x-note` key;
   - replace `COMMIT_OF_v0.2.0` with the hash from step 2;
   - copy `flatpak/cargo-sources.json` from the tag over the one in the entry.
5. **Build it the way their CI does**, from the fork's root:
   `just build io.github.prestonbrown.cosmic-ext-previewer`. The host needs `flatpak-builder`
   (`sudo apt install flatpak-builder just`). The first build compiles OpenCASCADE and takes
   15 minutes or more. Their CI runs this and nothing else; there is no separate lint step.
6. **Install from the local repo and try it:**
   ```
   flatpak --user remote-add --no-gpg-verify cosmic-test "file://$PWD/repo"
   flatpak --user install cosmic-test io.github.prestonbrown.cosmic-ext-previewer
   flatpak run io.github.prestonbrown.cosmic-ext-previewer ~/some/model.stl
   ```
   Try an STL, a STEP, a PDF, a video and a font. Press Down to step to the next file. Open a
   file from COSMIC Files with Open With. Remove the test remote afterwards.
7. **Commit** with your own message, for example "Add io.github.prestonbrown.cosmic-ext-previewer".
   `git commit -s` adds the Signed-off-by line for the DCO (about a quarter of recent commits there
   have one; it is not enforced).
8. **Open the PR and write the description yourself.** Their template is mandatory: keep its
   checklist and tick the one box. A PR without it is closed (#313).
9. **Approve CI.** First-time contributors' workflow runs wait for a maintainer to approve them.

## The PR description: what to cover

The checklist says that apart from your app's source and manifest, nothing in the PR may be
LLM-generated, **descriptions included**. So write it from scratch, in your own words. Don't paste
from this file. Points worth covering, judging by merged PRs (#351 Sound Recorder, #327 Murmur):

- One or two sentences on what the app is, with "for the COSMIC™ desktop", and that the viewer
  works on other desktops too.
- Source repo and the tag.
- One line per permission saying why (see the answers below).
- That it was built with `flatpak-builder --sandbox` as CI does, and what you tested.
- The AI disclosure, as in the README: written with substantial help from AI coding tools, and
  reviewed and tested by you. #351 disclosed that its code and manifest were written with AI help,
  and was approved and merged.

## The checklist, item by item

| Item | What it means here |
|------|--------------------|
| Trademark policy | The app ID and repo use `cosmic-ext-`, not `cosmic-` or `com.system76.` (policy 5.1, 5.2). The app calls itself "Previewer" and is described as "for the COSMIC™ desktop" (5.2). The metainfo uses the ™ symbol (4.3). The README says "COSMIC Files" and "COSMIC Store" without ™ in a few places; adding it would be safer. |
| No LLM content except your app's source and manifest | The manifest and app code are covered by the exception. The PR description, commit message and review replies are not: write them yourself. `cargo-sources.json` is tool-generated, not LLM output. |
| I understand the changes and can answer review comments | Be ready for the questions below. |
| Commit message describes the change | Your own message. |
| Tested and working | Steps 5 and 6. |
| DCO | You certify you have the right to submit the files under the project's licence. `-s` adds the sign-off. |

## Questions reviewers are likely to ask

**"This is a regular app. Have you tried Flathub?"** The maintainer asked exactly this on #379 (a
libcosmic file manager), which was then closed. #351 (Sound Recorder, a regular libcosmic app) was
merged. Answer in your own words. The facts:
- Flathub's AI policy: manifests must not contain AI-generated or AI-assisted content, and
  reviewers may reject based on the extent of generated material. This app is almost entirely
  AI-written, and says so.
- It is made for COSMIC, uses libcosmic, and follows the COSMIC theme. That is the honest
  reason for listing it in the COSMIC Store first. It is not COSMIC-only, though (next answer),
  so don't argue that it can't go to Flathub because of the desktop.

**"Is it only for COSMIC?"** No. Only Alt+Space quick preview is COSMIC-only:
- The viewer runs on any Linux desktop, Wayland or X11: GNOME, KDE Plasma, Xfce, Sway and others.
- Open With works in any file manager.
- The .deb's thumbnails also appear in GNOME Files, Nemo, Caja, and Thunar with Tumbler; not in
  Dolphin, which has its own thumbnail system.
- Alt+Space needs COSMIC Files and the COSMIC compositor, and the .deb.

**`--filesystem=host:ro`: why so broad?**
- A previewer opens whatever path it is handed: from a terminal, from Open With, and from a file
  manager over D-Bus (`ShowFile` sends a host `file://` path).
- Up/Down step through the other files in the same folder. With the document portal the sandbox
  sees only the one file it was given: tested, its folder listed only that file.
- Read-only. The app writes only to its own `~/.var/app` directory.
- `host` rather than `home` so files on USB drives and network mounts (`/media`, `/run/media`,
  `/mnt`) open too.
- Precedent in cosmic-flatpak: `host:ro` in keypeek, cosmic-ext-classic-menu and CosmicExtIsland;
  `host` (read-write) in Drives; `home` in papyrus and soulless-launcher. On Flathub: Loupe, Eye of GNOME, Gwenview and Okular use `host` (read-write),
  Evince and Papers use `home:ro` plus `/media:ro` and `/run/media:ro`, and GNOME's own previewer
  (Sushi, `org.gnome.NautilusPreviewer`) uses `home:ro`.

**Other permissions.** `wayland`, `fallback-x11`, `ipc`, `dri`: the window and GPU drawing for
3D models. `pulseaudio`: audio and video playback. No network, no session bus, and no
`xdg-config/cosmic`: libcosmic's cosmic-config reads the host config directory
(`HOST_XDG_CONFIG_HOME`), which `host:ro` makes visible. Check the theme follows light/dark in
your test run.

**Why is `xdg-config/cosmic` missing?** Most entries in the repo have it. Here `host:ro` already
covers reading it, and the app writes no COSMIC config from inside the sandbox.

**The pdfium archive is a prebuilt binary.** It is the pinned pdfium-binaries release that the
normal build also downloads, checked by sha256. Building PDFium from source needs Chromium's
toolchain. Precedent in the repo: papyrus pulls a static ffmpeg build, Murmur a prebuilt ONNX
Runtime.

**What doesn't work in the Flatpak?** Say so up front, the metainfo does too:
- No file-manager thumbnails. Flatpak exports only applications, icons, D-Bus services,
  search providers, krunner plugins, MIME packages and metainfo; there is no thumbnailer export.
- Alt+Space quick preview does not work. cosmic-comp hides the virtual-keyboard, data-control
  and toplevel-info protocols from sandboxed clients, and quick preview needs all three.
- `--install-shortcut` doesn't work either: it would write the sandbox's own config, not the
  host's.

**Build time.** The first build compiles OpenCASCADE from the `occt-sys` crate for STEP support.
It takes 15 minutes or more.

## Flathub: what it would take

Not recommended now. What it would need:

1. **The AI policy.** The manifest must have no AI-generated or AI-assisted content, and disclosure
   doesn't exempt it. Preston would have to write the manifest himself from scratch, not edit this
   one. The submission PR, commit messages, replies and any linter exception requests must not be
   written by AI either. AI-written app code
   isn't banned outright, but it must be disclosed with its extent, and reviewers "may reject a
   submission, including without further review, based on the extent or role of generated
   material". With an app this AI-written, a rejection is likely.
2. **Environment-locked.** Flathub rejects apps that "function only in highly specific
   environments such as requiring a particular desktop environment", with case-by-case
   exceptions. This app passes that test. Present it as a previewer for any Linux desktop,
   made for COSMIC, as the metainfo now does. The one COSMIC-only feature, Alt+Space, isn't in
   the Flatpak, so it doesn't belong in a Flathub listing at all.
3. **App ID.** For `io.github.` IDs Flathub derives the repo URL from the last ID component as-is.
   With `io.github.prestonbrown.cosmic-ext-previewer` that is the repo itself, and
   `flatpak-builder-lint manifest` no longer reports `appid-url-not-reachable` (checked after the
   rename). D-Bus interface names and object paths can't contain dashes, so they use
   `cosmic_ext_previewer`; the bus name keeps the dashes, which D-Bus allows.
4. **The name.** Flathub's trademark rule: third-party apps "made for GNOME or COSMIC cannot use
   `GNOME` or `COSMIC` in its name". The name users see is "Previewer", so that should pass. A
   reviewer may still ask about `cosmic` in the ID and package name. The answer: the COSMIC
   trademark policy (5.2) asks third-party software to use the `cosmic-ext-` namespace.
5. **Build from source.** Flathub wants every dependency built from source, with exceptions for
   well-known vendors. The prebuilt pdfium archive would probably need replacing or an exception.
6. **Permissions.** "Static permissions must be kept to an absolute minimum", and portals are
   mandatory where one covers the use case. The docs say nothing specific about `host:ro` for
   viewers, and the linter doesn't flag it. Expect to defend `host:ro`, or narrow it to
   `home:ro` plus `/media:ro`, `/run/media:ro` and `/mnt:ro`, as Evince and Papers do. Don't list
   both `home` and `host`: `finish-args-redundant-home-and-host` is never excepted.
7. **Screenshots.** At least one, linked from a tag or commit, not a branch. The metainfo uses
   the `v0.2.0` tag. Flathub mirrors them itself; `flatpak-builder-lint repo` reports
   `appstream-external-screenshot-url` and `appstream-screenshots-not-mirrored-in-ostree` on a
   local build, and that is expected. Brand colours are in.
8. **Runtime.** The linter warns that runtime 26.08 is available. cosmic-flatpak entries mostly use 25.08.

Sources: docs.flathub.org/docs/for-app-authors/requirements (Generative AI policy,
Environment-locked applications, Application ID, Control over domain or repository, No trademark
violations, Permissions, Building from source), .../metainfo-guidelines (Screenshots),
.../linter, and the cosmic-flatpak PR template and merged PRs named above.
