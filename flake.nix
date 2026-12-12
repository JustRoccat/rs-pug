{
        description = "rs-pug flake";

        inputs = {
                nixpkgs.url = "nixpkgs/nixos-unstable";
        };
        outputs =
                { nixpkgs, self, ... }:
                let
                        supportSystems = nixpkgs.lib.genAttrs [
                                "x86_64-linux"
                                "aarch64-linux"
                                "x86_64-darwin"
                                "aarch64-darwin"
                        ];
                in
                {
                        packages = supportSystems (
                                system:
                                let
                                        pkgs = nixpkgs.legacyPackages.${system};
                                in
                                {
                                        default = pkgs.callPackage ./nix/package.nix { };
                                        rs-pug = self.packages.${system}.default;
                                }
                        );
                };
}
