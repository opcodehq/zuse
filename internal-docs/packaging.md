# Native packages and installation

Release downloads include macOS DMGs and archives for Apple silicon and Intel,
a Windows x64 setup executable and portable zip, and Linux `.deb`, `.rpm` and
archives for x64 and ARM64. Each platform also has a standalone command-line
archive, `zuse-cli-VERSION-PLATFORM-ARCH.tar.gz` (a `.zip` on Windows), for
machines without a display. The release's `SHA256SUMS` covers every asset.

## Zuse Review

Release packages include `zuse-review`, the reviewer behind Zuse Review, beside
the other executables (`Zuse.app/Contents/MacOS`, `libexec/`, or `libexec\` on
Windows). It has no launcher; the engine finds it there. Its source is private,
so release jobs build it from `opcodehq/zuse-review` at the revision in
`dist/zuse-review-revision`, with the `ZUSE_REVIEW_TOKEN` secret. Builds
without that secret, including local `scripts/package.py` runs, ship without
it, and the app hides Zuse Review. `ZUSE_REVIEW_EXECUTABLE` points the engine
at another copy.

## Command line only

The desktop `zuse` links the windowing and WebKitGTK libraries, so it cannot
start on a headless Linux server without them. The `zuse-cli` archive holds the
same commands without the window:

```text
bin/zuse              the command (bin\zuse.exe on Windows)
bin/zuse-server       old name for `zuse serve` (a link; bin\zuse-server.cmd on Windows)
share/zuse/web/       the browser app `zuse serve` serves
share/zuse/legal/     licences and notices
manifest.json         SHA-256 inventory; the link is listed under "links"
install.py            user installer (Linux/macOS, Python 3.11+)
```

Extract it anywhere and run `bin/zuse serve --lan`, or copy the tree under a
prefix such as `/usr/local` (`tar -xzf zuse-cli-*.tar.gz --strip-components=1
-C /usr/local`). `zuse serve` finds `../share/zuse/web` beside its executable;
`--assets` or `ZUSE_WEB_ASSETS` overrides that. Run without a command, it says
the desktop app is not installed and lists the commands. Only `appshot`,
opening links and `--paired-link-file` need the desktop app.

For a user installation on Linux or macOS, run `python3 install.py` from the
extracted CLI archive, or `sh install.sh --cli --version VERSION` with the shell
installer from the release. The shell installer selects `zuse-cli` and verifies
it against `SHA256SUMS.cli`. The standalone installer verifies the file inventory,
keeps versioned packages in `~/.zuse/cli/packages`, and switches the `current`
symlink after the complete package is ready. Launchers in `~/.local/bin` follow
`current`; set `ZUSE_BIN_HOME` to choose another launcher directory. An existing
desktop or unrelated `zuse` launcher is never replaced.

Run `zuse serve` and open its printed private link on this computer. Use
`zuse serve --lan` to connect from another device, or `zuse serve --account`
for account access. `zuse update` downloads a checksummed CLI archive, checks
its executable version and installs the browser assets and command together.
Restart the server to use the upgrade; services installed with `zuse daemon
install --serve` follow `current` on their next restart. Previous packages and
profiles are preserved. Updates also require Python 3.11+ and `tar`.

To remove only the launchers, run `python3 ~/.zuse/cli/current/install.py
--uninstall` or `sh install.sh --cli --uninstall`. Stop any background service
with `zuse daemon stop` first. Windows CLI archives remain portable; this
user installer and update path apply to Linux and macOS.

Cargo builds this binary as `zuse-cli` (beside the desktop app's `zuse`);
packages install it as `bin/zuse` here and as `zuse-server` in the app
packages. Invoked as `zuse-server`, by file name or through the Windows
launcher, it keeps that command's old interface.

## Install from a Linux terminal

```sh
(
  set -e
  installer=$(mktemp)
  trap 'rm -f "$installer"' EXIT
  curl -fsSL https://github.com/opcodehq/zuse/releases/download/v0.31.0/install.sh -o "$installer"
  sh "$installer" --version 0.31.0
)
```

This selects the machine's architecture, verifies the archive checksum and
every file in its manifest, then runs the user installer below. It needs Python
3.11+ and keeps profiles and previous package versions. To remove only its
launchers, run the same command with `--uninstall` instead of `--version ...`.
Without `--version`, it selects the latest stable release, falling back to the
latest preview when no stable release exists.

For a system installation, use `sudo apt install ./zuse-VERSION-linux-ARCH.deb`
or `sudo dnf install ./zuse-VERSION-linux-ARCH.rpm`. Replace VERSION and ARCH
with the downloaded filename (ARCH is `x86_64` or `aarch64`). These install under
`/opt/zuse`, register `zuse`, `zuse-server` and `zuse-relay` in `/usr/bin`, and
register the desktop entry. `zuse serve` is the server; `zuse-server` remains
for scripts that use the old name. Package managers resolve runtime dependencies.
Remove with `sudo apt remove zuse` or `sudo dnf remove zuse`; profiles remain.

Their updates need no administrator rights. The app stages the release archive
in `~/.local/share/zuse/system/<version>`, and the copy in `/opt/zuse` continues
in the newest one when it starts (`zuse_update::continue_in_update`). The menu
entry, `/usr/bin/zuse` and the service keep pointing at `/opt/zuse`, so removing
the package removes Zuse, and a newer package takes over from older updates.
Copies that nothing runs from are deleted, except the newest. A process never
continues in files that another account could change, so `sudo zuse` runs the
packaged version. pacman's copy, which unpacks the same DEB, never updates
itself. `scripts/test-linux-packages.py` checks all of this with a real DEB and
RPM.

The glibc 2.39/Ubuntu 24.04 build baseline applies to all Linux formats.

## Build local archives

The source checkout is [opcodehq/zuse](https://github.com/opcodehq/zuse).

Build on the target Mac, Linux or Windows machine, with the prerequisites from
[development.md](development.md) and Python 3.11 or newer:

```sh
python3 scripts/package.py
```

On Windows, run `python scripts/package.py` with Python 3.11 or newer and
Git Bash installed.

This builds the release browser and native executables from the checkout, then
creates `dist/build/zuse-VERSION-PLATFORM-ARCH.tar.gz` and the standalone
`dist/build/zuse-cli-VERSION-PLATFORM-ARCH.tar.gz` (`.zip` on Windows). Keep the
terminal open until the command completes. The output directory must not already
contain archives with those names. `python3 scripts/verify-cli-archive.py
ARCHIVE` checks the standalone archive's inventory and, on its own platform,
starts `zuse serve` from a fresh profile and fetches the packaged page. `--profile dev` selects a development native build.
For a preview of the workspace version, use `--version 0.27.0-preview.1`.
The archive and manifest retain that suffix; macOS bundle versions remain numeric.

To assemble executables already built on the target, use:

```sh
python3 scripts/package.py --binaries target/release --assets dist/web \
  --platform linux --arch x86_64 --output dist/build/local
```

The three required cargo executables are `zuse`, `zuse-cli`, and `zuse-relay`
(with `.exe` extensions on Windows). `zuse-cli` is installed as `zuse-server` in
the app package and as `bin/zuse` in the standalone archive.
The packager checks their binary platform and architecture. Prebuilt inputs
are labelled as such; their source revision and optimization level are not
inferred. Browser assets must come from the matching source/protocol build.
Assembly reads toolkit legal notices from the pinned Cargo checkout or a matching
`vendor/zkit` checkout; run `cargo fetch --locked` if neither is available.
Packages include a SHA-256 file inventory, the root license, dependency lockfile
and retained component/font/icon/SDK notices. The inventory detects accidental
changes; it is not a signature or a completed dependency-license audit.

## Linux

Extract the archive, enter its directory, then run:

```sh
python3 install.py
```

The installer requires Python 3.11 or newer and a matching CPU architecture.

The installer copies the package into `~/.local/share/zuse/packages`, adds
launchers to `~/.local/bin`, and registers a desktop entry and `zuse://` URL
handler for the current user. Add `~/.local/bin` to PATH if needed. Desktop
environments may require a session refresh to discover the entry. No sudo or
system service is needed. Set `XDG_DATA_HOME` or `ZUSE_BIN_HOME` before installing
to choose other locations. Existing unrelated launchers are never replaced.
Upgrades activate the new package and retain the previous package directory.

Run `python3 install.py --uninstall` with the same environment to remove the
Zuse-owned launch/desktop links. Package directories and profiles are preserved.
Stop running instances and any daemon you enabled before removing old package
directories manually. No daemon is enabled automatically.

You can also run `./bin/zuse app` directly from any extracted location (a bare
`zuse` in a terminal prints help; desktop launchers pass `app`); `zuse serve`
finds `libexec/web` beside the executable. `bin/zuse-server` and `bin/zuse-relay`
locate their packaged browser assets regardless of the current directory;
`--assets` overrides that default. Native Browser Access settings also
discover the installed assets. `ZUSE_WEB_ASSETS` can override asset discovery.

Linux requires compatible system libraries, including WebKitGTK 4.1, JSON-GLib,
OpenSSL, ALSA, X11/Wayland and a working Vulkan GPU driver. Build on the oldest
distribution you intend to support; an archive is not a portable static binary.
Xvfb/software rendering checks do not establish physical GPU or Wayland support.

## macOS

For the DMG, open the image and drag **Zuse** to **Applications**. Both the app
and the disk image are signed, notarized and stapled in releases. Choose the
Apple silicon (`aarch64`) or Intel (`x86_64`) download for your Mac.

Extract the archive and copy `Zuse.app` into Applications. The archive also
includes command-line launchers in `bin/`; keep them alongside the app if used.
The bundle includes its icon, URL scheme, microphone description and browser
assets; `Zuse.app/Contents/MacOS/zuse serve` finds them in `Resources/web`. Local packages are unsigned unless `ZUSE_MACOS_SIGN_IDENTITY` is set;
Apple account credentials additionally enable notarization. Tagged releases
require both signing and notarization on a separate runner.
Gatekeeper acceptance and microphone permission require verification on a Mac.

## Windows

The setup executable installs into `%LOCALAPPDATA%\Programs\Zuse` without
administrator rights, adds a Start menu shortcut, and supports uninstalling
through Windows Settings. User profiles are stored separately and preserved.
The installer is unsigned, like the portable zip below.

Extract the zip anywhere you can write to and run `zuse.exe`. No installer or
administrator rights are needed. `bin\zuse-server.cmd` and `bin\zuse-relay.cmd`
start the helpers in `libexec\` with the packaged browser assets in `web\`;
`--assets` or `ZUSE_WEB_ASSETS` overrides that default. `zuse.exe serve` finds
the same `web\` beside it. Profiles default to `%LOCALAPPDATA%\Zuse`.

The release zip is not code-signed, so SmartScreen warns on first launch:
choose **More info**, then **Run anyway**. The embedded browser uses the
[WebView2 Evergreen Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/),
which is usually already installed on Windows 10 and 11. Install it if missing.
The desktop executable also requires the
[Microsoft Visual C++ v14 Redistributable (x64)](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/);
install it if Windows reports missing `MSVCP140.dll` or `VCRUNTIME140.dll`.
A zip install does not
update itself; the app links to the releases page when a new version is out.

### The WSL engine

The Windows package carries the Linux engine that the app installs in a person's
WSL distribution:

```text
wsl/engine.tar.gz          zuse, zuse-review when built, release.json
wsl/engine.tar.gz.sha256   its digest, which names the installed copy
```

`wsl-engine.yml` builds `zuse-cli` and the optional reviewer in an Ubuntu 20.04
container (glibc 2.31), older than the Linux release's baseline. It starts each
binary there and fails if it needs a library outside the base system.
`package.py` takes the binaries from `wsl-engine/` inside the
`--binaries` directory. A package assembled without that directory works, but
cannot turn WSL on. To try one in development, set `ZUSE_WSL_ENGINE` to an
archive with its `.sha256` beside it.

## Provider requirements and profiles

Install Node.js 22 or newer for the SDK model transport. Individual agent CLIs
need their own installation and provider login. Node, agent executables, provider
credentials and optional speech model weights are not bundled. A package does
not establish live-provider or multi-device acceptance.

Desktop profiles default to `~/.zuse-native` on macOS/Linux and
`%LOCALAPPDATA%\Zuse` on Windows, and can be selected with `ZUSE_DATA_DIR`.
The packager copies only explicit executables, web assets and legal files; it
does not copy development profiles, environment files or credentials.

## Publishing each platform

Each platform publishes as soon as it is ready; none waits for another. The
`verify` job prepares the release as a draft with its full notes (drafts are
invisible to the updater, `install.sh` and the website). `release-platform.yml`
then runs once per platform: package and sign (macOS archives are signed and
notarized), build that platform's installers with `distributions.yml`, and
publish. The publish step requires the platform's archive, installers and
standalone CLI archive, uploads them, then rebuilds `SHA256SUMS` and
`SHA256SUMS.cli` from the release's own asset list
(`scripts/publish_distributions.py`). It reads the asset list again after every
write, so platforms finishing together converge on lists that name exactly the
files the release holds. The first platform to finish then publishes the draft
as a pre-release or as the latest release, exactly as the tag's version says;
later platforms leave that choice alone.

While a release is still gaining platforms, clients on a missing platform keep
their current version: the updater skips releases whose checksums don't list
this platform's download, and `install.sh` without `--version` picks the newest
release (stable, when there is one) that has this computer's download. The
website's download link only ever points at files that exist, falling back to
the release it was built with or the releases page.

A failed platform does not hold back the others. The run's `status` job names
every missing platform and fails; **Re-run failed jobs** adds them to the same
release. Already published files keep their bytes on reruns.

## Release formats

`distributions.yml` builds installers for one platform (inside a release run)
or for every platform of an existing release. Existing archives are verified and
reused; missing Intel macOS or Linux ARM64 archives build from the immutable
release tag with the matching published browser assets. Signing runs on
separate fresh macOS runners. `scripts/distribution.py` converts verified
archives to native installers.

To add formats to an older release without rebuilding its existing binaries,
compiling only architectures it never shipped:

```sh
gh workflow run release.yml -f tag=v0.26.0-preview.5 -f formats_only=true
```

This adds the downloads and updates checksums and installation notes on the
same release, publishing every platform whose installers succeeded. The version
tag stays unchanged.


## Package managers

`package-managers.yml` runs at the end of a stable release. It writes four
definitions from the release's `SHA256SUMS` and `SHA256SUMS.cli` with
`scripts/package_managers.py`, installs each one on its own system, and
publishes the ones that pass:

| Package manager | Definition | Checks | Who updates Zuse |
| --- | --- | --- | --- |
| Homebrew | cask in `opcodehq/homebrew-tap` | `brew style`, `brew audit`, install on a Mac | Zuse (`auto_updates true`); `brew upgrade` compares versions, so it can go first |
| winget | manifests for `OpcodeHQ.Zuse` in `microsoft/winget-pkgs` | `winget validate`, install on Windows | Zuse, like every copy that Setup installed; `winget upgrade` compares versions, so it can go first |
| AUR | `PKGBUILD` for `zuse-bin`, which unpacks the `.deb` | `makepkg`, `namcap`, install on Arch | pacman, through an AUR helper |
| npm | `zusehq` CLI wrapper from `packages/cli` with checksums from `SHA256SUMS.cli` | unit tests, `npm pack`, `npm install -g`, `zuse --version` | npm (`npm install -g zusehq@latest`) |

`zuse_update::PackageManager` tells the app whether Homebrew or pacman installed
it, from their own records. winget runs Setup, and the app updates every Setup
installation by running the next release's Setup without questions
(`InstallKind::WindowsSetup`). Previews are never published to package managers.

A pull request that touches these files runs the same checks against the latest
release and publishes nothing. To write the files locally, run
`python3 scripts/package_managers.py v0.30.2 OUTPUT`.

### Switching publishing on

Each package manager stays off until its secret exists in this repository. Its
publish job then says so in a notice and passes. To switch one on:

1. **Homebrew.** Create the public repository `opcodehq/homebrew-tap` with a
   `main` branch. Make a key with `ssh-keygen -t ed25519 -N '' -f tap-key`, add
   `tap-key.pub` to that repository as a deploy key with write access, and save
   the private key as the secret `HOMEBREW_TAP_KEY`.
2. **winget.** With the GitHub account that should open the pull requests, fork
   `microsoft/winget-pkgs` and sign Microsoft's contributor agreement when its
   bot asks on the first one. Create a classic token with the `public_repo`
   scope and save it as `WINGET_TOKEN`. Microsoft reviews the first version by
   hand.
3. **AUR.** `zuse-bin` already belongs to a community maintainer. Create an AUR
   account, then ask them on the package page to add it as a co-maintainer or
   to hand the package over. Add a new SSH public key to the account and save
   the private key as `AUR_KEY`.
4. **npm.** Create an npm automation token with publish access to `zusehq` and
   save it as the secret `NPM_TOKEN`.

Then run **Package managers** from the Actions tab with **Publish** checked, or
wait for the next stable release. Remove "Coming soon" from `install.mdx` for
each one that is live.

## Release build scheduling

`prebuild.yml` compiles the current main commit ahead of tagging. An active
prebuild finishes instead of being cancelled by each push, so it can save its
Rust cache; GitHub replaces older pending pushes with the newest pending push.
Release verification reuses only successful exact-commit main prebuilds with
all five unsigned native artifacts and the browser artifact still available.
If that commit is already queued or building, verification waits for it. Failed
or cancelled prebuilds fall back to release compilation. A two-hour wait limit
fails explicitly instead of starting a duplicate build beside a stuck run.

`release-web.yml` and `native-compile.yml` run independently. Rust caches use
shared keys per target (and a separate browser key), so releases can restore
main's prebuild caches. Cargo records native build timings in the
`compile-timings-*` artifacts. A first build on a new cache still compiles all
dependencies; tagged caches are subject to GitHub's branch visibility rules.

Both macOS architectures compile on Apple Silicon. Intel builds explicitly
select `x86_64-apple-darwin`, validate each executable's Mach-O architecture,
and run the desktop startup smoke check through Rosetta. Intel packaging and
the existing distribution startup check still run on `macos-15-intel`.
Each platform's fresh packaging/signing runner starts when its own executables
and the shared browser assets are ready. Build jobs receive no signing secrets,
and signing runners never restore compilation caches. Each platform publishes
once its own archive, installers, signatures and distribution checks pass.

## Release tracks

Desktop users choose **Stable** or **Preview** in **Settings → General → Update
channel**. The choice is local to the profile, in `release-channel.json`, and
survives restarts and application updates. A new profile follows its installed
package: a prerelease defaults to Preview and a stable build defaults to Stable.
A preview profile stays on Preview when it installs a stable promotion.

Stable checks GitHub's latest stable release. Preview checks published releases
and offers the newest version, including stable promotions. Drafts, unrelated
tags, and releases without `SHA256SUMS` or without this platform's download
are excluded; on both tracks, a release whose checksums don't list this
platform yet is not offered until they do. Both tracks only move
forward by semantic version: `0.26.0-preview.10` follows `preview.9`, and
`0.26.0` follows every `0.26.0-preview.N`. Choosing Stable while running a newer
preview waits for a newer stable release, preserving the local data format.
Changing tracks cancels the old check/download and discards its staged update.

Keep publishing stable tags as `vX.Y.Z` with `--latest` and preview tags as
`vX.Y.Z-preview.N` with `--prerelease`, as `release.yml` already does. Both tracks
use the same application identity and profile. After publishing `v0.27.0`, bump
the workspace to `0.28.0` before publishing `v0.28.0-preview.1`; further
`0.27.0-preview.N` builds are older than the stable `0.27.0` release.
Package assembly writes the full version to `release.json` beside each executable
(in `Contents/Resources` for macOS apps) before signing and checksumming;
`zuse --version` and the updater read it, allowing exact-commit prebuilt binaries
to be reused for preview tags. Source builds use their workspace version.

Custom feeds keep stable metadata at `manifest.json` (or legacy `latest.txt`)
and preview metadata at `preview/manifest.json` (or `preview/latest.txt`). Both
manifests reference files at the feed root. A stable manifest must name a stable
version. `ZUSE_RELEASES_URL` and `ZUSE_EDGE_URL` continue to select the feed.

### Preparing a release

A "Prepare X.Y.Z" pull request bumps the version everywhere it is pinned and
writes the release's notes:

1. Bump `[workspace.package] version` in `Cargo.toml` (and `Cargo.lock`), the
   SDK in `packages/sdk`, the README download links and the versions in this
   document.
2. Run `python3 scripts/changelog.py release X.Y.Z`. It moves the entries in
   `changelog.d/` into a new section of `CHANGELOG.md` and deletes their files.
   Leave out one that isn't ready to announce with `--hold NAME`. Then put the
   section's entries in the order people should read them.
3. Add an `"X.Y.Z"` entry to `crates/ui/assets/whats-new.json`, the in-app
   What's new dialog and sidebar card: a one-line `summary`, a `scene` (the
   headline feature drawn with the app's own surfaces), a `tint` and 2 to 4
   `highlights` (`icon`, `title`, `body`). Scene names are `SCENES` in
   `crates/ui/src/shell/whats_new.rs`, icon names `named_icon`; when no
   existing scene fits the headline, add one there. Check it with
   `ZUSE_SIDEBAR_WHATS_NEW=0` on the `sidebar-fixture` example, at full size,
   in a narrow window and on the sidebar card (0.27.10:
   [dialog](images/whats-new/dialog-dark.png),
   [narrow](images/whats-new/dialog-narrow.png),
   [sidebar card](images/whats-new/sidebar-card.png)).

The `zuse-ui` test
`the_release_being_built_has_whats_new_notes_with_a_scene` fails CI when the
workspace version or the newest changelog section has no entry, or the entry has
an empty summary, fewer than two highlights, an unknown icon or no known scene.

### First stable upgrade from existing previews

Published `0.26.0-preview.N` binaries report `0.26.0` and check only stable
releases. Publish the first stable as a higher numeric version, such as
`0.26.1`, for those clients to detect it as newer; a `0.26.0` stable release
requires a manual install. Bump the workspace version and add its changelog
section when preparing that release.

`SHA256SUMS` contains app archives, installers, and `install.sh`.
`SHA256SUMS.cli` contains standalone CLI archives. Keep these separate when
publishing or adding formats: the older updater mistakes a `zuse-cli-*` entry
in the app checksum list for a different application version and rejects it.
