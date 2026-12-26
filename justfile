name := 'cosmic-ext-applet-ups'
appid := 'io.github.iumalabs.CosmicExtAppletUps'
prefix := env('HOME') / '.local'
run := 'podman run --rm -v "$PWD":/src -v "$PWD/.cargo-home":/cargo -e CARGO_HOME=/cargo -e PATH=/usr/local/cargo/bin:/usr/bin:/bin -w /src ' + name + '-build'

# Build the release binary
build: image
    {{run}} cargo build --release --locked

# Check formatting, run the linter and the tests
check: image
    {{run}} sh -c 'cargo fmt --check && cargo clippy --release --all-targets --locked -- -D warnings && cargo test --release --locked'

# Build the container with the development packages
image:
    mkdir -p .cargo-home
    podman build -q -t {{name}}-build -f Containerfile .

# Install for the current user
install:
    install -Dm0755 target/release/{{name}} {{prefix}}/bin/{{name}}
    install -Dm0644 data/{{appid}}.desktop {{prefix}}/share/applications/{{appid}}.desktop
    install -Dm0644 data/{{appid}}.svg {{prefix}}/share/icons/hicolor/scalable/apps/{{appid}}.svg

uninstall:
    rm -f {{prefix}}/bin/{{name}} {{prefix}}/share/applications/{{appid}}.desktop {{prefix}}/share/icons/hicolor/scalable/apps/{{appid}}.svg

# Build the Flatpak in target/flatpak. Needs org.flatpak.Builder and flatpak/cargo-sources.json, see README.md
flatpak:
    flatpak run --filesystem="$PWD" org.flatpak.Builder --user --force-clean --install-deps-from=flathub --state-dir=target/flatpak/state --repo=target/flatpak/repo target/flatpak/build flatpak/{{appid}}.json
