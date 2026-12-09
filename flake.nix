{
  description = "sidetty — The terminal in the middle. Git on the side.";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (pkgs:
        let
          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            xorg.libX11
            xorg.libXcursor
            xorg.libXi
            xorg.libXrandr
            fontconfig
          ];
          sidetty-tui = pkgs.rustPlatform.buildRustPackage {
            pname = "sidetty-tui";
            version = "0.5.0";
            src = ./.;

            cargoRoot = "tui";
            buildAndTestSubdir = "tui";
            cargoLock.lockFile = ./tui/Cargo.lock;

            nativeBuildInputs = [ pkgs.makeWrapper ];
            nativeCheckInputs = [ pkgs.git ];

            postInstall = ''
              wrapProgram $out/bin/sidetty-tui \
                --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath runtimeLibs}
            '';

            meta = with pkgs.lib; {
              description = "Lightweight Linux workspace for coding agents and shell-first workflows";
              homepage = "https://github.com/LambertMondo/sidetty";
              license = licenses.mit;
              platforms = platforms.linux;
              mainProgram = "sidetty-tui";
            };
          };
        in
        {
          inherit sidetty-tui;
          default = sidetty-tui;
        }
      );

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.system}.sidetty-tui}/bin/sidetty-tui";
        };
      });
    };
}
