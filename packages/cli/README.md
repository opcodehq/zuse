# zusehq

Standalone Zuse CLI and browser workspace (`zuse serve`, `zuse daemon`, `zuse pair`, `zuse link`, `zuse doctor`, `zuse usage`, `zuse mcp`) — without installing the desktop app or Python.

## Install

```sh
npm install -g zusehq
```

Or run directly without a global install:

```sh
npx zusehq serve
```

Global install adds both `zuse` and `zusehq` to your `PATH`.

## Start the web app

```sh
zuse serve
```

Open the printed `http://127.0.0.1:27656/#token=…` link in your browser.

For access from another device on your network or Tailscale:

```sh
zuse serve --lan
zuse serve --lan --tailscale-serve
```

To keep it running in the background as a user service:

```sh
zuse daemon install --serve --lan
```

## How it works

This package downloads the checksum-verified `zuse-cli` archive for your platform (`linux-x86_64`, `linux-aarch64`, `macos-aarch64`, `macos-x86_64`, or `windows-x86_64`) from [GitHub Releases](https://github.com/opcodehq/zuse/releases), checks the archive and every extracted file against `manifest.json`, and caches the binary and bundled browser app under `~/.zuse/npm-cli/`.

If your package manager skips `postinstall` scripts (for example `bun`, `pnpm`, or `npm --ignore-scripts`), the binary is downloaded and verified automatically on first run.

## Update

```sh
npm install -g zusehq@latest
```

## Documentation

- [Serve CLI docs](https://docs.zuse.sh/serve)
- [Install guide](https://docs.zuse.sh/start/install)
- [GitHub repository](https://github.com/opcodehq/zuse)

## License

AGPL-3.0-only
