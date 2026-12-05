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
          packages = [ rustNightly pkgs.trunk pkgs.nodejs_22 pkgs.bun ] ++ common ++ linuxDeps;
          RUST_MIN_STACK = "16777216";
        } // linuxEnv);
      }
    );
}
