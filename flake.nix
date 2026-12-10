{
  description = "Charlotte — vendor-neutral device control";

  inputs.nixpkgs.url = "nixpkgs";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            rustc
            cargo
            rustfmt
            clippy
            just
            pkg-config

            # protocol / tooling
            openssl
            nodejs
            python3
            python3Packages.pillow
            python3Packages.numpy

            # wireframe tracing
            potrace
            autotrace
            imagemagick

            # HID
            udev

            # UI (Slint / winit); software renderer works without these, but keep
            # them for femtovg/skia builds and for `cargo test` on UI crates.
            fontconfig
            freetype
            libxkbcommon
            wayland
            wayland-protocols
            libglvnd
            libx11
            libxcursor
            libxi
            libxrandr
          ];

          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";

          shellHook = ''
            echo "charlotte dev shell"
            echo "  rustc  $(rustc -V | cut -d' ' -f2)"
            echo "  cargo  $(cargo -V | cut -d' ' -f2)"
            echo "  node   $(node -v)"
            echo "  python $(python3 -V | cut -d' ' -f2)"
          '';
        };
      });

      formatter = forAll (pkgs: pkgs.nixpkgs-fmt);

      packages = forAll (pkgs:
        let
          charlotte = pkgs.rustPlatform.buildRustPackage {
            pname = "charlotte";
            version = "0.1.0";

            src = pkgs.lib.cleanSourceWith {
              src = ./.;
              filter = path: type:
                let base = baseNameOf path;
                in !(builtins.elem base [ "target" "dist" "result" ".direnv" ]);
            };

            cargoLock = {
              lockFile = ./Cargo.lock;
              outputHashes = {
                "librazer-0.12.0" = "sha256-dLyFV9dgKsIlcikjWtTb3DoX+N+Hz7cQUdYO+LA3F4A=";
              };
            };
            cargoBuildFlags = [ "-p" "charlotte-app" "-p" "logitech-hidpp" "-p" "razer-keyboard" "-p" "razer-kraken" "-p" "razer-laptop" ];

            nativeBuildInputs = with pkgs; [ pkg-config makeWrapper ];

            buildInputs = with pkgs; [
              udev
              openssl
              zstd
              fontconfig
              freetype
              libxkbcommon
              wayland
              libglvnd
              libx11
              libxcursor
              libxi
              libxrandr
            ];

            doCheck = false;

            postInstall = ''
              mkdir -p $out/lib/charlotte/modules
              for d in modules/*/; do
                [ -f "$d/module.toml" ] || continue
                case "$(basename "$d")" in mock) continue ;; esac
                cp -r "$d" $out/lib/charlotte/modules/
              done
              install -Dm755 $out/bin/logitech-hidpp $out/lib/charlotte/modules/logitech-hidpp/bin/logitech-hidpp
              install -Dm755 $out/bin/razer-laptop $out/lib/charlotte/modules/razer-laptop/bin/razer-laptop
              install -Dm755 $out/bin/razer-keyboard $out/lib/charlotte/modules/razer-keyboard/bin/razer-keyboard
              install -Dm755 $out/bin/razer-kraken $out/lib/charlotte/modules/razer-kraken/bin/razer-kraken
              rm -f $out/bin/logitech-hidpp $out/bin/razer-laptop $out/bin/razer-keyboard $out/bin/razer-kraken
              install -Dm644 packaging/linux/charlotte.desktop \
                $out/share/applications/charlotte.desktop
              install -Dm644 design/logo.svg \
                $out/share/icons/hicolor/scalable/apps/charlotte.svg
              install -Dm644 packaging/linux/60-charlotte.rules \
                $out/lib/udev/rules.d/60-charlotte.rules
            '';

            postFixup = ''
              wrapProgram $out/bin/charlotte \
                --set-default CHARLOTTE_MODULE_PATH $out/lib/charlotte/modules
            '';

            meta = with pkgs.lib; {
              description = "Vendor-neutral control for Razer laptops and Logitech peripherals";
              license = licenses.mit;
              mainProgram = "charlotte";
              platforms = platforms.linux;
            };
          };
        in
        {
          inherit charlotte;
          default = charlotte;
        });

      nixosModules.default = { pkgs, ... }: {
        services.udev.extraRules = ''
          SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"
          SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1532", TAG+="uaccess"
        '';
        environment.systemPackages = [ self.packages.${pkgs.system}.default ];
      };
    };
}
