{
  description = "rs-pug flake";

  inputs = {
    nixpkgs.url = "nixpkgs/nixos-unstable";
  };
  outputs =
    {
      nixpkgs,
      self,
    }:
    let
      supportedArch = [
        "x86_64-linux"
        "x86_64-darwin"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forSupportedArch =
        function: nixpkgs.lib.genAttrs supportedArch (system: function nixpkgs.legacyPackages.${system});
    in
    {
      packages = forSupportedArch (
        pkgs:
        let
          rs-pug = pkgs.callPackage ./nix/package.nix { };
        in
        {
          inherit rs-pug;
          default = rs-pug;
        }
      );

      formatter = forSupportedArch (pkgs: pkgs.nixfmt-tree);

      devShells = forSupportedArch (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [
            rust-analyzer
            clippy
          ];
        };
      });

      overlays = {
        rs-pug = final: prev: {
          rs-pug = final.callPackage ./nix/package.nix { };
        };
        default = self.overlays.rs-pug;
      };
    };
}
