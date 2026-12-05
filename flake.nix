{
  description = "Zuse dev shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, rust-overlay, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ (import rust-overlay) ];
        };

        rustStable = pkgs.rust-bin.stable.latest.default.override {
          extensions = [ "rustfmt" "clippy" "rust-src" ];
        };

        rustNightly = pkgs.rust-bin.nightly.latest.default.override {
          extensions = [ "rustfmt" "clippy" "rust-src" ];
          targets = [ "wasm32-unknown-unknown" ];
        };

        common = [
          pkgs.python3
          pkgs.git
          pkgs.clang  # crates/ui/build.rs compiles an ObjC file on macOS, C helper on Linux
        ];

        linuxDeps = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux (with pkgs; [
          pkg-config
          lld
          cmake
          openssl
          # X11 / XCB
          xorg.libX11 xorg.libXcursor xorg.libXrandr xorg.libXi
          xorg.libxcb xorg.xcbutil xorg.xcbutilwm xorg.xcbutilimage
          xorg.xcbutilkeysyms xorg.xcbutilrenderutil xorg.libXfixes
          # Wayland
          wayland wayland-protocols libxkbcommon
          # Vulkan
          vulkan-loader vulkan-headers
          # Audio
          alsa-lib
          # Fonts
          fontconfig freetype
          # Browser panel
          webkitgtk_4_1 json-glib gtk3 glib
        ]);

        linuxEnv = pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [
            vulkan-loader wayland libxkbcommon webkitgtk_4_1
          ]);
          CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER = "clang";
          CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS = "-C link-arg=-fuse-ld=lld";
        };

      in {
        devShells.default = pkgs.mkShell ({
          packages = [ rustStable ] ++ common ++ linuxDeps;
          RUST_MIN_STACK = "16777216";
        } // linuxEnv);

        devShells.web = pkgs.mkShell ({
          packages = [
            rustNightly  # wasm32 target for the browser bundle
            rustStable   # zuse-cli server binary (dev-web.sh calls cargo_dev.py +stable)
            pkgs.wasm-bindgen-cli  # must match Cargo.lock (0.2.127); ZUSE_WASM_BINDGEN set below
            pkgs.trunk
            pkgs.nodejs_22
            pkgs.bun
          ] ++ common ++ linuxDeps;

          RUST_MIN_STACK = "16777216";

          # Point build scripts at the nixpkgs-provided wasm-bindgen-cli.
          # If nixpkgs drifts from the Cargo.lock pin (0.2.127) the WASM build
          # will tell you; install the exact version with:
          #   cargo install wasm-bindgen-cli --version 0.2.127 --locked
          # and set ZUSE_WASM_BINDGEN in your shell to its path.
          ZUSE_WASM_BINDGEN = "${pkgs.wasm-bindgen-cli}/bin/wasm-bindgen";

          shellHook = ''
            # dev-web.sh invokes `cargo_dev.py +stable run …` and
            # `cargo_dev.py +nightly …` for the WASM build.  cargo_dev.py passes
            # args straight to execvpe("cargo", …), but bare cargo (no rustup
            # shim) does not understand the +toolchain syntax.  Wire a thin
            # wrapper that dispatches to the right nix store binary.
            _zuse_bin="$(mktemp -d)"
            cat > "$_zuse_bin/cargo" << 'SHIM'
          #!/usr/bin/env bash
          case "''${1:-}" in
            +stable)  shift; exec "$CARGO_STABLE"  "$@" ;;
            +nightly) shift; exec "$CARGO_NIGHTLY" "$@" ;;
            *)               exec "$CARGO_NIGHTLY" "$@" ;;
          esac
          SHIM
            chmod +x "$_zuse_bin/cargo"
            export PATH="$_zuse_bin:$PATH"
            export CARGO_STABLE="${rustStable}/bin/cargo"
            export CARGO_NIGHTLY="${rustNightly}/bin/cargo"
          '' + pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
            export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath (with pkgs; [
              vulkan-loader wayland libxkbcommon webkitgtk_4_1
            ])}:$LD_LIBRARY_PATH"
          '';
        } // linuxEnv);
      }
    );
}
