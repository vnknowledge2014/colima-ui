{
  description = "ColimaUI v0.4.0 — Native desktop GUI, TUI, and CLI control plane for Colima, Docker, Kubernetes, and Linux VMs";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
        "x86_64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      devShells = forAllSystems (pkgs:
        let
          isLinux = pkgs.stdenv.isLinux;
          linuxLibs = pkgs.lib.optionals isLinux [
            pkgs.webkitgtk_4_1
            pkgs.gtk3
            pkgs.libsoup_3
            pkgs.libayatana-appindicator
            pkgs.librsvg
            pkgs.glib
            pkgs.cairo
            pkgs.pango
            pkgs.gdk-pixbuf
            pkgs.atkmm
            pkgs.openssl
          ];
          linuxTools = pkgs.lib.optionals isLinux [
            pkgs.gobject-introspection
            pkgs.wrapGAppsHook4
            pkgs.patchelf
            pkgs.appimage-run
          ];
        in
        {
          default = pkgs.mkShell {
            packages = [
              pkgs.nodejs_22
              pkgs.rustup
              pkgs.pkg-config
              pkgs.colima
              pkgs.docker
              pkgs.lima
              pkgs.kubectl
              pkgs.trivy
            ] ++ linuxLibs ++ linuxTools;

            LD_LIBRARY_PATH = pkgs.lib.optionalString isLinux (pkgs.lib.makeLibraryPath linuxLibs);

            shellHook = ''
              echo "ColimaUI devShell ready (Node $(node -v 2>/dev/null || echo '?'))."
              echo "  Frontend + Desktop dev:  npm ci && npm run tauri dev"
              echo "  Production bundle:     npm run tauri build"
              ${pkgs.lib.optionalString isLinux ''
              echo "  NixOS Wayland/NVIDIA tip: WEBKIT_DISABLE_DMABUF_RENDERER=1 npm run tauri dev"
              ''}
            '';
          };
        });
    };
}
